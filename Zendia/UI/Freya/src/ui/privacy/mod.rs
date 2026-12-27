/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass modal dialogs for Privacy & Security:
//! - Clear Recent History / Clear Browsing Data / Settings for Clearing History (`sanitize_v2` / `sanitize.ftl`)
//! - Certificate Manager (trusted Linux system root CAs)

use crate::ui::chrome::menus::AnchorRect;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{
    GlassPanel, Icon, IconButton, IconSize, KitCheckbox, PopupHorizontalAlign, PopupPresence, Spinner,
    anchor_popup_origin, focus_ring_border, surface_glass, use_interactive_feedback, use_surface_theme,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::SettingsPalette;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::privacy::{
    CertificateSummary, ClearDataDialogMode, ClearDataDialogState, ClearDataItem, ClearTimeSpan, format_data_size,
};

const CLEAR_DIALOG_WIDTH: f32 = 516.0;
const CERTS_DIALOG_WIDTH: f32 = 588.0;

// =====================================================================================================================
// Window-root overlays
// =====================================================================================================================

/// Liquid Glass overlay for Clear Recent History / Clear Browsing Data / Settings for Clearing History.
///
/// Mounted both in `BrowserWindow` (`for_settings: false`) and in `SettingsView` (`for_settings: true`) so dialogs
/// triggered from the Settings OS window open cleanly over the Settings window, while dialogs opened from the browser
/// (`Ctrl+Shift+Delete`, App menu, History rail, Command Palette) open over the focused browser window.
#[derive(Clone, PartialEq)]
pub struct ClearDataDialogOverlay {
    pub for_settings: bool,
}

impl ClearDataDialogOverlay {
    pub fn for_browser() -> Self {
        Self { for_settings: false }
    }

    pub fn for_settings() -> Self {
        Self { for_settings: true }
    }
}

impl Component for ClearDataDialogOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut ever_opened = use_state(|| false);
        let (state, focused) = {
            use crate::ui::core_view::SliceMask;
            let settings_model = core.read_slices(SliceMask::SETTINGS);
            if !settings_model.privacy.clear_dialog.open {
                (settings_model.privacy.clear_dialog.clone(), None)
            } else {
                drop(settings_model);
                let model = core.read_slices(SliceMask::SETTINGS | SliceMask::LAYOUT);
                (model.privacy.clear_dialog.clone(), model.focused_window())
            }
        };
        let window_matches = if self.for_settings {
            state.opened_from_settings
        } else {
            !state.opened_from_settings && core.window_id().is_none_or(|window| focused == Some(window))
        };
        let is_open = state.open && window_matches;
        if is_open && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if !is_open && !*ever_opened.peek() {
            return rect().into_element();
        }
        let clearing = state.clearing;

        let scrim_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(0, 0, 0, 0.38).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.16).to_color(),
        };

        let esc_core = core.clone();
        let scrim_core = core.clone();

        PopupPresence::centered(is_open)
            .animate_on_mount(true)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 2))
            .backdrop_color(scrim_bg)
            .on_escape(move |_| {
                if !clearing {
                    esc_core.invoke_or_log(Command::ClearDataDialogClose);
                }
            })
            .on_backdrop_mouse_down(move |_| {
                if !clearing {
                    scrim_core.invoke_or_log(Command::ClearDataDialogClose);
                }
            })
            .child(ClearDataDialogCard {
                state,
                key: DiffKey::from(&"clear-data-dialog-card"),
            })
            .into_element()
    }
}

/// Liquid Glass overlay rendering the read-only system Certificate Manager over Settings.
#[derive(Clone, PartialEq)]
pub struct CertificatesDialogOverlay;

impl Component for CertificatesDialogOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut ever_opened = use_state(|| false);
        let (is_open, source, certs) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::SETTINGS);
            (
                model.privacy.certificates_open,
                model.privacy.certificates_source.clone(),
                model.privacy.certificates.clone(),
            )
        };
        if is_open && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if !is_open && !*ever_opened.peek() {
            return rect().into_element();
        }

        let scrim_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(0, 0, 0, 0.38).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.16).to_color(),
        };

        let esc_core = core.clone();
        let scrim_core = core.clone();

        PopupPresence::centered(is_open)
            .animate_on_mount(true)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 2))
            .backdrop_color(scrim_bg)
            .on_escape(move |_| {
                esc_core.invoke_or_log(Command::PrivacyCertificatesClose);
            })
            .on_backdrop_mouse_down(move |_| {
                scrim_core.invoke_or_log(Command::PrivacyCertificatesClose);
            })
            .child(CertificatesDialogCard {
                source_bundle: source,
                certificates: certs,
                key: DiffKey::from(&"certificates-dialog-card"),
            })
            .into_element()
    }
}

