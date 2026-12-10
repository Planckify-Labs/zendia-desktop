/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass modal surfaces for Crash Reports review (`CrashReportsCard` & reusable `CrashReportReviewCard`),
//! Website Issue Reporting (`WebCompatReportCard`), and Standard Keyboard Shortcuts (`ShortcutsCard`), plus the
//! window-root [`DevToolsModalLayer`].

use crate::ui::core_view::use_core;
use crate::ui::devtools::{GlassActionButton, GlassActionTone};
use crate::ui::kit::Pressable;
use crate::ui::kit::{Icon, IconSize, KeyLabel, KitCheckbox, PopupPresence, TextField, surface_glass};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::crash_reports::{CrashReportSummary, ReportReviewStatus, WebCompatReportDraft};
use zendia_browser_core::devtools::DevToolsAction;
use zendia_browser_core::model::TabId;
use zendia_keymap::KeyTable;

/// Window-scoped open/closed state for DevTools/Help/Crash/WebCompat modal dialogs.
#[derive(Clone, Copy, PartialEq)]
pub struct DevToolsModalState {
    pub crash_reports_open: State<bool>,
    pub webcompat_open: State<bool>,
    pub shortcuts_open: State<bool>,
}

impl DevToolsModalState {
    pub fn open_crash_reports(&self) {
        let mut c = self.crash_reports_open;
        let mut w = self.webcompat_open;
        let mut s = self.shortcuts_open;
        w.set(false);
        s.set(false);
        c.set(true);
    }

    pub fn close_crash_reports(&self) {
        let mut c = self.crash_reports_open;
        c.set(false);
    }

    pub fn open_webcompat(&self) {
        let mut c = self.crash_reports_open;
        let mut w = self.webcompat_open;
        let mut s = self.shortcuts_open;
        c.set(false);
        s.set(false);
        w.set(true);
    }

    pub fn close_webcompat(&self) {
        let mut w = self.webcompat_open;
        w.set(false);
    }

    pub fn open_shortcuts(&self) {
        let mut c = self.crash_reports_open;
        let mut w = self.webcompat_open;
        let mut s = self.shortcuts_open;
        c.set(false);
        w.set(false);
        s.set(true);
    }

    pub fn close_shortcuts(&self) {
        let mut s = self.shortcuts_open;
        s.set(false);
    }

    pub fn close_all(&self) {
        self.close_crash_reports();
        self.close_webcompat();
        self.close_shortcuts();
    }

    pub fn is_any_open(&self) -> bool {
        *self.crash_reports_open.peek() || *self.webcompat_open.peek() || *self.shortcuts_open.peek()
    }
}

/// Installs [`DevToolsModalState`] in Freya context for the current window.
pub fn use_provide_devtools_modals() -> DevToolsModalState {
    let crash_reports_open = use_state(|| false);
    let webcompat_open = use_state(|| false);
    let shortcuts_open = use_state(|| false);
    use_provide_context(|| DevToolsModalState {
        crash_reports_open,
        webcompat_open,
        shortcuts_open,
    })
}

/// Consumes [`DevToolsModalState`] when available in context.
pub fn try_use_devtools_modals() -> Option<DevToolsModalState> {
    try_consume_context::<DevToolsModalState>()
}

/// Reusable Crash Report Review widget embedded inside both `CrashOverlay` (on a crashed tab) and `CrashReportsCard`
/// (the pending crash reports modal).
#[derive(Clone, PartialEq)]
pub struct CrashReportReviewCard {
    report: CrashReportSummary,
    status: ReportReviewStatus,
    tab_id: Option<TabId>,
    website_hint: Option<String>,
    show_reload: bool,
    key: DiffKey,
}

impl KeyExt for CrashReportReviewCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl CrashReportReviewCard {
    pub fn new(report: CrashReportSummary, status: ReportReviewStatus) -> Self {
        Self {
            report,
            status,
            tab_id: None,
            website_hint: None,
            show_reload: false,
            key: DiffKey::None,
        }
    }

    pub fn tab_id(mut self, tab_id: Option<TabId>) -> Self {
        self.tab_id = tab_id;
        self
    }

    pub fn website_hint(mut self, url: Option<String>) -> Self {
        self.website_hint = url;
        self
    }

    pub fn show_reload(mut self, show: bool) -> Self {
        self.show_reload = show;
        self
    }
}

