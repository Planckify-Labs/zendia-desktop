/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Full-page translation address bar popover (`#full-page-translations-panel` in Firefox 160 / old Zendia),
//! rendered as a Zendia Liquid Glass anchored card.
//!
//! Supports every Firefox Translations panel state:
//! - First-run intro ("Translate this page?" with privacy subtitle)
//! - Default offer ("Translate from" / "Translate to" + Translate / Cancel)
//! - Revisit ("This page is translated from X to Y" + Translate to + Show original / Translate)
//! - Unsupported language ("Change source language" + Got it)
//! - Downloading / Translating ("Please wait…" spinner) & Error ("Try again")
//! - Gear settings view ("Always translate {lang}", "Never translate {lang}", "Never translate this site",
//!   "Always offer to translate", optional "Use higher-quality models", "Manage languages")

use crate::ui::chrome::address_bar::site_panel::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, KitCheckbox, MorphPopup, Spinner, surface_glass, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::translation::{
    PageTranslationStatus, SUPPORTED_LANGUAGES, TranslationAction, canonical_translation_tag, is_same_language,
    language_display_name,
};

const PANEL_WIDTH: f32 = 356.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LangDropdown {
    Source,
    Target,
}

/// Window-root anchored overlay hosting [`TranslationPanelCard`] under the address bar translate button.
#[derive(Clone, PartialEq)]
pub struct TranslationPanelOverlay;

impl Component for TranslationPanelOverlay {
    fn render(&self) -> impl IntoElement {
        let state = use_address_bar_state();
        let current = *state.translation_panel.read();
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;
        let mut open_seq = use_state(|| 0u64);
        let mut last = use_state(|| None::<(TabId, bool)>);
        // The tab it was last opened for, so its card stays on the glass while the panel goes back into its button.
        let mut last_tab = use_state(|| None::<TabId>);
        let mut ever_opened = use_state(|| current.is_some());
        let mut card_height = use_state(|| None::<f32>);

        if *last.peek() != current {
            last.set(current);
            if let Some((tab_id, _)) = current {
                if !*ever_opened.peek() {
                    ever_opened.set(true);
                }
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
                last_tab.set(Some(tab_id));
            }
        }
        if current.is_none() && !*ever_opened.peek() {
            return rect().into_element();
        }

        let anchor = *state.translation_anchor.read();
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(360.0), root_size.height.max(300.0));
        let panel_height = card_height.read().unwrap_or(320.0);
        let origin = compute_site_panel_origin(anchor, (PANEL_WIDTH, panel_height), window_size);
        let seq = *open_seq.read();

        let card = current.map(|(tab_id, _)| tab_id).or(*last_tab.read()).map(|tab_id| {
            TranslationPanelCard::new(tab_id, move |_| {
                state.close_translation_panel();
            })
            .pops_in(reduce_motion)
            .on_height(move |h: f32| {
                if *card_height.peek() != Some(h) {
                    card_height.set(Some(h));
                }
            })
        });

        // It morphs out of the address bar's translate button and back (LiquidGlassMotion.md §6.5).
        MorphPopup::new(
            current.is_some(),
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (PANEL_WIDTH, panel_height),
        )
        .radius(14.0)
        .animate_on_mount(true)
        .on_dismiss(move |_| state.close_translation_panel())
        .on_escape(move |_| state.close_translation_panel())
        .maybe_content(card)
        .content_seq(seq)
        .into_element()
    }
}

/// Reusable Liquid Glass full-page translation panel card (used by both [`TranslationPanelOverlay`] and Gallery).
#[derive(Clone, PartialEq)]
pub struct TranslationPanelCard {
    pub tab_id: TabId,
    pub initial_settings_open: bool,
    pub on_close: EventHandler<()>,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pub pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    pub on_height: Option<EventHandler<f32>>,
}

impl TranslationPanelCard {
    pub fn new(tab_id: TabId, on_close: impl Into<EventHandler<()>>) -> Self {
        Self {
            tab_id,
            initial_settings_open: false,
            on_close: on_close.into(),
            pops_in: true,
            on_height: None,
        }
    }

    pub fn pops_in(mut self, pops_in: bool) -> Self {
        self.pops_in = pops_in;
        self
    }

