/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass overlays for Browser Data Import and the "Make Zendia your default browser?" startup prompt.

use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::{Icon, IconButton, IconSize, KitCheckbox, PopupPresence, surface_glass, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::onboarding::logos::brand_logo_element;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::default_browser::DefaultBrowserState;
use zendia_browser_core::import::{
    ImportDialogState, ImportFileKind, ImportJobPhase, ImportResourceKind, ImportSummary,
};

const IMPORT_DIALOG_WIDTH: f32 = 528.0;
const DEFAULT_PROMPT_WIDTH: f32 = 440.0;

// =====================================================================================================================
// Window-root overlays (driven by BrowserCore state + ViewRequests)
// =====================================================================================================================

/// Window-root overlay rendering [`ImportDialogCard`] centered over a soft backdrop when open.
#[derive(Clone, PartialEq)]
pub struct ImportDialogOverlay;

impl Component for ImportDialogOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut ever_opened = use_state(|| false);
        let (state, focused) = {
            use crate::ui::core_view::SliceMask;
            let settings_model = core.read_slices(SliceMask::SETTINGS);
            if !settings_model.import_dialog.open {
                (settings_model.import_dialog.clone(), None)
            } else {
                drop(settings_model);
                let model = core.read_slices(SliceMask::SETTINGS | SliceMask::LAYOUT);
                (model.import_dialog.clone(), model.focused_window())
            }
        };
        // App-level dialog: shown in the focused browser window only (every window mounts this overlay).
        let is_open = state.open && core.window_id().is_none_or(|window| focused == Some(window));
        if is_open && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if !is_open && !*ever_opened.peek() {
            return rect().into_element();
        }

        let scrim_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(0, 0, 0, 0.36).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.16).to_color(),
        };

        let esc_core = core.clone();
        let scrim_core = core.clone();
        let running = matches!(state.phase, ImportJobPhase::Running { .. });

        PopupPresence::centered(is_open)
            .animate_on_mount(true)
            .backdrop_color(scrim_bg)
            .on_escape(move |_| {
                if !running {
                    esc_core.invoke_or_log(Command::ImportClose);
                }
            })
            .on_backdrop_mouse_down(move |_| {
                if !running {
                    scrim_core.invoke_or_log(Command::ImportClose);
                }
            })
            .child(ImportDialogCard {
                state,
                key: DiffKey::from(&"import-dialog-card"),
            })
            .into_element()
    }
}

/// Window-root overlay rendering [`DefaultBrowserPromptCard`] when Firefox's startup check decides to prompt.
#[derive(Clone, PartialEq)]
pub struct DefaultBrowserPromptOverlay;

impl Component for DefaultBrowserPromptOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dont_ask_again = use_state(|| false);
        let mut ever_opened = use_state(|| false);
        let (state, focused) = {
            use crate::ui::core_view::SliceMask;
            let settings_model = core.read_slices(SliceMask::SETTINGS);
            if !settings_model.default_browser.prompt_visible {
                (settings_model.default_browser.clone(), None)
            } else {
                drop(settings_model);
                let model = core.read_slices(SliceMask::SETTINGS | SliceMask::LAYOUT);
                (model.default_browser.clone(), model.focused_window())
            }
        };
        // App-level prompt: shown in the focused browser window only (every window mounts this overlay).
        let is_open = state.prompt_visible && core.window_id().is_none_or(|window| focused == Some(window));
        if is_open && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if !is_open && !*ever_opened.peek() {
            return rect().into_element();
        }

        let scrim_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(0, 0, 0, 0.34).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.14).to_color(),
        };

        let esc_core = core.clone();
        let scrim_core = core.clone();

        PopupPresence::centered(is_open)
            .animate_on_mount(true)
            .backdrop_color(scrim_bg)
            .on_escape(move |_| {
                esc_core.invoke_or_log(Command::DefaultBrowserDismissPrompt {
                    dont_ask_again: *dont_ask_again.peek(),
                });
            })
            .on_backdrop_mouse_down(move |_| {
                scrim_core.invoke_or_log(Command::DefaultBrowserDismissPrompt {
                    dont_ask_again: *dont_ask_again.peek(),
                });
            })
            .child(DefaultBrowserPromptCard {
                state,
                dont_ask_again: Some(dont_ask_again),
                key: DiffKey::from(&"default-browser-prompt-card"),
            })
            .into_element()
    }
}

