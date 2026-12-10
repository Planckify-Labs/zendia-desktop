/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → General → Languages & Translations card.
//!
//! Matches Firefox 160 / old Zendia (`preferences/translations.js`, `preferences.ftl`):
//! 1. Preferred website languages (reorder up/down, remove, add).
//! 2. Full-page translation switches ("Offer full page translation", "Always offer to translate").
//! 3. Automatic translation lists: Always translate languages, Never translate languages, Never translate sites.
//! 4. Offline language pack downloads (per-language size in MB, Download, Download all, Remove with inline
//!    confirmation `"Delete {language} ({size} MB)?"`, Remove all, error + Try again).

use crate::ui::core_view::use_core;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, Spinner};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, SettingsDropdownRow, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::translation::{
    SUPPORTED_LANGUAGES, TranslationAction, find_supported_language, is_same_language, language_display_name,
};

/// Settings → General card for Preferred Website Languages and Full-Page Translations.
#[derive(Clone, PartialEq)]
pub struct LanguagesTranslationsSection;

impl Component for LanguagesTranslationsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dark = theme.scheme == ResolvedScheme::Dark;

        // Unconditional hooks at top of render.
        let mut add_preferred = use_state(|| "fr".to_string());
        let mut add_always_lang = use_state(|| "fr".to_string());
        let mut add_never_lang = use_state(|| "de".to_string());
        let mut download_pick = use_state(|| "fr".to_string());
        let mut confirm_delete_lang = use_state(|| None::<String>);
        let mut confirm_delete_all = use_state(|| false);

        let tr_state = core.model().read().translation.clone();

        let text_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);
        let accent_fg = theme.color(ThemeRole::Accent);
        let warning_fg = theme.color(ThemeRole::Warning);
        let row_bg = if dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.05).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.04).to_color()
        };
        let divider = if dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color()
        };

        // =============================================================================================================
        // 1. Preferred Website Languages
        // =============================================================================================================
        let pref_langs = tr_state.preferred_languages.clone();
        let mut pref_rows = rect().width(Size::fill()).spacing(6.0);
        for (idx, tag) in pref_langs.iter().enumerate() {
            let name = language_display_name(tag);
            let can_up = idx > 0;
            let can_down = idx + 1 < pref_langs.len();
            let can_remove = pref_langs.len() > 1;

            let up_core = core.clone();
            let up_list = pref_langs.clone();
            let down_core = core.clone();
            let down_list = pref_langs.clone();
            let rem_core = core.clone();
            let rem_list = pref_langs.clone();

            pref_rows = pref_rows.child(
                rect()
                    .key(format!("pref-lang-{tag}-{idx}"))
                    .width(Size::fill())
                    .padding(Gaps::new(7.0, 10.0, 7.0, 12.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(row_bg)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .content(Content::Flex)
                    .spacing(8.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                label()
                                    .text(name)
                                    .font_size(13.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(text_fg),
                            )
                            .child(label().text(tag.clone()).font_size(11.5).color(muted_fg)),
                    )
                    .maybe_child(can_up.then(|| {
                        SettingsButton::new("Up", move |_| {
                            let mut next = up_list.clone();
                            next.swap(idx - 1, idx);
                            up_core.invoke_or_log(Command::Translation(TranslationAction::SetPreferredLanguages {
                                languages: next,
                            }));
                        })
                    }))
                    .maybe_child(can_down.then(|| {
                        SettingsButton::new("Down", move |_| {
                            let mut next = down_list.clone();
                            next.swap(idx, idx + 1);
                            down_core.invoke_or_log(Command::Translation(TranslationAction::SetPreferredLanguages {
                                languages: next,
                            }));
                        })
                    }))
                    .maybe_child(can_remove.then(|| {
                        SettingsButton::new("Remove", move |_| {
                            let mut next = rem_list.clone();
                            next.remove(idx);
                            rem_core.invoke_or_log(Command::Translation(TranslationAction::SetPreferredLanguages {
                                languages: next,
                            }));
                        })
                    })),
            );
        }

        let pref_options: Vec<(String, String)> = SUPPORTED_LANGUAGES
            .iter()
            .filter(|entry| !pref_langs.iter().any(|p| is_same_language(p, entry.tag)))
            .map(|entry| (entry.tag.to_string(), format!("{} [{}]", entry.display_name, entry.tag)))
            .collect();
        let selected_pref_add = {
            let cur = add_preferred.read().clone();
            if pref_options.iter().any(|(v, _)| *v == cur) {
                cur
            } else {
                pref_options.first().map(|(v, _)| v.clone()).unwrap_or_default()
            }
        };
        let add_pref_core = core.clone();
        let add_pref_list = pref_langs.clone();
        let add_pref_val = selected_pref_add.clone();

        // =============================================================================================================
        // 2. Translations toggles & automatic lists
        // =============================================================================================================
        let enabled_core = core.clone();
        let auto_popup_core = core.clone();

        let all_non_en_options: Vec<(String, String)> = SUPPORTED_LANGUAGES
            .iter()
            .map(|e| (e.tag.to_string(), e.display_name.to_string()))
            .collect();

        // Always translate list
        let always_options: Vec<(String, String)> = all_non_en_options
            .iter()
            .filter(|(tag, _)| !tr_state.should_always_translate(tag))
            .cloned()
            .collect();
        let sel_always = {
            let cur = add_always_lang.read().clone();
            if always_options.iter().any(|(v, _)| *v == cur) {
                cur
            } else {
                always_options.first().map(|(v, _)| v.clone()).unwrap_or_default()
            }
        };
        let add_always_core = core.clone();
        let add_always_tag = sel_always.clone();

        let mut always_chips = rect().width(Size::fill()).spacing(6.0);
        for chunk in tr_state.always_translate_languages.chunks(4) {
            let mut row = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(6.0);
            for lang in chunk {
                let tag = lang.clone();
                let rem_core = core.clone();
                row = row.child(ListTagChip {
                    label: language_display_name(&tag),
                    on_remove: EventHandler::new(move |_| {
                        rem_core.invoke_or_log(Command::Translation(TranslationAction::ToggleAlwaysLanguage {
                            language: tag.clone(),
                            tab_id: None,
                            from_settings: true,
                        }));
                    }),
                    key: DiffKey::from(&format!("always-tr-{lang}")),
                });
            }
            always_chips = always_chips.child(row);
        }

        // Never translate languages list
        let never_options: Vec<(String, String)> = all_non_en_options
            .iter()
            .filter(|(tag, _)| !tr_state.should_never_translate_language(tag))
            .cloned()
            .collect();
        let sel_never = {
            let cur = add_never_lang.read().clone();
            if never_options.iter().any(|(v, _)| *v == cur) {
                cur
            } else {
                never_options.first().map(|(v, _)| v.clone()).unwrap_or_default()
            }
        };
        let add_never_core = core.clone();
        let add_never_tag = sel_never.clone();

        let mut never_chips = rect().width(Size::fill()).spacing(6.0);
        for chunk in tr_state.never_translate_languages.chunks(4) {
            let mut row = rect().width(Size::fill()).direction(Direction::Horizontal).spacing(6.0);
            for lang in chunk {
                let tag = lang.clone();
                let rem_core = core.clone();
                row = row.child(ListTagChip {
                    label: language_display_name(&tag),
                    on_remove: EventHandler::new(move |_| {
                        rem_core.invoke_or_log(Command::Translation(TranslationAction::ToggleNeverLanguage {
                            language: tag.clone(),
                            tab_id: None,
                            from_settings: true,
                        }));
                    }),
                    key: DiffKey::from(&format!("never-tr-{lang}")),
                });
            }
            never_chips = never_chips.child(row);
        }

        // Never translate sites list
        let mut never_site_rows = rect().width(Size::fill()).spacing(6.0);
        for site in &tr_state.never_translate_sites {
            let origin = site.clone();
            let rem_core = core.clone();
            never_site_rows = never_site_rows.child(
                rect()
                    .key(format!("never-site-{site}"))
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 10.0, 6.0, 12.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(row_bg)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .content(Content::Flex)
                    .spacing(8.0)
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            label()
                                .text(site.clone())
                                .font_size(12.5)
                                .color(text_fg)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                    )
                    .child(SettingsButton::new("Remove", move |_| {
                        rem_core.invoke_or_log(Command::Translation(TranslationAction::ToggleNeverSite {
                            origin: origin.clone(),
                            tab_id: None,
                            from_settings: true,
                        }));
                    })),
            );
        }

        // =============================================================================================================
        // 3. Offline Language Downloads (matching Firefox 160 `translations-settings-download-languages`)
        // =============================================================================================================
        let downloadable_options: Vec<(String, String)> = SUPPORTED_LANGUAGES
            .iter()
            .filter(|e| e.tag != "en")
            .map(|e| {
                let installed_suffix = if tr_state.is_language_installed(e.tag) {
                    " — Installed"
                } else {
                    ""
                };
                (
                    e.tag.to_string(),
                    format!("{} ({} MB){installed_suffix}", e.display_name, e.format_size_mb()),
                )
            })
            .collect();
        let sel_dl = {
            let cur = download_pick.read().clone();
            if downloadable_options.iter().any(|(v, _)| *v == cur) {
                cur
            } else {
                downloadable_options.first().map(|(v, _)| v.clone()).unwrap_or_default()
            }
        };
        let sel_dl_installed = tr_state.is_language_installed(&sel_dl);
        let sel_dl_downloading = tr_state.is_language_downloading(&sel_dl);
        let dl_one_core = core.clone();
        let dl_one_tag = sel_dl.clone();
        let dl_all_core = core.clone();
        let rem_all_core = core.clone();

        // Build rows for all installed, downloading, or failed languages so progress/errors/deletes stay visible.
        let mut tracked_langs: Vec<String> = Vec::new();
        for lang in &tr_state.downloading_languages {
            if !tracked_langs.iter().any(|t| is_same_language(t, lang)) {
                tracked_langs.push(lang.clone());
            }
        }
        for lang in tr_state.failed_downloads.keys() {
            if !tracked_langs.iter().any(|t| is_same_language(t, lang)) {
                tracked_langs.push(lang.clone());
            }
        }
        for lang in &tr_state.installed_languages {
            if lang != "en" && !tracked_langs.iter().any(|t| is_same_language(t, lang)) {
                tracked_langs.push(lang.clone());
            }
        }

        let pending_del = confirm_delete_lang.read().clone();
        let mut pack_rows = rect().width(Size::fill()).spacing(6.0);
        for lang in &tracked_langs {
            let tag = lang.clone();
            let name = language_display_name(&tag);
            let size_mb = find_supported_language(&tag)
                .map(|s| s.format_size_mb())
                .unwrap_or_else(|| "18".to_string());
            let is_downloading = tr_state.is_language_downloading(&tag);
            let failed_err = tr_state.failed_downloads.get(&tag).cloned();
            let is_installed = tr_state.is_language_installed(&tag);
            let is_confirming = pending_del.as_deref().is_some_and(|p| is_same_language(p, &tag));

            let retry_core = core.clone();
            let retry_tag = tag.clone();
            let confirm_tag = tag.clone();
            let del_core = core.clone();
            let del_tag = tag.clone();

            let row_body: Element = if is_confirming {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .content(Content::Flex)
                    .spacing(8.0)
                    .child(
                        rect().width(Size::flex(1.0)).child(
                            label()
                                .text(format!("Delete {name} ({size_mb} MB)?"))
                                .font_size(12.5)
                                .font_weight(FontWeight::MEDIUM)
                                .color(text_fg),
                        ),
                    )
                    .child(SettingsButton::new("Cancel", move |_| {
                        confirm_delete_lang.set(None);
                    }))
                    .child(
                        SettingsButton::new("Delete", move |_| {
                            del_core.invoke_or_log(Command::Translation(TranslationAction::RemoveLanguage {
                                language: del_tag.clone(),
                            }));
                            confirm_delete_lang.set(None);
                        })
                        .primary(true),
                    )
                    .into_element()
            } else {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .content(Content::Flex)
                    .spacing(8.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(
                                        label()
                                            .text(name.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(text_fg),
                                    )
                                    .child(label().text(format!("{size_mb} MB")).font_size(11.5).color(muted_fg))
                                    .maybe_child((is_installed && !is_downloading).then(|| {
                                        label()
                                            .text("Installed")
                                            .font_size(11.5)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(accent_fg)
                                    })),
                            )
                            .maybe_child(failed_err.as_ref().map(|err| {
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(5.0)
                                    .child(Icon::new("warning").size(IconSize::Small).role(ThemeRole::Warning))
                                    .child(
                                        label()
                                            .text(format!("Download failed: {err}"))
                                            .font_size(11.5)
                                            .color(warning_fg)
                                            .max_lines(2)
                                            .text_overflow(TextOverflow::Ellipsis),
                                    )
                            })),
                    )
                    .maybe_child(is_downloading.then(|| {
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(Spinner::new(13.0, accent_fg))
                            .child(label().text("Downloading…").font_size(12.0).color(muted_fg))
                    }))
                    .maybe_child((!is_downloading && failed_err.is_some()).then(|| {
                        SettingsButton::new("Try again", move |_| {
                            retry_core.invoke_or_log(Command::Translation(TranslationAction::DownloadLanguage {
                                language: retry_tag.clone(),
                            }));
                        })
                    }))
                    .maybe_child((!is_downloading && is_installed).then(|| {
                        SettingsButton::new("Remove", move |_| {
                            confirm_delete_lang.set(Some(confirm_tag.clone()));
                        })
                    }))
                    .into_element()
            };

            pack_rows = pack_rows.child(
                rect()
                    .key(format!("dl-pack-{tag}"))
                    .width(Size::fill())
                    .padding(Gaps::new(7.0, 10.0, 7.0, 12.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(row_bg)
                    .child(row_body),
            );
        }

        let has_installed_packs = tr_state.installed_languages.iter().any(|l| l != "en");
        let show_confirm_all = *confirm_delete_all.read();

        let card_children: Vec<Element> = vec![
            // Subsection A: Website languages
            rect()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(Icon::new("languages").size(IconSize::Regular).role(ThemeRole::Accent))
                        .child(
                            label()
                                .text("Preferred website languages")
                                .font_size(13.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text_fg),
                        ),
                )
                .child(
                    label()
                        .text("Choose your preferred languages for displaying web pages and selecting translation targets.")
                        .font_size(12.0)
                        .color(muted_fg),
                )
                .child(pref_rows)
                .maybe_child((!pref_options.is_empty()).then(|| {
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                SettingsDropdownRow::new(
                                    "Add a language",
                                    selected_pref_add.clone(),
                                    pref_options.clone(),
                                    move |val: String| add_preferred.set(val),
                                )
                                .key("pref-lang-add-dd"),
                            ),
                        )
                        .child(SettingsButton::new("Add", move |_| {
                            if !add_pref_val.is_empty() {
                                let mut next = add_pref_list.clone();
                                next.push(add_pref_val.clone());
                                add_pref_core.invoke_or_log(Command::Translation(
                                    TranslationAction::SetPreferredLanguages { languages: next },
                                ));
                            }
                        }))
                }))
                .into_element(),
            rect().width(Size::fill()).height(Size::px(1.0)).background(divider).into_element(),
            // Subsection B: Translations master controls
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(Icon::new("translate").size(IconSize::Regular).role(ThemeRole::Accent))
                        .child(
                            label()
                                .text("Translations")
                                .font_size(13.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(text_fg),
                        ),
                )
                .child(
                    label()
                        .text(format!(
                            "Translate pages locally on your device with {}.",
                            tr_state.engine_name
                        ))
                        .font_size(12.0)
                        .color(muted_fg),
                )
                .into_element(),
            SettingsCheckboxRow::new("Offer full page translation", tr_state.enabled, move |next| {
                enabled_core.invoke_or_log(Command::Translation(TranslationAction::SetEnabled { enabled: next }));
            })
            .description("Detect pages in other languages and show the translate button in the address bar.")
            .into_element(),
            SettingsCheckboxRow::new(
                "Always offer to translate",
                tr_state.automatically_popup,
                move |next| {
                    auto_popup_core.invoke_or_log(Command::Translation(
                        TranslationAction::SetAutomaticallyPopup { enabled: next },
                    ));
                },
            )
            .description("Automatically open the translation panel once per site when visiting a foreign-language page.")
            .disabled(!tr_state.enabled)
            .into_element(),
            rect().width(Size::fill()).height(Size::px(1.0)).background(divider).into_element(),
            // Subsection C: Automatic translation lists
            rect()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    label()
                        .text("Always translate these languages")
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(text_fg),
                )
                .maybe_child((!tr_state.always_translate_languages.is_empty()).then_some(always_chips))
                .maybe_child(tr_state.always_translate_languages.is_empty().then(|| {
                    label()
                        .text("No languages set to translate automatically.")
                        .font_size(12.0)
                        .color(muted_fg)
                }))
                .maybe_child((!always_options.is_empty()).then(|| {
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                SettingsDropdownRow::new(
                                    "Language",
                                    sel_always.clone(),
                                    always_options.clone(),
                                    move |v: String| add_always_lang.set(v),
                                )
                                .key("always-tr-dd"),
                            ),
                        )
                        .child(SettingsButton::new("Add", move |_| {
                            if !add_always_tag.is_empty() {
                                add_always_core.invoke_or_log(Command::Translation(
                                    TranslationAction::ToggleAlwaysLanguage {
                                        language: add_always_tag.clone(),
                                        tab_id: None,
                                        from_settings: true,
                                    },
                                ));
                            }
                        }))
                }))
                .into_element(),
            rect()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    label()
                        .text("Never translate these languages")
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(text_fg),
                )
                .maybe_child((!tr_state.never_translate_languages.is_empty()).then_some(never_chips))
                .maybe_child(tr_state.never_translate_languages.is_empty().then(|| {
                    label()
                        .text("No excluded languages.")
                        .font_size(12.0)
                        .color(muted_fg)
                }))
                .maybe_child((!never_options.is_empty()).then(|| {
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                SettingsDropdownRow::new(
                                    "Language",
                                    sel_never.clone(),
                                    never_options.clone(),
                                    move |v: String| add_never_lang.set(v),
                                )
                                .key("never-tr-dd"),
                            ),
                        )
                        .child(SettingsButton::new("Add", move |_| {
                            if !add_never_tag.is_empty() {
                                add_never_core.invoke_or_log(Command::Translation(
                                    TranslationAction::ToggleNeverLanguage {
                                        language: add_never_tag.clone(),
                                        tab_id: None,
                                        from_settings: true,
                                    },
                                ));
                            }
                        }))
                }))
                .into_element(),
            rect()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    label()
                        .text("Never translate these sites")
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(text_fg),
                )
                .maybe_child((!tr_state.never_translate_sites.is_empty()).then_some(never_site_rows))
                .maybe_child(tr_state.never_translate_sites.is_empty().then(|| {
                    label()
                        .text("No sites excluded. Choose \"Never translate this site\" from the translation panel.")
                        .font_size(12.0)
                        .color(muted_fg)
                }))
                .into_element(),
            rect().width(Size::fill()).height(Size::px(1.0)).background(divider).into_element(),
            // Subsection D: Download languages for offline translation
            rect()
                .width(Size::fill())
                .spacing(8.0)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(2.0)
                                .child(
                                    label()
                                        .text("Download languages for offline translation")
                                        .font_size(13.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(text_fg),
                                )
                                .child(
                                    label()
                                        .text("Language packs are stored locally in your profile so translations stay private.")
                                        .font_size(12.0)
                                        .color(muted_fg),
                                ),
                        )
                        .child(SettingsButton::new("Download all", move |_| {
                            dl_all_core.invoke_or_log(Command::Translation(
                                TranslationAction::DownloadAllLanguages,
                            ));
                        }))
                        .maybe_child((has_installed_packs && !show_confirm_all).then(|| {
                            SettingsButton::new("Remove all", move |_| {
                                confirm_delete_all.set(true);
                            })
                        })),
                )
                .maybe_child(show_confirm_all.then(|| {
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 10.0, 8.0, 12.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(row_bg)
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                label()
                                    .text("Delete all downloaded language packs?")
                                    .font_size(12.5)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(text_fg),
                            ),
                        )
                        .child(SettingsButton::new("Cancel", move |_| {
                            confirm_delete_all.set(false);
                        }))
                        .child(
                            SettingsButton::new("Delete all", move |_| {
                                rem_all_core.invoke_or_log(Command::Translation(
                                    TranslationAction::RemoveAllLanguages,
                                ));
                                confirm_delete_all.set(false);
                            })
                            .primary(true),
                        )
                }))
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                SettingsDropdownRow::new(
                                    "Language pack",
                                    sel_dl.clone(),
                                    downloadable_options,
                                    move |v: String| download_pick.set(v),
                                )
                                .key("dl-pack-dd"),
                            ),
                        )
                        .child(
                            SettingsButton::new(
                                if sel_dl_downloading {
                                    "Downloading…"
                                } else if sel_dl_installed {
                                    "Installed"
                                } else {
                                    "Download"
                                },
                                move |_| {
                                    if !sel_dl_installed && !sel_dl_downloading && !dl_one_tag.is_empty() {
                                        dl_one_core.invoke_or_log(Command::Translation(
                                            TranslationAction::DownloadLanguage {
                                                language: dl_one_tag.clone(),
                                            },
                                        ));
                                    }
                                },
                            )
                            .primary(!sel_dl_installed && !sel_dl_downloading),
                        ),
                )
                .maybe_child((!tracked_langs.is_empty()).then_some(pack_rows))
                .maybe_child(tracked_langs.is_empty().then(|| {
                    label()
                        .text("No offline language packs installed yet. Packs download automatically when translating a page, or download any language above.")
                        .font_size(12.0)
                        .color(muted_fg)
                }))
                .into_element(),
        ];

        settings_group_section(vec![
            subsection_heading(
                "Languages and Translations",
                Some("Preferred website languages, automatic translation rules, and offline language packs."),
            ),
            settings_card(card_children),
        ])
    }
}

#[derive(Clone, PartialEq)]
struct ListTagChip {
    label: String,
    on_remove: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for ListTagChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ListTagChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let hovered = feedback.is_hovered();
        let dark = theme.scheme == ResolvedScheme::Dark;
        let bg = if hovered {
            if dark {
                Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color()
            } else {
                Rgba::from_rgb_alpha(0, 0, 0, 0.09).to_color()
            }
        } else if dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.05).to_color()
        };
        let on_remove = self.on_remove.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(999.0)))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(5.0)
                .padding(Gaps::new(4.0, 8.0, 4.0, 10.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(bg)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_remove.call(()))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(Icon::new("close").size(IconSize::Small).role(ThemeRole::TextMuted)),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