impl Component for CrashReportReviewCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();

        let initial_url = self
            .website_hint
            .clone()
            .or_else(|| self.report.website.clone())
            .unwrap_or_default();

        let mut report_key = use_state(|| self.report.name.clone());
        let mut description = use_state(String::new);
        let mut include_url = use_state(|| !initial_url.is_empty());
        let mut website_url = use_state(|| initial_url.clone());
        let mut details_open = use_state(|| false);
        let mut full_report_open = use_state(|| false);

        if *report_key.peek() != self.report.name {
            report_key.set(self.report.name.clone());
            description.set(String::new());
            include_url.set(!initial_url.is_empty());
            website_url.set(initial_url);
            details_open.set(false);
            full_report_open.set(false);
        }

        let field_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(24, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(14, 0, 0, 0),
        };
        let border_col = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(34, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(28, 0, 0, 0),
        };
        let section_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(14, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(10, 0, 0, 0),
        };

        let report_path = self
            .report
            .path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| self.report.name.clone());
        let tab_id = self.tab_id;
        let is_sending = matches!(self.status, ReportReviewStatus::Sending { .. });
        let is_sent = matches!(self.status, ReportReviewStatus::Sent { .. });
        let is_not_sent = matches!(self.status, ReportReviewStatus::NotSent);
        let editable = matches!(
            self.status,
            ReportReviewStatus::Reviewing | ReportReviewStatus::Failed { .. }
        );

        let send_core = core.clone();
        let send_path = report_path.clone();
        let dismiss_core = core.clone();
        let dismiss_path = report_path;
        let cancel_core = core.clone();
        let reload_core = core.clone();

        let status_banner: Option<Element> = match &self.status {
            ReportReviewStatus::Reviewing => None,
            ReportReviewStatus::Sending { stage, .. } => {
                let pct = f32::from(stage.progress_percent());
                Some(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(section_bg)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(border_col),
                        )
                        .spacing(8.0)
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .child(
                                    label()
                                        .text(stage.label())
                                        .width(Size::flex(1.0))
                                        .font_size(12.5)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .child(
                                    label()
                                        .text(format!("{}%", stage.progress_percent()))
                                        .font_size(11.5)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(5.0))
                                .corner_radius(CornerRadius::new_all(3.0))
                                .background(border_col)
                                .child(
                                    rect()
                                        .width(Size::percent(pct))
                                        .height(Size::fill())
                                        .corner_radius(CornerRadius::new_all(3.0))
                                        .background(theme.color(ThemeRole::Accent)),
                                ),
                        )
                        .into_element(),
                )
            }
            ReportReviewStatus::Sent { receipt } => Some(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(theme.rgba(ThemeRole::Success).with_alpha(0.14).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.rgba(ThemeRole::Success).with_alpha(0.35).to_color()),
                    )
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(Icon::new("check").size(IconSize::Regular).role(ThemeRole::Success))
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                label()
                                    .text("Report sent — thank you for helping improve Zendia.")
                                    .font_size(12.5)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .maybe_child((!receipt.is_empty()).then(|| {
                                label()
                                    .text(format!("Receipt ID: {receipt}"))
                                    .font_size(11.0)
                                    .font_family("monospace")
                                    .color(theme.color(ThemeRole::TextMuted))
                            })),
                    )
                    .into_element(),
            ),
            ReportReviewStatus::NotSent => Some(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(section_bg)
                    .child(
                        label()
                            .text("Report not sent. You can reload this page whenever you're ready.")
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .into_element(),
            ),
            ReportReviewStatus::Failed { message } => Some(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(theme.rgba(ThemeRole::Danger).with_alpha(0.14).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.rgba(ThemeRole::Danger).with_alpha(0.35).to_color()),
                    )
                    .child(
                        label()
                            .text(format!("Could not send report: {message}"))
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::Danger)),
                    )
                    .into_element(),
            ),
        };

        let show_details = *details_open.read();
        let show_full = *full_report_open.read();
        let inc_url = *include_url.read();

        let detail_rows: Vec<Element> = self
            .report
            .fields
            .iter()
            .enumerate()
            .map(|(idx, field)| {
                rect()
                    .key(("fld", idx))
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(10.0)
                    .child(
                        label()
                            .text(field.label.clone())
                            .width(Size::px(140.0))
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(
                        label()
                            .text(field.value.clone())
                            .width(Size::flex(1.0))
                            .font_size(11.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(2),
                    )
                    .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(10.0)
            .maybe_child(status_banner)
            // Description & optional URL fields while editable
            .maybe_child(editable.then(|| {
                rect()
                    .width(Size::fill())
                    .spacing(8.0)
                    .child(
                        label()
                            .text("What were you doing when this happened? (optional)")
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .min_height(Size::px(64.0))
                            .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(field_bg)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(border_col),
                            )
                            .child(
                                TextField::new(description)
                                    .multiline(true)
                                    .placeholder("Steps to reproduce, or leave blank…")
                                    .width(Size::fill()),
                            ),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .spacing(6.0)
                            .child(
                                KitCheckbox::new(inc_url)
                                    .label("Include website URL in report")
                                    .on_toggle(move |checked: bool| include_url.set(checked)),
                            )
                            .maybe_child(inc_url.then(|| {
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(30.0))
                                    .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                                    .corner_radius(CornerRadius::new_all(8.0))
                                    .background(field_bg)
                                    .border(
                                        Border::new()
                                            .width(1.0)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(border_col),
                                    )
                                    .cross_align(Alignment::center())
                                    .direction(Direction::Horizontal)
                                    .child(
                                        TextField::new(website_url)
                                            .placeholder("https://example.org/…")
                                            .width(Size::fill()),
                                    )
                            })),
                    )
            }))
            // Collapsible report details + full report disclosure
            .child(
                rect()
                    .width(Size::fill())
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(section_bg)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(border_col),
                    )
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .spacing(6.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(
                                Pressable::new(6.0).child(
                                    rect()
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(5.0)
                                        .cursor(CursorIcon::Pointer)
                                        .on_press(move |_| {
                                            let next = !*details_open.peek();
                                            details_open.set(next);
                                        })
                                        .child(
                                            Icon::new(if show_details { "chevron-down" } else { "chevron-right" })
                                                .size(IconSize::Small)
                                                .role(ThemeRole::TextMuted),
                                        )
                                        .child(
                                            label()
                                                .text(format!(
                                                    "Report details ({} · {})",
                                                    self.report.process_name,
                                                    if self.report.crashed_at.is_empty() {
                                                        "saved"
                                                    } else {
                                                        &self.report.crashed_at
                                                    }
                                                ))
                                                .font_size(12.0)
                                                .font_weight(FontWeight::MEDIUM)
                                                .color(theme.color(ThemeRole::Text)),
                                        ),
                                ),
                            )
                            .child(rect().width(Size::flex(1.0)))
                            .child(
                                GlassActionButton::new(if show_full {
                                    "Hide full report"
                                } else {
                                    "View full report"
                                })
                                .tone(GlassActionTone::Ghost)
                                .compact(true)
                                .on_press(move |_| {
                                    let next = !*full_report_open.peek();
                                    full_report_open.set(next);
                                }),
                            ),
                    )
                    .maybe_child(show_details.then(|| rect().width(Size::fill()).spacing(4.0).children(detail_rows)))
                    .maybe_child(show_full.then(|| {
                        ScrollView::new().width(Size::fill()).height(Size::px(130.0)).child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                                .corner_radius(CornerRadius::new_all(6.0))
                                .background(field_bg)
                                .child(
                                    label()
                                        .text(self.report.raw_text.clone())
                                        .font_size(10.5)
                                        .font_family("monospace")
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        )
                    })),
            )
            // Action row
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .maybe_child(self.show_reload.then(|| {
                        GlassActionButton::new("Reload page")
                            .icon("reload")
                            .tone(if is_sent || is_not_sent {
                                GlassActionTone::Primary
                            } else {
                                GlassActionTone::Secondary
                            })
                            .on_press(move |_| {
                                reload_core.invoke_or_log(Command::NavigationReload {
                                    tab_id,
                                    bypass_cache: false,
                                });
                            })
                    }))
                    .child(rect().width(Size::flex(1.0)))
                    .maybe_child(is_sending.then(|| {
                        GlassActionButton::new("Cancel")
                            .tone(GlassActionTone::Secondary)
                            .on_press(move |_| {
                                cancel_core
                                    .invoke_or_log(Command::DevTools(DevToolsAction::CrashReportCancel { tab_id }));
                            })
                    }))
                    .maybe_child(editable.then(|| {
                        GlassActionButton::new("Don't send")
                            .tone(GlassActionTone::Secondary)
                            .on_press(move |_| {
                                dismiss_core.invoke_or_log(Command::DevTools(DevToolsAction::CrashReportDismiss {
                                    tab_id,
                                    path: dismiss_path.clone(),
                                }));
                            })
                    }))
                    .maybe_child(editable.then(|| {
                        GlassActionButton::new("Send report")
                            .tone(GlassActionTone::Primary)
                            .on_press(move |_| {
                                let website = (*include_url.peek())
                                    .then(|| website_url.peek().trim().to_string())
                                    .filter(|u| !u.is_empty());
                                send_core.invoke_or_log(Command::DevTools(DevToolsAction::CrashReportSend {
                                    tab_id,
                                    path: send_path.clone(),
                                    description: description.peek().clone(),
                                    website,
                                }));
                            })
                    })),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Modal card listing all pending on-disk crash reports with review & submission controls.
#[derive(Clone, PartialEq)]
pub struct CrashReportsCard {
    reports_override: Option<Vec<CrashReportSummary>>,
    on_close: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for CrashReportsCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for CrashReportsCard {
    fn default() -> Self {
        Self::new()
    }
}

impl CrashReportsCard {
    pub fn new() -> Self {
        Self {
            reports_override: None,
            on_close: None,
            key: DiffKey::None,
        }
    }

    pub fn with_reports(mut self, reports: Vec<CrashReportSummary>) -> Self {
        self.reports_override = Some(reports);
        self
    }

    pub fn on_close(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_close = Some(handler.into());
        self
    }
}

impl Component for CrashReportsCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut selected_idx = use_state(|| 0usize);

        let reports = if let Some(list) = &self.reports_override {
            list.clone()
        } else {
            core.model().read().pending_crash_reports.clone()
        };

        let cur_idx = (*selected_idx.read()).min(reports.len().saturating_sub(1));
        let selected_report = reports.get(cur_idx).cloned();
        let divider = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(28, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(22, 0, 0, 0),
        };
        let sel_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.20).to_color();
        let on_close = self.on_close.clone();

        let body: Element =
            if reports.is_empty() {
                rect()
                    .width(Size::fill())
                    .height(Size::px(200.0))
                    .center()
                    .spacing(8.0)
                    .child(Icon::new("check").size(IconSize::Large).role(ThemeRole::Success))
                    .child(
                        label()
                            .text("No pending crash reports")
                            .font_size(14.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .text("Saved crash diagnostics will appear here for you to review before sending.")
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .into_element()
            } else {
                let list_rows: Vec<Element> = reports
                    .iter()
                    .enumerate()
                    .map(|(idx, rpt)| {
                        let active = idx == cur_idx;
                        Pressable::new(8.0)
                            .width(Size::fill())
                            .key(("cr", idx))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                                    .corner_radius(CornerRadius::new_all(8.0))
                                    .background(if active { sel_bg } else { Color::TRANSPARENT })
                                    .cursor(CursorIcon::Pointer)
                                    .on_press(move |_| selected_idx.set(idx))
                                    .spacing(2.0)
                                    .child(
                                        label()
                                            .text(rpt.process_name.clone())
                                            .font_size(12.5)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(theme.color(ThemeRole::Text))
                                            .max_lines(1),
                                    )
                                    .child(
                                        label()
                                            .text(rpt.crashed_at.clone())
                                            .font_size(10.5)
                                            .font_family("monospace")
                                            .color(theme.color(ThemeRole::TextMuted))
                                            .max_lines(1),
                                    ),
                            )
                            .into_element()
                    })
                    .collect();

                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(14.0)
                    .child(
                        ScrollView::new()
                            .width(Size::px(185.0))
                            .height(Size::px(360.0))
                            .child(rect().width(Size::fill()).spacing(4.0).children(list_rows)),
                    )
                    .child(rect().width(Size::px(1.0)).height(Size::px(360.0)).background(divider))
                    .child(rect().width(Size::flex(1.0)).maybe_child(
                        selected_report.map(|rpt| {
                            CrashReportReviewCard::new(rpt, ReportReviewStatus::Reviewing).show_reload(false)
                        }),
                    ))
                    .into_element()
            };

        let card = rect()
            .width(Size::px(740.0))
            .padding(Gaps::new(16.0, 18.0, 16.0, 18.0))
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        Icon::new("page-crashed")
                            .size(IconSize::Regular)
                            .role(ThemeRole::Danger),
                    )
                    .child(
                        label()
                            .text(format!("Crash Reports ({})", reports.len()))
                            .width(Size::flex(1.0))
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        GlassActionButton::new("Close")
                            .tone(GlassActionTone::Ghost)
                            .compact(true)
                            .on_press(move |_| {
                                if let Some(cb) = &on_close {
                                    cb.call(());
                                }
                            }),
                    ),
            )
            .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider))
            .child(body);

        surface_glass(16.0).child(card)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Modal card for "Report Website Issue…" (`page.report_issue`, `WebCompatReportReview` port).