// =====================================================================================================================
// Reusable Liquid Glass Cards (used in live overlays and UI gallery)
// =====================================================================================================================

/// Liquid Glass browser import dialog card (source, profile, resources, progress, summary, file import).
#[derive(Clone, PartialEq)]
pub struct ImportDialogCard {
    pub state: ImportDialogState,
    pub key: DiffKey,
}

impl KeyExt for ImportDialogCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ImportDialogCard {
    pub fn new(state: ImportDialogState) -> Self {
        Self {
            state,
            key: DiffKey::None,
        }
    }
}

impl Component for ImportDialogCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let is_dark = theme.scheme == ResolvedScheme::Dark;

        let title_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);
        let divider_bg = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
        };
        let well_bg = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.05).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.035).to_color()
        };
        let well_border = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
        };
        let accent = theme.color(ThemeRole::Accent);

        let running = matches!(self.state.phase, ImportJobPhase::Running { .. });
        let close_core = core.clone();
        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::start())
            .content(Content::Flex)
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        label()
                            .text("Import Browser Data")
                            .font_size(16.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(title_fg),
                    )
                    .child(
                        label()
                            .text("Bring bookmarks, browsing history, saved passwords, and spaces into Zendia.")
                            .font_size(12.5)
                            .color(muted_fg),
                    ),
            )
            .maybe_child((!running).then(|| {
                IconButton::new("close", "Close import dialog")
                    .size(26.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| {
                        close_core.invoke_or_log(Command::ImportClose);
                    })
            }));

        let body: Element = match &self.state.phase {
            ImportJobPhase::Running { source_name } => rect()
                .width(Size::fill())
                .padding(Gaps::new(20.0, 16.0, 20.0, 16.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .background(well_bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(well_border),
                )
                .spacing(12.0)
                .cross_align(Alignment::center())
                .child(Icon::new("import").size(IconSize::Large).role(ThemeRole::Accent))
                .child(
                    label()
                        .text(format!("Importing from {source_name}…"))
                        .font_size(14.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(title_fg),
                )
                .child(
                    label()
                        .text("Reading bookmarks, history, encrypted logins, and sidebar spaces.")
                        .font_size(12.0)
                        .color(muted_fg),
                )
                .child(
                    rect()
                        .width(Size::px(240.0))
                        .height(Size::px(5.0))
                        .corner_radius(CornerRadius::new_all(3.0))
                        .background(divider_bg)
                        .child(
                            rect()
                                .width(Size::percent(62.0))
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(3.0))
                                .background(accent),
                        ),
                )
                .into_element(),
            ImportJobPhase::Done => {
                if let Some(summary) = &self.state.last_summary {
                    render_summary_body(summary, title_fg, muted_fg, well_bg, well_border, is_dark)
                } else {
                    rect().into_element()
                }
            }
            ImportJobPhase::Idle | ImportJobPhase::Error(_) => {
                let error_msg = match &self.state.phase {
                    ImportJobPhase::Error(msg) => Some(msg.clone()),
                    _ => None,
                };
                let selected_source = self.state.selected_source().cloned();
                let selected_profile = self.state.selected_profile().cloned();

                let mut col = rect().width(Size::fill()).spacing(14.0);

                if let Some(err) = error_msg {
                    let err_bg = Rgba::from_rgb_alpha(239, 68, 68, if is_dark { 0.18 } else { 0.10 }).to_color();
                    let err_fg = if is_dark {
                        Color::from_rgb(252, 165, 165)
                    } else {
                        Color::from_rgb(185, 28, 28)
                    };
                    col = col.child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(9.0, 12.0, 9.0, 12.0))
                            .corner_radius(CornerRadius::new_all(10.0))
                            .background(err_bg)
                            .child(label().text(err).font_size(12.0).color(err_fg)),
                    );
                }

                if self.state.sources.is_empty() {
                    let refresh_core = core.clone();
                    col = col.child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(16.0, 14.0, 16.0, 14.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(well_bg)
                            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(well_border))
                            .spacing(10.0)
                            .cross_align(Alignment::center())
                            .child(
                                label()
                                    .text("No other browser profiles detected")
                                    .font_size(13.5)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(title_fg),
                            )
                            .child(
                                label()
                                    .text("You can still import a Netscape bookmarks HTML/JSON file or a passwords CSV file below.")
                                    .font_size(12.0)
                                    .color(muted_fg)
                                    .text_align(TextAlign::Center),
                            )
                            .child(GlassActionButton {
                                label: "Rescan Browsers".to_string(),
                                icon: Some("reload".to_string()),
                                primary: false,
                                enabled: true,
                                on_press: EventHandler::new(move |_| {
                                    refresh_core.invoke_or_log(Command::ImportRefresh);
                                }),
                                key: DiffKey::from(&"import-rescan"),
                            }),
                    );
                } else {
                    // Browser selector strip (explicit rows of 3 for crisp uniform alignment)
                    let mut source_rows = rect().width(Size::fill()).spacing(8.0);
                    for chunk in self.state.sources.chunks(3) {
                        let mut row = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(8.0);
                        for src in chunk {
                            let is_selected = self.state.selected_source_key.as_deref() == Some(src.key.as_str());
                            let key_str = src.key.clone();
                            let pick_core = core.clone();
                            row = row.child(BrowserSourceChip {
                                source_key: src.key.clone(),
                                name: src.name.clone(),
                                selected: is_selected,
                                on_press: EventHandler::new(move |_| {
                                    pick_core.invoke_or_log(Command::ImportSelectSource {
                                        source_key: key_str.clone(),
                                        profile_id: None,
                                    });
                                }),
                                key: DiffKey::from(&format!("src-{}", src.key)),
                            });
                        }
                        source_rows = source_rows.child(row);
                    }
                    col = col.child(
                        rect()
                            .width(Size::fill())
                            .spacing(7.0)
                            .child(
                                label()
                                    .text("Browser")
                                    .font_size(12.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(muted_fg),
                            )
                            .child(source_rows),
                    );

                    // Profile picker when multiple profiles exist
                    if let Some(src) = &selected_source
                        && src.profiles.len() > 1
                    {
                        let mut prof_rows = rect().width(Size::fill()).spacing(6.0);
                        for chunk in src.profiles.chunks(4) {
                            let mut row = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(6.0);
                            for prof in chunk {
                                let selected = self.state.selected_profile_id.as_deref() == Some(prof.id.as_str());
                                let src_key = src.key.clone();
                                let pid = prof.id.clone();
                                let p_core = core.clone();
                                row = row.child(ProfileChip {
                                    label: prof.name.clone(),
                                    selected,
                                    on_press: EventHandler::new(move |_| {
                                        p_core.invoke_or_log(Command::ImportSelectSource {
                                            source_key: src_key.clone(),
                                            profile_id: Some(pid.clone()),
                                        });
                                    }),
                                    key: DiffKey::from(&format!("prof-{}-{}", src.key, prof.id)),
                                });
                            }
                            prof_rows = prof_rows.child(row);
                        }
                        col = col.child(
                            rect()
                                .width(Size::fill())
                                .spacing(6.0)
                                .child(
                                    label()
                                        .text("Profile")
                                        .font_size(12.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(muted_fg),
                                )
                                .child(prof_rows),
                        );
                    }

                    // Resource checkboxes
                    if let Some(prof) = &selected_profile {
                        let mut checks = rect()
                            .width(Size::fill())
                            .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                            .corner_radius(CornerRadius::new_all(12.0))
                            .background(well_bg)
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(well_border),
                            )
                            .spacing(6.0);
                        for &res in &prof.available_resources {
                            let checked = self.state.selected_resources.contains(&res);
                            let res_core = core.clone();
                            checks = checks.child(GlassCheckboxRow {
                                label: res.label().to_string(),
                                subtitle: match res {
                                    ImportResourceKind::Spaces => {
                                        Some("Workspaces, pinned folders, pinned tabs, and essentials".to_string())
                                    }
                                    _ => None,
                                },
                                checked,
                                on_toggle: EventHandler::new(move |next: bool| {
                                    res_core.invoke_or_log(Command::ImportToggleResource {
                                        resource: res,
                                        enabled: next,
                                    });
                                }),
                                key: DiffKey::from(&format!("res-{}", res.as_str())),
                            });
                        }
                        if prof.available_resources.contains(&ImportResourceKind::Bookmarks)
                            && self.state.selected_resources.contains(&ImportResourceKind::Bookmarks)
                        {
                            let pinned_core = core.clone();
                            checks = checks
                                .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider_bg))
                                .child(GlassCheckboxRow {
                                    label: "Import bookmark folders as pinned folders".to_string(),
                                    subtitle: Some("Creates collapsed sidebar folders (up to 250 tabs)".to_string()),
                                    checked: self.state.bookmarks_as_pinned_folders,
                                    on_toggle: EventHandler::new(move |next: bool| {
                                        pinned_core.invoke_or_log(Command::SettingsSet {
                                            key: "migration.bookmarks_as_pinned_folders".to_string(),
                                            value: next.to_string(),
                                        });
                                    }),
                                    key: DiffKey::from(&"opt-pinned-folders"),
                                });
                        }
                        col = col.child(
                            rect()
                                .width(Size::fill())
                                .spacing(6.0)
                                .child(
                                    label()
                                        .text("Data to import")
                                        .font_size(12.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(muted_fg),
                                )
                                .child(checks),
                        );
                    }
                }

                // Direct file import buttons (Bookmarks HTML/JSON + Passwords CSV)
                let bm_file_core = core.clone();
                let pw_file_core = core.clone();
                col = col
                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider_bg))
                    .child(
                        rect()
                            .width(Size::fill())
                            .spacing(8.0)
                            .child(
                                label()
                                    .text("Or import from a file")
                                    .font_size(12.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(muted_fg),
                            )
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .spacing(8.0)
                                    .child(GlassActionButton {
                                        label: "Bookmarks HTML / JSON…".to_string(),
                                        icon: Some("bookmark".to_string()),
                                        primary: false,
                                        enabled: true,
                                        on_press: EventHandler::new(move |_| {
                                            let c = bm_file_core.clone();
                                            pick_import_file(ImportFileKind::BookmarksHtml, move |path| {
                                                c.invoke_in_background(Command::ImportFile {
                                                    kind: ImportFileKind::BookmarksHtml,
                                                    path,
                                                });
                                            });
                                        }),
                                        key: DiffKey::from(&"file-bm"),
                                    })
                                    .child(GlassActionButton {
                                        label: "Passwords CSV…".to_string(),
                                        icon: Some("passwords".to_string()),
                                        primary: false,
                                        enabled: true,
                                        on_press: EventHandler::new(move |_| {
                                            let c = pw_file_core.clone();
                                            pick_import_file(ImportFileKind::PasswordsCsv, move |path| {
                                                c.invoke_in_background(Command::ImportFile {
                                                    kind: ImportFileKind::PasswordsCsv,
                                                    path,
                                                });
                                            });
                                        }),
                                        key: DiffKey::from(&"file-pw"),
                                    }),
                            ),
                    );

                col.into_element()
            }
        };

        // Footer buttons
        let footer: Element = match &self.state.phase {
            ImportJobPhase::Running { .. } => rect().into_element(),
            ImportJobPhase::Done => {
                let again_core = core.clone();
                let done_core = core.clone();
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::end())
                    .spacing(8.0)
                    .child(GlassActionButton {
                        label: "Import More".to_string(),
                        icon: None,
                        primary: false,
                        enabled: true,
                        on_press: EventHandler::new(move |_| {
                            again_core.invoke_or_log(Command::ImportOpen { source_key: None });
                        }),
                        key: DiffKey::from(&"import-more"),
                    })
                    .child(GlassActionButton {
                        label: "Done".to_string(),
                        icon: None,
                        primary: true,
                        enabled: true,
                        on_press: EventHandler::new(move |_| {
                            done_core.invoke_or_log(Command::ImportClose);
                        }),
                        key: DiffKey::from(&"import-done"),
                    })
                    .into_element()
            }
            ImportJobPhase::Idle | ImportJobPhase::Error(_) => {
                let can_import = self.state.selected_source_key.is_some() && !self.state.selected_resources.is_empty();
                let cancel_core = core.clone();
                let run_core = core.clone();
                let src_key = self.state.selected_source_key.clone();
                let prof_id = self.state.selected_profile_id.clone();
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::end())
                    .spacing(8.0)
                    .child(GlassActionButton {
                        label: "Cancel".to_string(),
                        icon: None,
                        primary: false,
                        enabled: true,
                        on_press: EventHandler::new(move |_| {
                            cancel_core.invoke_or_log(Command::ImportClose);
                        }),
                        key: DiffKey::from(&"import-cancel"),
                    })
                    .child(GlassActionButton {
                        label: "Import".to_string(),
                        icon: Some("import".to_string()),
                        primary: true,
                        enabled: can_import,
                        on_press: EventHandler::new(move |_| {
                            if let Some(key) = src_key.clone() {
                                run_core.invoke_in_background(Command::ImportStart {
                                    source_key: key,
                                    profile_id: prof_id.clone(),
                                });
                            }
                        }),
                        key: DiffKey::from(&"import-start"),
                    })
                    .into_element()
            }
        };

        surface_glass(16.0)
            .width(Size::px(IMPORT_DIALOG_WIDTH))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                    .spacing(16.0)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(header)
                    .child(body)
                    .child(footer),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn render_summary_body(
    summary: &ImportSummary,
    title_fg: Color,
    muted_fg: Color,
    well_bg: Color,
    well_border: Color,
    is_dark: bool,
) -> Element {
    let rows: Vec<(&'static str, usize)> = [
        ("Bookmarks", summary.bookmarks_imported),
        ("Pinned folders", summary.pinned_folders_imported),
        ("Pinned tabs", summary.pinned_tabs_imported),
        ("Browsing history", summary.history_imported),
        ("Saved passwords", summary.passwords_imported),
        ("Cookies", summary.cookies_imported),
        ("Spaces", summary.spaces_imported),
        ("Essentials", summary.essentials_imported),
    ]
    .into_iter()
    .filter(|(_, count)| *count > 0)
    .collect();

    let mut counts_box = rect()
        .width(Size::fill())
        .padding(Gaps::new(12.0, 14.0, 12.0, 14.0))
        .corner_radius(CornerRadius::new_all(12.0))
        .background(well_bg)
        .border(
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(well_border),
        )
        .spacing(8.0);

    if rows.is_empty() {
        counts_box = counts_box.child(
            label()
                .text("All items from this source were already present in Zendia.")
                .font_size(12.5)
                .color(muted_fg),
        );
    } else {
        for (name, count) in rows {
            counts_box = counts_box.child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .child(label().text(name).font_size(13.0).color(title_fg)),
                    )
                    .child(
                        label()
                            .text(count.to_string())
                            .font_size(13.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(title_fg),
                    ),
            );
        }
    }

    let ok_fg = if is_dark {
        Color::from_rgb(110, 231, 183)
    } else {
        Color::from_rgb(5, 150, 105)
    };
    let mut col = rect()
        .width(Size::fill())
        .spacing(12.0)
        .child(
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(10.0)
                .child(Icon::new("check").size(IconSize::Large).color(ok_fg))
                .child(
                    rect()
                        .spacing(2.0)
                        .child(
                            label()
                                .text("Import complete")
                                .font_size(14.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(title_fg),
                        )
                        .child(
                            label()
                                .text(format!("{} — {}", summary.source_name, summary.profile_name))
                                .font_size(12.0)
                                .color(muted_fg),
                        ),
                ),
        )
        .child(counts_box);

    if !summary.warnings.is_empty() {
        let warn_bg = Rgba::from_rgb_alpha(245, 158, 11, if is_dark { 0.16 } else { 0.11 }).to_color();
        let warn_fg = if is_dark {
            Color::from_rgb(253, 230, 138)
        } else {
            Color::from_rgb(146, 64, 14)
        };
        let mut warn_box = rect()
            .width(Size::fill())
            .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(warn_bg)
            .spacing(4.0);
        for w in &summary.warnings {
            warn_box = warn_box.child(label().text(w.clone()).font_size(12.0).color(warn_fg));
        }
        col = col.child(warn_box);
    }
    col.into_element()
}