    pub fn on_height(mut self, handler: impl Into<EventHandler<f32>>) -> Self {
        self.on_height = Some(handler.into());
        self
    }

    pub fn with_settings_open(mut self, open: bool) -> Self {
        self.initial_settings_open = open;
        self
    }
}

impl Component for TranslationPanelCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let dark = theme.scheme == ResolvedScheme::Dark;

        // Unconditional hooks at the top of render.
        let mut source_lang = use_state(String::new);
        let mut target_lang = use_state(String::new);
        let mut open_dropdown = use_state(|| None::<LangDropdown>);
        let mut settings_open = use_state(|| self.initial_settings_open);
        let mut change_source_expanded = use_state(|| false);
        let mut synced_key = use_state(|| (TabId(0), None::<String>, None::<String>));

        let (tr_state, tab_tr) = {
            let model = core.model().read();
            let tab_tr = model.tab_translations.get(&self.tab_id).cloned().unwrap_or_default();
            (model.translation.clone(), tab_tr)
        };

        let model_src = tab_tr
            .source_language
            .clone()
            .or_else(|| tab_tr.detected_language.clone())
            .filter(|l| !l.is_empty());
        let model_tgt = tab_tr
            .active_target_language
            .clone()
            .or_else(|| tab_tr.target_language.clone())
            .or_else(|| {
                let exclude: Vec<&str> = model_src.iter().map(String::as_str).collect();
                tr_state.top_preferred_target_language(&exclude)
            })
            .filter(|l| !l.is_empty());

        let next_key = (self.tab_id, model_src.clone(), model_tgt.clone());
        if *synced_key.peek() != next_key {
            synced_key.set(next_key);
            if let Some(src) = &model_src {
                source_lang.set(src.clone());
            } else if source_lang.peek().is_empty() {
                source_lang.set("fr".to_string());
            }
            if let Some(tgt) = &model_tgt {
                target_lang.set(tgt.clone());
            } else if target_lang.peek().is_empty() {
                target_lang.set("en".to_string());
            }
            open_dropdown.set(None);
            change_source_expanded.set(false);
        }

        let current_src = {
            let s = source_lang.read().clone();
            if s.is_empty() { "fr".to_string() } else { s }
        };
        let current_tgt = {
            let t = target_lang.read().clone();
            if t.is_empty() { "en".to_string() } else { t }
        };

        let is_translated = tab_tr.is_translated();
        let is_busy = tab_tr.is_busy();
        let is_unsupported = !is_translated
            && tab_tr.detected_language.is_some()
            && !tab_tr.is_detected_supported
            && !*change_source_expanded.read();
        let is_first_run = !tr_state.has_ever_translated && !is_translated && !is_unsupported;
        let show_settings = *settings_open.read();
        let active_dropdown = *open_dropdown.read();

        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let warning = theme.color(ThemeRole::Warning);

        let (field_bg, btn_bg, border, divider, list_bg, row_hover) = if dark {
            (
                Rgba::from_rgb_alpha(0, 0, 0, 0.24).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.13).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.30).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color(),
            )
        } else {
            (
                Rgba::from_rgb_alpha(255, 255, 255, 0.72).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.07).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.12).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.09).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.85).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.06).to_color(),
            )
        };

        let active_from_name = language_display_name(tab_tr.active_source_language.as_deref().unwrap_or(&current_src));
        let active_to_name = language_display_name(tab_tr.active_target_language.as_deref().unwrap_or(&current_tgt));

        let header_title = if show_settings {
            "Translation settings".to_string()
        } else if is_translated {
            format!("This page is translated from {active_from_name} to {active_to_name}")
        } else if is_unsupported {
            "Translation isn't available for this page".to_string()
        } else {
            "Translate this page?".to_string()
        };

        let header_subtitle = if show_settings {
            None
        } else if is_unsupported {
            let det = tab_tr
                .detected_language
                .as_deref()
                .map(language_display_name)
                .unwrap_or_else(|| "this language".to_string());
            Some(format!(
                "Automatic translation from {det} isn't supported yet. You can still choose a source language manually."
            ))
        } else if is_first_run {
            Some("Pages are translated locally on your device, keeping your browsing private.".to_string())
        } else {
            None
        };

        // Header row
        let on_close_hdr = self.on_close.clone();
        let header = rect()
            .width(Size::fill())
            .spacing(6.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .content(Content::Flex)
                    .spacing(8.0)
                    .child(
                        Icon::new(if show_settings { "settings" } else { "translate" })
                            .size(IconSize::Regular)
                            .role(if is_translated && !show_settings {
                                ThemeRole::Accent
                            } else {
                                ThemeRole::Text
                            }),
                    )
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            label()
                                .text(header_title)
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text),
                        ),
                    )
                    .child(PanelIconBtn {
                        icon: if show_settings { "arrow-left" } else { "settings" },
                        tooltip: if show_settings {
                            "Back to translation"
                        } else {
                            "Translation settings"
                        },
                        active: show_settings,
                        on_press: EventHandler::new(move |_| {
                            let next = !*settings_open.peek();
                            settings_open.set(next);
                            open_dropdown.set(None);
                        }),
                    })
                    .child(PanelIconBtn {
                        icon: "close",
                        tooltip: "Close",
                        active: false,
                        on_press: EventHandler::new(move |_| on_close_hdr.call(())),
                    }),
            )
            .maybe_child(header_subtitle.map(|sub| label().text(sub).font_size(12.0).color(muted)));

        // Optional status/error banner
        let status_banner: Option<Element> = match &tab_tr.status {
            PageTranslationStatus::Error(err_msg) => {
                let retry_core = core.clone();
                let retry_tab = self.tab_id;
                let retry_src = current_src.clone();
                let retry_tgt = current_tgt.clone();
                let err_bg = if dark {
                    Rgba::from_rgb_alpha(239, 68, 68, 0.16).to_color()
                } else {
                    Rgba::from_rgb_alpha(220, 38, 38, 0.10).to_color()
                };
                Some(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(9.0, 11.0, 9.0, 11.0))
                        .corner_radius(CornerRadius::new_all(9.0))
                        .background(err_bg)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(warning.with_a(110)),
                        )
                        .spacing(6.0)
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::start())
                                .spacing(8.0)
                                .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Warning))
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(2.0)
                                        .child(
                                            label()
                                                .text("There was a problem translating. Please try again.")
                                                .font_size(12.5)
                                                .font_weight(FontWeight::MEDIUM)
                                                .color(text),
                                        )
                                        .maybe_child((!err_msg.is_empty()).then(|| {
                                            label()
                                                .text(err_msg.clone())
                                                .font_size(11.5)
                                                .color(muted)
                                                .max_lines(2)
                                                .text_overflow(TextOverflow::Ellipsis)
                                        })),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .main_align(Alignment::end())
                                .child(PanelPillButton {
                                    label: "Try again".to_string(),
                                    primary: false,
                                    disabled: false,
                                    bg: btn_bg,
                                    fg: text,
                                    border,
                                    on_press: EventHandler::new(move |_| {
                                        retry_core.invoke_or_log(Command::Translation(TranslationAction::Translate {
                                            tab_id: Some(retry_tab),
                                            source_language: retry_src.clone(),
                                            target_language: retry_tgt.clone(),
                                        }));
                                    }),
                                }),
                        )
                        .into_element(),
                )
            }
            PageTranslationStatus::DownloadingModel { language } => {
                let lang_name = language_display_name(language);
                Some(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                        .corner_radius(CornerRadius::new_all(9.0))
                        .background(field_bg)
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(Spinner::new(14.0, accent))
                        .child(
                            label()
                                .text(format!("Downloading {lang_name} language pack…"))
                                .font_size(12.5)
                                .color(text),
                        )
                        .into_element(),
                )
            }
            PageTranslationStatus::Translating => Some(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .corner_radius(CornerRadius::new_all(9.0))
                    .background(field_bg)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(Spinner::new(14.0, accent))
                    .child(label().text("Translating page…").font_size(12.5).color(text))
                    .into_element(),
            ),
            _ => None,
        };

        // Main body: Settings menu | Unsupported | Revisit | Default offer
        let body: Element = if show_settings {
            let page_lang = tab_tr
                .active_source_language
                .clone()
                .or_else(|| tab_tr.source_language.clone())
                .or_else(|| tab_tr.detected_language.clone())
                .unwrap_or_else(|| current_src.clone());
            let page_lang_name = language_display_name(&page_lang);
            let always_checked = tr_state.should_always_translate(&page_lang);
            let never_lang_checked = tr_state.should_never_translate_language(&page_lang);
            let site_origin = tab_tr.site_origin.clone();
            let never_site_checked = site_origin
                .as_deref()
                .is_some_and(|orig| tr_state.should_never_translate_site(orig));

            let always_core = core.clone();
            let always_lang = page_lang.clone();
            let always_tab = self.tab_id;

            let never_l_core = core.clone();
            let never_l_lang = page_lang.clone();
            let never_l_tab = self.tab_id;

            let never_s_core = core.clone();
            let never_s_orig = site_origin.clone().unwrap_or_default();
            let never_s_enabled = site_origin.is_some();
            let never_s_tab = self.tab_id;

            let popup_core = core.clone();
            let popup_val = tr_state.automatically_popup;

            let hq_core = core.clone();
            let hq_val = tr_state.prefer_higher_quality;
            let hq_tab = self.tab_id;
            let show_hq = tab_tr.higher_quality_available || tr_state.prefer_higher_quality;

            let manage_core = core.clone();
            let manage_close = self.on_close.clone();

            rect()
                .width(Size::fill())
                .spacing(4.0)
                .child(SettingsMenuCheckRow {
                    label: format!("Always translate {page_lang_name}"),
                    checked: always_checked,
                    disabled: false,
                    hover_bg: row_hover,
                    on_toggle: EventHandler::new(move |_| {
                        always_core.invoke_or_log(Command::Translation(TranslationAction::ToggleAlwaysLanguage {
                            language: always_lang.clone(),
                            tab_id: Some(always_tab),
                            from_settings: false,
                        }));
                    }),
                })
                .child(SettingsMenuCheckRow {
                    label: format!("Never translate {page_lang_name}"),
                    checked: never_lang_checked,
                    disabled: false,
                    hover_bg: row_hover,
                    on_toggle: EventHandler::new(move |_| {
                        never_l_core.invoke_or_log(Command::Translation(TranslationAction::ToggleNeverLanguage {
                            language: never_l_lang.clone(),
                            tab_id: Some(never_l_tab),
                            from_settings: false,
                        }));
                    }),
                })
                .child(SettingsMenuCheckRow {
                    label: "Never translate this site".to_string(),
                    checked: never_site_checked,
                    disabled: !never_s_enabled,
                    hover_bg: row_hover,
                    on_toggle: EventHandler::new(move |_| {
                        if !never_s_orig.is_empty() {
                            never_s_core.invoke_or_log(Command::Translation(TranslationAction::ToggleNeverSite {
                                origin: never_s_orig.clone(),
                                tab_id: Some(never_s_tab),
                                from_settings: false,
                            }));
                        }
                    }),
                })
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(1.0))
                        .margin(Gaps::new(4.0, 0.0, 4.0, 0.0))
                        .background(divider),
                )
                .child(SettingsMenuCheckRow {
                    label: "Always offer to translate".to_string(),
                    checked: popup_val,
                    disabled: false,
                    hover_bg: row_hover,
                    on_toggle: EventHandler::new(move |_| {
                        popup_core.invoke_or_log(Command::Translation(TranslationAction::SetAutomaticallyPopup {
                            enabled: !popup_val,
                        }));
                    }),
                })
                .maybe_child(show_hq.then(|| SettingsMenuCheckRow {
                    label: "Use higher-quality models".to_string(),
                    checked: hq_val,
                    disabled: false,
                    hover_bg: row_hover,
                    on_toggle: EventHandler::new(move |_| {
                        hq_core.invoke_or_log(Command::Translation(TranslationAction::SetPreferHigherQuality {
                            prefer: !hq_val,
                            tab_id: Some(hq_tab),
                        }));
                    }),
                }))
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(1.0))
                        .margin(Gaps::new(4.0, 0.0, 4.0, 0.0))
                        .background(divider),
                )
                .child(SettingsMenuActionRow {
                    label: "Manage languages".to_string(),
                    icon: "languages",
                    hover_bg: row_hover,
                    on_press: EventHandler::new(move |_| {
                        manage_core.invoke_or_log(Command::Translation(TranslationAction::OpenSettings));
                        manage_close.call(());
                    }),
                })
                .into_element()
        } else if is_unsupported {
            let on_close_unsup = self.on_close.clone();
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::end())
                .spacing(8.0)
                .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                .child(PanelPillButton {
                    label: "Change source language".to_string(),
                    primary: false,
                    disabled: false,
                    bg: btn_bg,
                    fg: text,
                    border,
                    on_press: EventHandler::new(move |_| {
                        change_source_expanded.set(true);
                    }),
                })
                .child(PanelPillButton {
                    label: "Got it".to_string(),
                    primary: true,
                    disabled: false,
                    bg: accent,
                    fg: on_accent,
                    border: accent,
                    on_press: EventHandler::new(move |_| on_close_unsup.call(())),
                })
                .into_element()
        } else {
            let src_label = language_display_name(&current_src);
            let tgt_label = language_display_name(&current_tgt);
            let same_lang = is_same_language(&current_src, &current_tgt);

            let active_tgt_same = is_translated
                && tab_tr
                    .active_target_language
                    .as_deref()
                    .is_some_and(|at| is_same_language(at, &current_tgt));
            let translate_disabled = is_busy || same_lang || active_tgt_same;
            let translate_btn_label = if is_busy {
                "Please wait…".to_string()
            } else {
                "Translate".to_string()
            };

            let translate_core = core.clone();
            let translate_tab = self.tab_id;
            let translate_src = current_src.clone();
            let translate_tgt = current_tgt.clone();
            let close_after_translate = self.on_close.clone();

            let orig_core = core.clone();
            let orig_tab = self.tab_id;
            let close_after_orig = self.on_close.clone();
            let cancel_close = self.on_close.clone();

            let dropdown_list: Option<Element> = active_dropdown.map(|which| {
                let selected_tag = match which {
                    LangDropdown::Source => current_src.clone(),
                    LangDropdown::Target => current_tgt.clone(),
                };
                rect()
                    .width(Size::fill())
                    .max_height(Size::px(184.0))
                    .corner_radius(CornerRadius::new_all(9.0))
                    .background(list_bg)
                    .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                    .padding(Gaps::new_all(4.0))
                    .child(ScrollView::new().children(SUPPORTED_LANGUAGES.iter().map(|entry| {
                        let is_sel = is_same_language(entry.tag, &selected_tag);
                        let tag = entry.tag.to_string();
                        let name = entry.display_name.to_string();
                        LangOptionRow {
                            label: name,
                            selected: is_sel,
                            hover_bg: row_hover,
                            on_press: EventHandler::new(move |_| {
                                match which {
                                    LangDropdown::Source => {
                                        source_lang.set(canonical_translation_tag(&tag));
                                    }
                                    LangDropdown::Target => {
                                        target_lang.set(canonical_translation_tag(&tag));
                                    }
                                }
                                open_dropdown.set(None);
                            }),
                            key: DiffKey::from(&format!("tr-opt-{}", entry.tag)),
                        }
                        .into_element()
                    })))
                    .into_element()
            });

            rect()
                .width(Size::fill())
                .spacing(10.0)
                .maybe_child((!is_translated).then(|| LangSelectorField {
                    caption: "Translate from".to_string(),
                    selected_label: src_label,
                    is_open: active_dropdown == Some(LangDropdown::Source),
                    field_bg,
                    border,
                    on_toggle: EventHandler::new(move |_| {
                        let next = if *open_dropdown.peek() == Some(LangDropdown::Source) {
                            None
                        } else {
                            Some(LangDropdown::Source)
                        };
                        open_dropdown.set(next);
                    }),
                }))
                .child(LangSelectorField {
                    caption: "Translate to".to_string(),
                    selected_label: tgt_label,
                    is_open: active_dropdown == Some(LangDropdown::Target),
                    field_bg,
                    border,
                    on_toggle: EventHandler::new(move |_| {
                        let next = if *open_dropdown.peek() == Some(LangDropdown::Target) {
                            None
                        } else {
                            Some(LangDropdown::Target)
                        };
                        open_dropdown.set(next);
                    }),
                })
                .maybe_child(dropdown_list)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::end())
                        .spacing(8.0)
                        .margin(Gaps::new(2.0, 0.0, 0.0, 0.0))
                        .child(if is_translated {
                            PanelPillButton {
                                label: "Show original".to_string(),
                                primary: false,
                                disabled: false,
                                bg: btn_bg,
                                fg: text,
                                border,
                                on_press: EventHandler::new(move |_| {
                                    orig_core.invoke_or_log(Command::Translation(TranslationAction::ShowOriginal {
                                        tab_id: Some(orig_tab),
                                    }));
                                    close_after_orig.call(());
                                }),
                            }
                        } else {
                            PanelPillButton {
                                label: "Cancel".to_string(),
                                primary: false,
                                disabled: false,
                                bg: btn_bg,
                                fg: text,
                                border,
                                on_press: EventHandler::new(move |_| cancel_close.call(())),
                            }
                        })
                        .child(PanelPillButton {
                            label: translate_btn_label,
                            primary: true,
                            disabled: translate_disabled,
                            bg: accent,
                            fg: on_accent,
                            border: accent,
                            on_press: EventHandler::new(move |_| {
                                if !translate_disabled {
                                    translate_core.invoke_or_log(Command::Translation(TranslationAction::Translate {
                                        tab_id: Some(translate_tab),
                                        source_language: translate_src.clone(),
                                        target_language: translate_tgt.clone(),
                                    }));
                                    close_after_translate.call(());
                                }
                            }),
                        }),
                )
                .into_element()
        };

        let on_height = self.on_height.clone();
        surface_glass(14.0).elevated(true).pops_in(self.pops_in).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| {
                    if let Some(cb) = &on_height {
                        cb.call(e.area.height());
                    }
                })
                .width(Size::px(PANEL_WIDTH))
                .padding(Gaps::new(14.0, 16.0, 14.0, 16.0))
                .spacing(12.0)
                .child(header)
                .maybe_child(status_banner)
                .child(body),
        )
    }
}