// =====================================================================================================================
// Clear Browsing Data / Clear Recent History Dialog Card
// =====================================================================================================================

/// Reusable Liquid Glass card for Clear Recent History / Clear Data / Settings for Clearing History.
#[derive(Clone, PartialEq)]
pub struct ClearDataDialogCard {
    pub state: ClearDataDialogState,
    pub key: DiffKey,
}

impl KeyExt for ClearDataDialogCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ClearDataDialogCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let state = &self.state;
        let is_shutdown_prefs = state.mode == ClearDataDialogMode::ClearOnShutdown;
        let show_time_span = !is_shutdown_prefs;
        let can_confirm = state.accept_enabled();
        let clearing = state.clearing;

        let title_text = state.mode.title();
        let subtitle_text = if is_shutdown_prefs {
            "When I quit Zendia, it should automatically clear all:"
        } else {
            "Choose the time range and items to remove from Zendia."
        };
        let header_role = if is_shutdown_prefs {
            ThemeRole::Accent
        } else {
            ThemeRole::Danger
        };
        let header_icon = if is_shutdown_prefs { "privacy" } else { "delete" };

        let close_core = core.clone();
        let cancel_core = core.clone();
        let confirm_core = core.clone();
        let enter_core = core.clone();
        let span_core = core.clone();

        let item_rows: Vec<Element> = ClearDataItem::ALL
            .iter()
            .copied()
            .map(|item| {
                let checked = item.is_checked(state.selection);
                let (title, description) = match item {
                    ClearDataItem::BrowsingHistoryAndDownloads => (
                        if is_shutdown_prefs {
                            "Browsing & download history"
                        } else {
                            "History"
                        },
                        "Clears browsing and download history, recently closed tabs and windows",
                    ),
                    ClearDataItem::CookiesAndStorage => (
                        "Cookies and site data",
                        "May sign you out of sites or empty shopping carts",
                    ),
                    ClearDataItem::Cache => ("Temporary cached files and pages", "Helps pages load faster"),
                    ClearDataItem::FormData => ("Saved form info", "Includes text entered into forms and search bars"),
                    ClearDataItem::SiteSettings => (
                        "Site settings",
                        "Includes per-site permissions and content blocker exceptions",
                    ),
                };
                let size_suffix = if is_shutdown_prefs {
                    None
                } else {
                    match item {
                        ClearDataItem::CookiesAndStorage => {
                            if state.estimating {
                                Some("Calculating…".to_string())
                            } else {
                                state.sizes.map(|s| {
                                    let bytes = if state.time_span == ClearTimeSpan::Everything {
                                        s.total_site_data_size
                                    } else {
                                        s.site_data_size_since
                                    };
                                    format_data_size(bytes)
                                })
                            }
                        }
                        ClearDataItem::Cache => {
                            if state.estimating {
                                Some("Calculating…".to_string())
                            } else {
                                state.sizes.map(|s| {
                                    let bytes = if state.time_span == ClearTimeSpan::Everything {
                                        s.total_cache_size
                                    } else {
                                        s.cache_size_since
                                    };
                                    format_data_size(bytes)
                                })
                            }
                        }
                        _ => None,
                    }
                };
                let toggle_core = core.clone();
                ClearDataCheckRow {
                    title: title.to_string(),
                    size_suffix,
                    description: description.to_string(),
                    checked,
                    disabled: clearing,
                    on_toggle: EventHandler::new(move |next| {
                        toggle_core.invoke_or_log(Command::ClearDataToggleItem { item, checked: next });
                    }),
                    key: DiffKey::from(&format!("clear-item-{}", item.as_str())),
                }
                .into_element()
            })
            .collect();

        let warning_banner = state.warning_headline().map(|headline| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .background(theme.rgba(ThemeRole::Warning).with_alpha(0.14).to_color())
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.rgba(ThemeRole::Warning).with_alpha(0.38).to_color()),
                )
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::start())
                .spacing(10.0)
                .child(
                    rect()
                        .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                        .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Warning)),
                )
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .child(
                            label()
                                .text(headline)
                                .font_size(12.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .child(
                            label()
                                .text("This action cannot be undone.")
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                )
        });

        let estimating_row = (show_time_span && state.estimating).then(|| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
                .child(Spinner::new(13.0, theme.color(ThemeRole::TextMuted)))
                .child(
                    label()
                        .text("Calculating site data and cache size…")
                        .font_size(11.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
        });

        let error_banner = state.last_error.as_ref().map(|msg| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(theme.rgba(ThemeRole::Danger).with_alpha(0.14).to_color())
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.rgba(ThemeRole::Danger).with_alpha(0.36).to_color()),
                )
                .child(
                    label()
                        .text(msg.clone())
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Danger)),
                )
        });

        surface_glass(16.0).child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt(title_text)
                .width(Size::px(CLEAR_DIALOG_WIDTH))
                .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                .spacing(14.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) && can_confirm {
                        e.stop_propagation();
                        e.prevent_default();
                        enter_core.invoke_or_log(Command::ClearDataConfirm);
                    }
                })
                // Header
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::start())
                        .spacing(12.0)
                        .child(
                            rect()
                                .width(Size::px(36.0))
                                .height(Size::px(36.0))
                                .corner_radius(CornerRadius::new_all(10.0))
                                .background(theme.rgba(header_role).with_alpha(0.14).to_color())
                                .center()
                                .child(Icon::new(header_icon).size(IconSize::Regular).role(header_role)),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(2.0)
                                .child(
                                    label()
                                        .text(title_text)
                                        .font_size(16.0)
                                        .font_weight(FontWeight::BOLD)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .child(
                                    label()
                                        .text(subtitle_text)
                                        .font_size(12.5)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        )
                        .child(
                            IconButton::new("close", "Close")
                                .size(26.0)
                                .icon_size(IconSize::Regular)
                                .on_press(move |_| {
                                    if !clearing {
                                        close_core.invoke_or_log(Command::ClearDataDialogClose);
                                    }
                                }),
                        ),
                )
                // Time range selector
                .maybe_child(show_time_span.then(|| ClearTimeSpanPicker {
                    selected: state.time_span,
                    disabled: clearing,
                    on_select: EventHandler::new(move |span| {
                        span_core.invoke_or_log(Command::ClearDataSetTimeSpan { time_span: span });
                    }),
                    key: DiffKey::from(&"clear-time-span-picker"),
                }))
                .maybe_child(warning_banner)
                .maybe_child(estimating_row)
                // Checkbox group card
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                        .spacing(6.0)
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(palette.card_bg)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(palette.card_border),
                        )
                        .children(item_rows),
                )
                .maybe_child(error_banner)
                // Footer actions
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .main_align(Alignment::SpaceBetween)
                        .cross_align(Alignment::center())
                        .spacing(12.0)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .maybe_child(clearing.then(|| {
                                    rect()
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(8.0)
                                        .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                                        .child(
                                            label()
                                                .text("Clearing selected data…")
                                                .font_size(12.0)
                                                .color(theme.color(ThemeRole::TextMuted)),
                                        )
                                })),
                        )
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .child(DialogActionButton {
                                    label: "Cancel".to_string(),
                                    variant: DialogButtonVariant::Secondary,
                                    disabled: clearing,
                                    on_press: EventHandler::new(move |_| {
                                        cancel_core.invoke_or_log(Command::ClearDataDialogClose);
                                    }),
                                    key: DiffKey::from(&"clear-btn-cancel"),
                                })
                                .child(DialogActionButton {
                                    label: state.accept_button_label().to_string(),
                                    variant: if is_shutdown_prefs {
                                        DialogButtonVariant::Primary
                                    } else {
                                        DialogButtonVariant::DangerSolid
                                    },
                                    disabled: !can_confirm,
                                    on_press: EventHandler::new(move |_| {
                                        confirm_core.invoke_or_log(Command::ClearDataConfirm);
                                    }),
                                    key: DiffKey::from(&"clear-btn-confirm"),
                                }),
                        ),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ClearDataCheckRow {
    title: String,
    size_suffix: Option<String>,
    description: String,
    checked: bool,
    disabled: bool,
    on_toggle: EventHandler<bool>,
    key: DiffKey,
}