#[derive(Clone, PartialEq)]
pub struct WebCompatReportCard {
    draft_override: Option<WebCompatReportDraft>,
    on_close: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for WebCompatReportCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for WebCompatReportCard {
    fn default() -> Self {
        Self::new()
    }
}

impl WebCompatReportCard {
    pub fn new() -> Self {
        Self {
            draft_override: None,
            on_close: None,
            key: DiffKey::None,
        }
    }

    pub fn with_draft(mut self, draft: WebCompatReportDraft) -> Self {
        self.draft_override = Some(draft);
        self
    }

    pub fn on_close(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_close = Some(handler.into());
        self
    }
}

impl Component for WebCompatReportCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();

        let draft = if let Some(d) = &self.draft_override {
            d.clone()
        } else {
            core.model().read().webcompat_draft.clone().unwrap_or_default()
        };

        let mut synced_url = use_state(|| draft.url.clone());
        let mut website = use_state(|| draft.url.clone());
        let description = use_state(String::new);
        let mut diag_open = use_state(|| false);

        if *synced_url.peek() != draft.url && !draft.url.is_empty() {
            synced_url.set(draft.url.clone());
            website.set(draft.url.clone());
        }

        let divider = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(28, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(22, 0, 0, 0),
        };
        let field_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(24, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(14, 0, 0, 0),
        };
        let section_bg = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(14, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(10, 0, 0, 0),
        };