// =====================================================================================================================
// Default Browser Prompt Card
// =====================================================================================================================

/// Liquid Glass startup prompt card matching Firefox's "Make Zendia your default browser?" dialog.
#[derive(Clone, PartialEq)]
pub struct DefaultBrowserPromptCard {
    pub state: DefaultBrowserState,
    /// The "Don't ask again" tick, held by whoever can also close the prompt. `None` keeps it in the card.
    pub dont_ask_again: Option<State<bool>>,
    pub key: DiffKey,
}

impl KeyExt for DefaultBrowserPromptCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl DefaultBrowserPromptCard {
    pub fn new(state: DefaultBrowserState) -> Self {
        Self {
            state,
            dont_ask_again: None,
            key: DiffKey::None,
        }
    }
}

impl Component for DefaultBrowserPromptCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let own_tick = use_state(|| false);
        let mut dont_ask_again = self.dont_ask_again.unwrap_or(own_tick);
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let title_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);

        let dismiss_core = core.clone();
        let set_core = core.clone();
        let busy = self.state.making_default;
        let checked = *dont_ask_again.read();

        let err_el = self.state.last_error.clone().map(|err| {
            let err_bg = Rgba::from_rgb_alpha(239, 68, 68, if is_dark { 0.18 } else { 0.10 }).to_color();
            let err_fg = if is_dark {
                Color::from_rgb(252, 165, 165)
            } else {
                Color::from_rgb(185, 28, 28)
            };
            rect()
                .width(Size::fill())
                .padding(Gaps::new(8.0, 11.0, 8.0, 11.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(err_bg)
                .child(label().text(err).font_size(12.0).color(err_fg))
        });

        surface_glass(16.0)
            .width(Size::px(DEFAULT_PROMPT_WIDTH))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                    .spacing(14.0)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::start())
                            .spacing(12.0)
                            .child(
                                rect()
                                    .width(Size::px(38.0))
                                    .height(Size::px(38.0))
                                    .corner_radius(CornerRadius::new_all(10.0))
                                    .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
                                    .center()
                                    .child(Icon::new("default-browser").size(IconSize::Large).role(ThemeRole::Accent)),
                            )
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(4.0)
                                    .child(
                                        label()
                                            .text("Make Zendia your default browser?")
                                            .font_size(15.5)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(title_fg),
                                    )
                                    .child(
                                        label()
                                            .text("Open web links and HTML pages from other applications directly in Zendia.")
                                            .font_size(12.5)
                                            .color(muted_fg),
                                    ),
                            ),
                    )
                    .maybe_child(err_el)
                    .child(GlassCheckboxRow {
                        label: "Don't ask again".to_string(),
                        subtitle: None,
                        checked,
                        on_toggle: EventHandler::new(move |next: bool| dont_ask_again.set(next)),
                        key: DiffKey::from(&"db-dont-ask"),
                    })
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::end())
                            .spacing(8.0)
                            .child(GlassActionButton {
                                label: "Not now".to_string(),
                                icon: None,
                                primary: false,
                                enabled: !busy,
                                on_press: EventHandler::new(move |_| {
                                    dismiss_core.invoke_or_log(Command::DefaultBrowserDismissPrompt {
                                        dont_ask_again: *dont_ask_again.peek(),
                                    });
                                }),
                                key: DiffKey::from(&"db-not-now"),
                            })
                            .child(GlassActionButton {
                                label: if busy {
                                    "Setting…".to_string()
                                } else {
                                    "Set as default browser".to_string()
                                },
                                icon: Some("default-browser".to_string()),
                                primary: true,
                                enabled: !busy,
                                on_press: EventHandler::new(move |_| {
                                    // NB: Windows only opens its own settings from here, so "Don't ask again" has to
                                    //     be kept whichever button is pressed.
                                    if *dont_ask_again.peek() {
                                        set_core.invoke_or_log(Command::DefaultBrowserDismissPrompt {
                                            dont_ask_again: true,
                                        });
                                    }
                                    set_core.invoke_in_background(Command::DefaultBrowserSet);
                                }),
                                key: DiffKey::from(&"db-make-default"),
                            }),
                    ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// =====================================================================================================================