impl KeyExt for ClearDataCheckRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ClearDataCheckRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let checked = self.checked;
        let on_toggle_row = self.on_toggle.clone();
        let on_toggle_box = self.on_toggle.clone();
        let bg = feedback.background(Color::TRANSPARENT, palette.row_hover_bg, palette.row_hover_bg);

        let full_title = match &self.size_suffix {
            Some(sz) => format!("{} ({sz})", self.title),
            None => self.title.clone(),
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 8.0, 6.0, 6.0))
            .corner_radius(CornerRadius::new_all(7.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::start())
            .spacing(10.0)
            .opacity(if enabled { 1.0 } else { 0.55 })
            .cursor(if enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if enabled {
                    on_toggle_row.call(!checked);
                }
            })
            .child(
                rect().padding(Gaps::new(2.0, 0.0, 0.0, 0.0)).child(
                    KitCheckbox::new(checked)
                        .disabled(!enabled)
                        .on_toggle(move |next| on_toggle_box.call(next)),
                ),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        label()
                            .text(full_title)
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(
                        label()
                            .text(self.description.clone())
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ClearTimeSpanPicker {
    selected: ClearTimeSpan,
    disabled: bool,
    on_select: EventHandler<ClearTimeSpan>,
    key: DiffKey,
}

impl KeyExt for ClearTimeSpanPicker {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ClearTimeSpanPicker {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let mut open = use_state(|| false);
        let mut trigger_area = use_state(|| None::<Area>);

        let is_open = *open.read() && enabled;
        let area_val = *trigger_area.read();
        let popup_width = area_val.map(|a| a.width().max(240.0)).unwrap_or(260.0);
        let popup_height = 5.0 * 32.0 + 22.0;
        let origin = area_val
            .map(|a| {
                let anchor = AnchorRect {
                    x: a.min_x(),
                    y: a.min_y(),
                    width: a.width(),
                    height: a.height(),
                };
                anchor_popup_origin(
                    anchor,
                    (popup_width, popup_height),
                    (1440.0, 900.0),
                    PopupHorizontalAlign::Start,
                    4.0,
                    8.0,
                )
            })
            .unwrap_or((0.0, 0.0));

        let btn_bg = feedback.background(
            palette.menulist_bg,
            palette.menulist_hover_bg,
            palette.menulist_hover_bg,
        );

        let mut option_rows: Vec<Element> = Vec::new();
        for span in ClearTimeSpan::ALL.iter().copied() {
            if span == ClearTimeSpan::Everything {
                option_rows.push(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(1.0))
                        .margin(Gaps::new(3.0, 6.0, 3.0, 6.0))
                        .background(palette.divider)
                        .into_element(),
                );
            }
            let is_selected = span == self.selected;
            let on_select = self.on_select.clone();
            option_rows.push(
                TimeSpanOptionRow {
                    label: span.label().to_string(),
                    selected: is_selected,
                    on_press: EventHandler::new(move |_| {
                        on_select.call(span);
                        open.set(false);
                    }),
                    key: DiffKey::from(&format!("span-opt-{}", span.as_str())),
                }
                .into_element(),
            );
        }

        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .spacing(14.0)
            .child(
                label()
                    .text("When:")
                    .font_size(13.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .on_sized(move |e: Event<SizedEventData>| trigger_area.set_if_modified(Some(e.area)))
                    .child(
                        liquid.attach(
                            rect()
                                .child(liquid.lift_in(Corners::Fixed(7.0), Gaps::new(7.0, 12.0, 7.0, 12.0)))
                                .a11y_role(AccessibilityRole::ComboBox)
                                .a11y_alt(format!("When: {}", self.selected.label()))
                                .width(Size::fill())
                                .min_height(Size::px(34.0))
                                .padding(Gaps::new(7.0, 12.0, 7.0, 12.0))
                                .corner_radius(CornerRadius::new_all(7.0))
                                .background(btn_bg)
                                .border(
                                    Border::new()
                                        .width(1.0)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(if is_open {
                                            theme.color(ThemeRole::Accent)
                                        } else {
                                            palette.card_border
                                        }),
                                )
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .main_align(Alignment::SpaceBetween)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .cursor(if enabled {
                                    CursorIcon::Pointer
                                } else {
                                    CursorIcon::Default
                                })
                                .on_pointer_over(feedback.on_pointer_over())
                                .on_pointer_out(feedback.on_pointer_out())
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    if enabled {
                                        let next = !*open.peek();
                                        open.set(next);
                                    }
                                })
                                .child(
                                    label()
                                        .width(Size::flex(1.0))
                                        .text(self.selected.label())
                                        .font_size(13.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1),
                                )
                                .child(
                                    Icon::new("chevron-down")
                                        .size(IconSize::Regular)
                                        .role(ThemeRole::TextMuted),
                                ),
                            Some(feedback),
                        ),
                    ),
            )
            .child(
                PopupPresence::anchored(is_open, origin)
                    .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 5))
                    .on_escape(move |_| open.set(false))
                    .button(area_val.map(AnchorRect::from_area))
                    .on_backdrop_mouse_down(move |_| open.set(false))
                    .child(
                        GlassPanel::new()
                            .width(Size::px(popup_width))
                            .padding(Gaps::new_all(5.0))
                            .spacing(2.0)
                            .corner_radius(10.0)
                            .children(option_rows),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct TimeSpanOptionRow {
    label: String,
    selected: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for TimeSpanOptionRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for TimeSpanOptionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let on_press = self.on_press.clone();
        let rest_bg = if self.selected {
            theme.rgba(ThemeRole::Accent).with_alpha(0.13).to_color()
        } else {
            Color::TRANSPARENT
        };
        let bg = feedback.background(rest_bg, theme.color(ThemeRole::Hover), theme.color(ThemeRole::Hover));

        rect()
            .width(Size::fill())
            .min_height(Size::px(30.0))
            .padding(Gaps::new(5.0, 10.0, 5.0, 10.0))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(self.label.clone())
                    .font_size(12.5)
                    .font_weight(if self.selected {
                        FontWeight::SEMI_BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .color(if self.selected {
                        theme.color(ThemeRole::Accent)
                    } else {
                        theme.color(ThemeRole::Text)
                    })
                    .max_lines(1),
            )
            .maybe_child(
                self.selected
                    .then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// =====================================================================================================================
// Certificate Manager Dialog Card
// =====================================================================================================================

/// Reusable Liquid Glass card listing trusted system root Certificate Authorities.
#[derive(Clone, PartialEq)]
pub struct CertificatesDialogCard {
    pub source_bundle: String,
    pub certificates: Vec<CertificateSummary>,
    pub key: DiffKey,
}

impl KeyExt for CertificatesDialogCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CertificatesDialogCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let search = use_state(String::new);

        let query = search.read().trim().to_ascii_lowercase();
        let total = self.certificates.len();
        let filtered: Vec<CertificateSummary> = self
            .certificates
            .iter()
            .filter(|cert| {
                query.is_empty()
                    || cert.name.to_ascii_lowercase().contains(&query)
                    || cert.organization.to_ascii_lowercase().contains(&query)
                    || cert.not_after.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let close_core = core.clone();
        let done_core = core.clone();
        let subtitle = if self.source_bundle.is_empty() {
            format!("{total} trusted system Certificate Authorities")
        } else {
            format!(
                "{total} trusted system Certificate Authorities · {}",
                self.source_bundle
            )
        };

        let rows: Vec<Element> = if filtered.is_empty() {
            vec![
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(18.0, 12.0, 18.0, 12.0))
                    .center()
                    .child(
                        label()
                            .text(if total == 0 {
                                "No system CA bundle found in standard Linux trust store paths."
                            } else {
                                "No certificates match your filter."
                            })
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .into_element(),
            ]
        } else {
            filtered
                .into_iter()
                .enumerate()
                .map(|(idx, cert)| {
                    let org = if !cert.organization.is_empty() && cert.organization != cert.name {
                        cert.organization.clone()
                    } else {
                        "Trusted Root CA".to_string()
                    };
                    rect()
                        .key(format!("cert-{idx}"))
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(palette.card_bg)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(palette.card_border),
                        )
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(Icon::new("lock").size(IconSize::Regular).role(ThemeRole::Accent))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(2.0)
                                .child(
                                    label()
                                        .text(cert.name)
                                        .font_size(12.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .child(
                                    label()
                                        .text(org)
                                        .font_size(11.0)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .maybe_child((!cert.not_after.is_empty()).then(|| {
                            label()
                                .text(format!("Expires {}", cert.not_after))
                                .font_size(10.5)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::TextMuted))
                        }))
                        .into_element()
                })
                .collect()
        };

        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();

        surface_glass(16.0).child(
            rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Certificate Manager")
                .width(Size::px(CERTS_DIALOG_WIDTH))
                .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
                .spacing(12.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                // Header
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::start())
                        .spacing(12.0)
                        .child(
                            rect()
                                .width(Size::px(36.0))
                                .height(Size::px(36.0))
                                .corner_radius(CornerRadius::new_all(10.0))
                                .background(theme.rgba(ThemeRole::Accent).with_alpha(0.14).to_color())
                                .center()
                                .child(Icon::new("lock").size(IconSize::Regular).role(ThemeRole::Accent)),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(2.0)
                                .child(
                                    label()
                                        .text("Certificate Manager")
                                        .font_size(16.0)
                                        .font_weight(FontWeight::BOLD)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .child(
                                    label()
                                        .text(subtitle)
                                        .font_size(12.0)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .child(
                            IconButton::new("close", "Close")
                                .size(26.0)
                                .icon_size(IconSize::Regular)
                                .on_press(move |_| {
                                    close_core.invoke_or_log(Command::PrivacyCertificatesClose);
                                }),
                        ),
                )
                // Scope note
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(theme.rgba(ThemeRole::Accent).with_alpha(0.09).to_color())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::start())
                        .spacing(8.0)
                        .child(
                            rect()
                                .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                                .child(Icon::new("info").size(IconSize::Regular).role(ThemeRole::Accent)),
                        )
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(
                                    "Showing read-only system root certificates. Importing custom roots, managing client \
                                     certificates, and server exceptions require Ladybird engine support.",
                                )
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                )
                // Filter bar
                .child(
                    TextField::new(search)
                        .placeholder("Filter by authority, organization, or ID…")
                        .width(Size::fill())
                        .background(well)
                        .focus_background(well)
                        .border(palette.input_border, 1.0)
                        .focus_border(theme.color(ThemeRole::Accent), 1.5)
                        .corner_radius(CornerRadius::new_all(8.0))
                        .padding(Gaps::new(7.0, 10.0, 7.0, 10.0)),
                )
                // Certificate list
                .child(
                    ScrollView::new()
                        .width(Size::fill())
                        .height(Size::px(300.0))
                        .child(rect().width(Size::fill()).spacing(6.0).children(rows)),
                )
                // Footer
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .child(DialogActionButton {
                            label: "Done".to_string(),
                            variant: DialogButtonVariant::Primary,
                            disabled: false,
                            on_press: EventHandler::new(move |_| {
                                done_core.invoke_or_log(Command::PrivacyCertificatesClose);
                            }),
                            key: DiffKey::from(&"certs-btn-done"),
                        }),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// =====================================================================================================================
// Shared Liquid Press Dialog Action Button
// =====================================================================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogButtonVariant {
    Secondary,
    Primary,
    DangerSolid,
}

#[derive(Clone, PartialEq)]
struct DialogActionButton {
    label: String,
    variant: DialogButtonVariant,
    disabled: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for DialogActionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DialogActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();

        let (rest_bg, hover_bg, pressed_bg, fg, border_col) = match self.variant {
            DialogButtonVariant::Primary => {
                let accent = theme.rgba(ThemeRole::Accent);
                (
                    accent.to_color(),
                    accent.with_alpha(0.90).to_color(),
                    accent.with_alpha(0.78).to_color(),
                    theme.color(ThemeRole::TextOnAccent),
                    Color::TRANSPARENT,
                )
            }
            DialogButtonVariant::DangerSolid => {
                let danger = theme.rgba(ThemeRole::Danger);
                (
                    danger.to_color(),
                    danger.with_alpha(0.88).to_color(),
                    danger.with_alpha(0.76).to_color(),
                    Color::WHITE,
                    Color::TRANSPARENT,
                )
            }
            DialogButtonVariant::Secondary => match theme.scheme {
                ResolvedScheme::Dark => (
                    Rgba::from_rgb_alpha(255, 255, 255, 0.09).to_color(),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.15).to_color(),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.21).to_color(),
                    theme.color(ThemeRole::Text),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color(),
                ),
                ResolvedScheme::Light => (
                    Rgba::from_rgb_alpha(20, 24, 40, 0.06).to_color(),
                    Rgba::from_rgb_alpha(20, 24, 40, 0.11).to_color(),
                    Rgba::from_rgb_alpha(20, 24, 40, 0.16).to_color(),
                    theme.color(ThemeRole::Text),
                    Rgba::from_rgb_alpha(20, 24, 40, 0.14).to_color(),
                ),
            },
        };

        let bg = feedback.background(rest_bg, hover_bg, pressed_bg);
        let border = focus_ring_border(
            enabled && focus() == Focus::Keyboard,
            &theme,
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(border_col),
        );

        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(8.0), Gaps::new(0.0, 16.0, 0.0, 16.0)))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .min_width(Size::px(82.0))
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .border(border)
                .opacity(if enabled { 1.0 } else { 0.45 })
                .center()
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled {
                        on_press.call(());
                    }
                })
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(fg)
                        .max_lines(1),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