        let is_sending = matches!(draft.status, ReportReviewStatus::Sending { .. });
        let is_sent = matches!(draft.status, ReportReviewStatus::Sent { .. });
        let tab_id = Some(draft.tab_id);
        let submit_core = core.clone();
        let cancel_core = core.clone();
        let on_close_header = self.on_close.clone();
        let on_close_cancel = self.on_close.clone();

        let diag_status = if draft.page_dumps_loading || draft.platform_features_loading {
            "Collecting page & engine diagnostics…"
        } else {
            "Diagnostics ready (viewport, user agent, platform features, page dumps)"
        };

        let show_diag = *diag_open.read();
        let diag_preview = format!(
            "URL: {}\nViewport: {}×{} (dpr {:.2}, zoom {:.2})\nUser-Agent: {}\nPlatform features: {}\nPage dumps: {}",
            draft.url,
            draft.viewport_size.0,
            draft.viewport_size.1,
            draft.device_pixel_ratio,
            draft.zoom_level,
            if draft.user_agent.is_empty() {
                "(default)"
            } else {
                &draft.user_agent
            },
            draft.platform_features.as_deref().unwrap_or("(loading…)"),
            draft
                .page_dumps
                .as_ref()
                .map(|s| format!("{} bytes collected", s.len()))
                .unwrap_or_else(|| "(loading…)".to_string()),
        );