// Sub-components (every component keeps all Freya hooks strictly at the top of `render`)
// =====================================================================================================================

#[derive(Clone, PartialEq)]
struct BrowserSourceChip {
    source_key: String,
    name: String,
    selected: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for BrowserSourceChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for BrowserSourceChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let press = use_liquid_press(true);
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let is_hovered = hovered;

        let bg = if self.selected {
            theme
                .rgba(ThemeRole::Accent)
                .with_alpha(if is_dark { 0.24 } else { 0.16 })
                .to_color()
        } else if is_hovered {
            if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color()
            }
        } else if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.05).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.035).to_color()
        };
        let border = if self.selected {
            theme.color(ThemeRole::Accent)
        } else if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color()
        };

        let on_press = self.on_press.clone();
        let pad = Gaps::new(7.0, 12.0, 7.0, 10.0);
        press.attach(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Fixed(10.0)))
                    .child(press.lift_in(Corners::Fixed(10.0), pad))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(7.0)
                    .padding(pad)
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(bg)
                    .border(Border::new().width(1.25).alignment(BorderAlignment::Inner).fill(border))
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |_| on_press.call(()))
                    .child(brand_logo_element(&self.source_key, 17.0))
                    .child(
                        label()
                            .text(self.name.clone())
                            .font_size(12.5)
                            .font_weight(if self.selected {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .color(theme.color(ThemeRole::Text)),
                    ),
                Some(feedback),
            ),
            None,
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ProfileChip {
    label: String,
    selected: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for ProfileChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ProfileChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let bg = if self.selected {
            theme.color(ThemeRole::Accent)
        } else if hovered {
            if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
            }
        } else if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.045).to_color()
        };
        let fg = if self.selected {
            theme.color(ThemeRole::TextOnAccent)
        } else {
            theme.color(ThemeRole::Text)
        };
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(999.0)))
                .padding(Gaps::new(5.0, 11.0, 5.0, 11.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(bg)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_press.call(()))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(fg),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct GlassCheckboxRow {
    label: String,
    subtitle: Option<String>,
    checked: bool,
    on_toggle: EventHandler<bool>,
    key: DiffKey,
}

impl KeyExt for GlassCheckboxRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for GlassCheckboxRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let row_bg = if hovered {
            if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.05).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.035).to_color()
            }
        } else {
            Color::TRANSPARENT
        };

        let next = !self.checked;
        let on_row_toggle = self.on_toggle.clone();
        let on_box_toggle = self.on_toggle.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(8.0)))
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::start())
                .spacing(10.0)
                .padding(Gaps::new(5.0, 6.0, 5.0, 6.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(row_bg)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_row_toggle.call(next))
                .child(
                    rect()
                        .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                        .child(KitCheckbox::new(self.checked).on_toggle(move |checked| on_box_toggle.call(checked))),
                )
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(1.0)
                        .child(
                            label()
                                .text(self.label.clone())
                                .font_size(13.0)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child(self.subtitle.clone().map(|sub| {
                            label()
                                .text(sub)
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted))
                        })),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct GlassActionButton {
    label: String,
    icon: Option<String>,
    primary: bool,
    enabled: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for GlassActionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for GlassActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let press = use_liquid_press(self.enabled);
        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let is_hovered = hovered && self.enabled;

        let (bg, fg, border) = if self.primary {
            let base = theme.color(ThemeRole::Accent);
            let bg = if !self.enabled {
                theme.rgba(ThemeRole::Accent).with_alpha(0.35).to_color()
            } else if is_hovered {
                theme.rgba(ThemeRole::Accent).with_alpha(0.88).to_color()
            } else {
                base
            };
            (bg, theme.color(ThemeRole::TextOnAccent), Color::TRANSPARENT)
        } else {
            let bg = if is_hovered {
                if is_dark {
                    Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color()
                } else {
                    Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
                }
            } else if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.045).to_color()
            };
            let border = if is_dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color()
            };
            let fg = if self.enabled {
                theme.color(ThemeRole::Text)
            } else {
                theme.color(ThemeRole::TextMuted)
            };
            (bg, fg, border)
        };

        let enabled = self.enabled;
        let on_press = self.on_press.clone();
        let pad = Gaps::new(7.0, 14.0, 7.0, 14.0);
        press.attach(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Fixed(9.0)))
                    .child(press.lift_in(Corners::Fixed(9.0), pad))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .padding(pad)
                    .corner_radius(CornerRadius::new_all(9.0))
                    .background(bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                    .cursor(if enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |_| {
                        if enabled {
                            on_press.call(());
                        }
                    })
                    .maybe_child(
                        self.icon
                            .clone()
                            .map(|ic| Icon::new(ic).size(IconSize::Regular).color(fg)),
                    )
                    .child(
                        label()
                            .text(self.label.clone())
                            .font_size(12.5)
                            .font_weight(FontWeight::MEDIUM)
                            .color(fg),
                    ),
                Some(feedback),
            ),
            None,
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn pick_import_file(kind: ImportFileKind, on_picked: impl FnOnce(String) + 'static) {
    let (tx, rx) = async_channel::bounded(1);
    let _ = std::thread::Builder::new()
        .name("zendia-import-file-picker".to_string())
        .spawn(move || {
            let picked = match kind {
                ImportFileKind::BookmarksHtml => rfd::FileDialog::new()
                    .set_title("Import Bookmarks")
                    .add_filter("Bookmarks (HTML, JSON)", &["html", "htm", "json", "jsonlz4"])
                    .pick_file(),
                ImportFileKind::PasswordsCsv => rfd::FileDialog::new()
                    .set_title("Import Passwords CSV")
                    .add_filter("CSV", &["csv"])
                    .pick_file(),
            };
            let _ = tx.send_blocking(picked);
        });
    spawn(async move {
        if let Ok(Some(path)) = rx.recv().await {
            on_picked(path.to_string_lossy().into_owned());
        }
    });
}