#[derive(Clone, PartialEq)]
struct PanelIconBtn {
    icon: &'static str,
    tooltip: &'static str,
    active: bool,
    on_press: EventHandler<()>,
}

impl Component for PanelIconBtn {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let dark = theme.scheme == ResolvedScheme::Dark;
        let bg = if self.active || hovered {
            if dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
            }
        } else {
            Color::TRANSPARENT
        };
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(999.0)))
                .width(Size::px(26.0))
                .height(Size::px(26.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(bg)
                .center()
                .cursor(CursorIcon::Pointer)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.tooltip)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(self.icon).size(IconSize::Regular).role(if self.active {
                    ThemeRole::Accent
                } else {
                    ThemeRole::TextMuted
                })),
            Some(feedback),
        )
    }
}

#[derive(Clone, PartialEq)]
struct LangSelectorField {
    caption: String,
    selected_label: String,
    is_open: bool,
    field_bg: Color,
    border: Color,
    on_toggle: EventHandler<()>,
}

impl Component for LangSelectorField {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let border_col = if self.is_open {
            theme.color(ThemeRole::Accent)
        } else if hovered {
            text.with_a(60)
        } else {
            self.border
        };
        let on_toggle = self.on_toggle.clone();
        let pad = Gaps::new(0.0, 10.0, 0.0, 12.0);
        rect()
            .width(Size::fill())
            .spacing(4.0)
            .child(
                label()
                    .text(self.caption.clone())
                    .font_size(12.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(muted),
            )
            .child(
                liquid.attach(
                    rect()
                        .child(liquid.lift_in(Corners::Fixed(8.0), pad))
                        .width(Size::fill())
                        .height(Size::px(34.0))
                        .padding(pad)
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(self.field_bg)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(border_col),
                        )
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .cursor(CursorIcon::Pointer)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::ComboBox)
                        .a11y_alt(format!("{}: {}", self.caption, self.selected_label))
                        .on_pointer_over(feedback.on_pointer_over())
                        .on_pointer_out(feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            on_toggle.call(());
                        })
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                label()
                                    .text(self.selected_label.clone())
                                    .font_size(13.0)
                                    .color(text)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                        )
                        .child(
                            Icon::new(if self.is_open { "chevron-up" } else { "chevron-down" })
                                .size(IconSize::Small)
                                .role(ThemeRole::TextMuted),
                        ),
                    Some(feedback),
                ),
            )
    }
}