        let card = rect()
            .width(Size::px(540.0))
            .padding(Gaps::new(16.0, 18.0, 16.0, 18.0))
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(Icon::new("info").size(IconSize::Regular).role(ThemeRole::Accent))
                    .child(
                        label()
                            .text("Report Website Issue")
                            .width(Size::flex(1.0))
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        GlassActionButton::new("Close")
                            .tone(GlassActionTone::Ghost)
                            .compact(true)
                            .on_press(move |_| {
                                if let Some(cb) = &on_close_header {
                                    cb.call(());
                                }
                            }),
                    ),
            )
            .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider))
            .maybe_child(match &draft.status {
                ReportReviewStatus::Sending { stage, .. } => Some(
                    label()
                        .text(stage.label())
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::Accent))
                        .into_element(),
                ),
                ReportReviewStatus::Sent { receipt } => Some(
                    label()
                        .text(if receipt.is_empty() {
                            "Issue report sent — thank you!".to_string()
                        } else {
                            format!("Issue report sent (receipt {receipt}).")
                        })
                        .font_size(12.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::Success))
                        .into_element(),
                ),
                ReportReviewStatus::Failed { message } => Some(
                    label()
                        .text(format!("Failed to send report: {message}"))
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Danger))
                        .into_element(),
                ),
                _ => None,
            })
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(6.0)
                    .child(
                        label()
                            .text("Website URL")
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(32.0))
                            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(field_bg)
                            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .child(
                                TextField::new(website)
                                    .placeholder("https://example.org/…")
                                    .width(Size::fill()),
                            ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(6.0)
                    .child(
                        label()
                            .text("Describe the problem")
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .min_height(Size::px(76.0))
                            .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(field_bg)
                            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                            .child(
                                TextField::new(description)
                                    .multiline(true)
                                    .placeholder("Layout broken, button unresponsive, missing text…")
                                    .width(Size::fill()),
                            ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(section_bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(divider))
                    .spacing(6.0)
                    .child(
                        Pressable::new(6.0).child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(6.0)
                                .cursor(CursorIcon::Pointer)
                                .on_press(move |_| {
                                    let next = !*diag_open.peek();
                                    diag_open.set(next);
                                })
                                .child(
                                    Icon::new(if show_diag { "chevron-down" } else { "chevron-right" })
                                        .size(IconSize::Small)
                                        .role(ThemeRole::TextMuted),
                                )
                                .child(
                                    label()
                                        .text(diag_status)
                                        .font_size(11.5)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        ),
                    )
                    .maybe_child(show_diag.then(|| {
                        label()
                            .text(diag_preview)
                            .font_size(10.5)
                            .font_family("monospace")
                            .color(theme.color(ThemeRole::TextMuted))
                    })),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::End)
                    .spacing(8.0)
                    .child(
                        GlassActionButton::new(if is_sent { "Done" } else { "Cancel" })
                            .tone(GlassActionTone::Secondary)
                            .on_press(move |_| {
                                cancel_core.invoke_or_log(Command::PageReportIssueClose);
                                if let Some(cb) = &on_close_cancel {
                                    cb.call(());
                                }
                            }),
                    )
                    .maybe_child((!is_sent).then(|| {
                        GlassActionButton::new("Send report")
                            .tone(GlassActionTone::Primary)
                            .enabled(!is_sending)
                            .on_press(move |_| {
                                submit_core.invoke_or_log(Command::PageReportIssueSubmit {
                                    tab_id,
                                    website: website.peek().clone(),
                                    description: description.peek().clone(),
                                });
                            })
                    })),
            );

        surface_glass(16.0).child(card)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Modal card listing Standard Mode keyboard shortcuts from [`KeyTable::standard()`] grouped by category.
#[derive(Clone, PartialEq)]
pub struct ShortcutsCard {
    on_close: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for ShortcutsCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for ShortcutsCard {
    fn default() -> Self {
        Self::new()
    }
}

impl ShortcutsCard {
    pub fn new() -> Self {
        Self {
            on_close: None,
            key: DiffKey::None,
        }
    }

    pub fn on_close(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_close = Some(handler.into());
        self
    }
}

fn shortcut_category(command: &str) -> &'static str {
    if command.starts_with("devtools.") || command.starts_with("task_manager.") || command == "page.view_source" {
        "Developer Tools"
    } else if command.starts_with("tab.") || command.starts_with("space.") {
        "Tabs & Spaces"
    } else if command.starts_with("navigation.")
        || command.starts_with("address_bar.")
        || command.starts_with("location.")
    {
        "Navigation & Address Bar"
    } else if command.starts_with("find.") || command.starts_with("zoom.") || command.starts_with("page.") {
        "Page & Reading"
    } else {
        "Window & Panels"
    }
}

impl Component for ShortcutsCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let key_table = use_hook(KeyTable::standard);
        let divider = match theme.scheme {
            ResolvedScheme::Dark => Color::from_argb(28, 255, 255, 255),
            ResolvedScheme::Light => Color::from_argb(22, 0, 0, 0),
        };
        let on_close = self.on_close.clone();

        let categories = [
            "Developer Tools",
            "Navigation & Address Bar",
            "Tabs & Spaces",
            "Page & Reading",
            "Window & Panels",
        ];

        let mut sections: Vec<Element> = Vec::new();
        for (cat_idx, cat) in categories.iter().enumerate() {
            let mut seen_cmds = std::collections::BTreeSet::new();
            let items: Vec<(String, String)> = key_table
                .bindings()
                .iter()
                .filter(|b| shortcut_category(&b.invocation.command) == *cat)
                .filter(|b| {
                    let key_str = b.keys.to_string();
                    !key_str.contains("<D-") && seen_cmds.insert(b.invocation.command.clone())
                })
                .map(|b| {
                    let desc = b.description.clone().unwrap_or_else(|| b.invocation.command.clone());
                    (desc, b.keys.to_string())
                })
                .collect();

            if items.is_empty() {
                continue;
            }

            let rows: Vec<Element> = items
                .into_iter()
                .enumerate()
                .map(|(idx, (desc, keys))| {
                    rect()
                        .key(("row", cat_idx, idx))
                        .width(Size::fill())
                        .height(Size::px(28.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            label()
                                .text(desc)
                                .width(Size::flex(1.0))
                                .font_size(12.0)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(KeyLabel::new(keys).subtle(true))
                        .into_element()
                })
                .collect();

            sections.push(
                rect()
                    .key(("cat", cat_idx))
                    .width(Size::fill())
                    .spacing(4.0)
                    .padding(Gaps::new(0.0, 0.0, 10.0, 0.0))
                    .child(
                        label()
                            .text(cat.to_uppercase())
                            .font_size(10.5)
                            .font_weight(FontWeight::BOLD)
                            .color(theme.color(ThemeRole::Accent)),
                    )
                    .children(rows)
                    .into_element(),
            );
        }

        let card = rect()
            .width(Size::px(540.0))
            .padding(Gaps::new(16.0, 18.0, 14.0, 18.0))
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(Icon::new("keyboard").size(IconSize::Regular).role(ThemeRole::Accent))
                    .child(
                        label()
                            .text("Keyboard Shortcuts")
                            .width(Size::flex(1.0))
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        GlassActionButton::new("Close")
                            .tone(GlassActionTone::Ghost)
                            .compact(true)
                            .on_press(move |_| {
                                if let Some(cb) = &on_close {
                                    cb.call(());
                                }
                            }),
                    ),
            )
            .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider))
            .child(
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::px(380.0))
                    .child(rect().width(Size::fill()).children(sections)),
            );

        surface_glass(16.0).child(card)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Window-root overlay host rendering Crash Reports, WebCompat Issue Report, or Keyboard Shortcuts modals.