#[derive(Clone, PartialEq)]
struct LangOptionRow {
    label: String,
    selected: bool,
    hover_bg: Color,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for LangOptionRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for LangOptionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let bg = if hovered { self.hover_bg } else { Color::TRANSPARENT };
        let on_press = self.on_press.clone();
        let pad = Gaps::new(0.0, 8.0, 0.0, 8.0);
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(6.0), pad))
                .width(Size::fill())
                .height(Size::px(28.0))
                .padding(pad)
                .corner_radius(CornerRadius::new_all(6.0))
                .background(bg)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .content(Content::Flex)
                .spacing(6.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(
                    rect().width(Size::flex(1.0)).child(
                        label()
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
                            }),
                    ),
                )
                .maybe_child(
                    self.selected
                        .then(|| Icon::new("check").size(IconSize::Small).role(ThemeRole::Accent)),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct PanelPillButton {
    label: String,
    primary: bool,
    disabled: bool,
    bg: Color,
    fg: Color,
    border: Color,
    on_press: EventHandler<()>,
}

impl Component for PanelPillButton {
    fn render(&self) -> impl IntoElement {
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let bg = if self.disabled {
            self.bg.with_a(110)
        } else if hovered {
            if self.primary {
                self.bg.with_a(235)
            } else {
                self.bg.with_a((self.bg.a() as u16 + 24).min(255) as u8)
            }
        } else {
            self.bg
        };
        let fg = if self.disabled { self.fg.with_a(140) } else { self.fg };
        let disabled = self.disabled;
        let on_press = self.on_press.clone();
        let pad = Gaps::new(0.0, 14.0, 0.0, 14.0);
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(8.0), pad))
                .height(Size::px(32.0))
                .padding(pad)
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(if self.primary { Color::TRANSPARENT } else { self.border }),
                )
                .center()
                .cursor(if disabled {
                    CursorIcon::Default
                } else {
                    CursorIcon::Pointer
                })
                .a11y_focusable(!disabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if !disabled {
                        on_press.call(());
                    }
                })
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(fg),
                ),
            Some(feedback),
        )
    }
}

#[derive(Clone, PartialEq)]
struct SettingsMenuCheckRow {
    label: String,
    checked: bool,
    disabled: bool,
    hover_bg: Color,
    on_toggle: EventHandler<()>,
}

impl Component for SettingsMenuCheckRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let disabled = self.disabled;
        let bg = if !disabled && hovered {
            self.hover_bg
        } else {
            Color::TRANSPARENT
        };
        let fg = if disabled {
            theme.color(ThemeRole::TextMuted)
        } else {
            theme.color(ThemeRole::Text)
        };
        let on_toggle = self.on_toggle.clone();
        let pad = Gaps::new(6.0, 8.0, 6.0, 8.0);
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(7.0), pad))
                .width(Size::fill())
                .padding(pad)
                .corner_radius(CornerRadius::new_all(7.0))
                .background(bg)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .content(Content::Flex)
                .spacing(8.0)
                .cursor(if disabled {
                    CursorIcon::Default
                } else {
                    CursorIcon::Pointer
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if !disabled {
                        on_toggle.call(());
                    }
                })
                .child(KitCheckbox::new(self.checked).disabled(disabled))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .child(label().text(self.label.clone()).font_size(12.5).color(fg)),
                ),
            Some(feedback),
        )
    }
}

#[derive(Clone, PartialEq)]
struct SettingsMenuActionRow {
    label: String,
    icon: &'static str,
    hover_bg: Color,
    on_press: EventHandler<()>,
}

impl Component for SettingsMenuActionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let bg = if hovered { self.hover_bg } else { Color::TRANSPARENT };
        let on_press = self.on_press.clone();
        let pad = Gaps::new(7.0, 8.0, 7.0, 8.0);
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(7.0), pad))
                .width(Size::fill())
                .padding(pad)
                .corner_radius(CornerRadius::new_all(7.0))
                .background(bg)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .content(Content::Flex)
                .spacing(8.0)
                .cursor(CursorIcon::Pointer)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(self.icon).size(IconSize::Regular).role(ThemeRole::TextMuted))
                .child(
                    rect().width(Size::flex(1.0)).child(
                        label()
                            .text(self.label.clone())
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Text)),
                    ),
                )
                .child(
                    Icon::new("chevron-right")
                        .size(IconSize::Small)
                        .role(ThemeRole::TextMuted),
                ),
            Some(feedback),
        )
    }
}