#[derive(Clone, PartialEq)]
pub struct DevToolsModalLayer;

impl Component for DevToolsModalLayer {
    fn render(&self) -> impl IntoElement {
        let Some(modals) = try_use_devtools_modals() else {
            return rect().into_element();
        };
        let core = use_core();
        let crash_open = *modals.crash_reports_open.read();
        let webcompat_open = *modals.webcompat_open.read();
        let shortcuts_open = *modals.shortcuts_open.read();

        let scrim = Color::from_argb(110, 0, 0, 0);
        let close_wc_core = core.clone();
        let close_wc_esc_core = core.clone();

        rect()
            .child(
                PopupPresence::centered(crash_open)
                    .backdrop_color(scrim)
                    .on_backdrop_mouse_down(move |_| modals.close_crash_reports())
                    .on_escape(move |_| modals.close_crash_reports())
                    .child(CrashReportsCard::new().on_close(move |_| modals.close_crash_reports())),
            )
            .child(
                PopupPresence::centered(webcompat_open)
                    .backdrop_color(scrim)
                    .on_backdrop_mouse_down(move |_| {
                        modals.close_webcompat();
                        close_wc_core.invoke_or_log(Command::PageReportIssueClose);
                    })
                    .on_escape(move |_| {
                        modals.close_webcompat();
                        close_wc_esc_core.invoke_or_log(Command::PageReportIssueClose);
                    })
                    .child(WebCompatReportCard::new().on_close(move |_| modals.close_webcompat())),
            )
            .child(
                PopupPresence::centered(shortcuts_open)
                    .backdrop_color(scrim)
                    .on_backdrop_mouse_down(move |_| modals.close_shortcuts())
                    .on_escape(move |_| modals.close_shortcuts())
                    .child(ShortcutsCard::new().on_close(move |_| modals.close_shortcuts())),
            )
            .into_element()
    }
}
