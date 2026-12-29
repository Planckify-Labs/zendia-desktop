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
use crate::ui::kit::tile::{Plate, detail_color, plate_color};
use crate::ui::kit::{ControlTile, Icon, IconSize, Spinner, use_interactive_feedback, use_liquid_press};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsDropdownRow, action_row, field_line, quiet_note, settings_card, settings_group_section,
    site_line, subsection_heading,
};
use crate::ui::settings::tiles::{state_tag, tile_grid, use_page_width};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::translation::{
    SUPPORTED_LANGUAGES, TranslationAction, find_supported_language, is_same_language, language_display_name,
};
use zendia_module_api::ui::UiTone;

/// Settings → General card for Preferred Website Languages and Full-Page Translations.
#[derive(Clone, PartialEq)]
pub struct LanguagesTranslationsSection;

impl Component for LanguagesTranslationsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let width = use_page_width();
        let state = core.model().read().translation.clone();

        let mut add_preferred = use_state(|| "fr".to_string());
        let add_always = use_state(|| "fr".to_string());
        let add_never = use_state(|| "de".to_string());
        let mut download_pick = use_state(|| "fr".to_string());
        let mut confirm_delete = use_state(|| None::<String>);
        let mut confirm_delete_all = use_state(|| false);

        let act = |action: TranslationAction| {
            let core = core.clone();
            move |_: ()| {
                core.invoke_or_log(Command::Translation(action.clone()));
            }
        };

        // --- The languages websites are asked for, best first ---
        let preferred = state.preferred_languages.clone();
        let mut preferred_rows: Vec<Element> = Vec::new();
        for (index, tag) in preferred.iter().enumerate() {
            let changed = |change: &dyn Fn(&mut Vec<String>)| {
                let mut languages = preferred.clone();
                change(&mut languages);
                act(TranslationAction::SetPreferredLanguages { languages })
            };
            let mut trailing = Vec::new();
            if index > 0 {
                trailing.push(SettingsButton::new("Up", changed(&|list| list.swap(index - 1, index))).into_element());
            }
            if index + 1 < preferred.len() {
                trailing.push(SettingsButton::new("Down", changed(&|list| list.swap(index, index + 1))).into_element());
            }
            if preferred.len() > 1 {
                trailing.push(
                    SettingsButton::new(
                        "Remove",
                        changed(&|list| {
                            list.remove(index);
                        }),
                    )
                    .into_element(),
                );
            }
            preferred_rows.push(site_line(
                &theme,
                format!("pref-lang-{tag}-{index}"),
                format!("{} ({tag})", language_display_name(tag)),
                trailing,
            ));
        }
        let all_languages = || {
            SUPPORTED_LANGUAGES
                .iter()
                .map(|language| (language.tag.to_string(), language.display_name.to_string()))
        };
        let preferred_options: Vec<(String, String)> = all_languages()
            .filter(|(tag, _)| !preferred.iter().any(|have| is_same_language(have, tag)))
            .collect();
        if !preferred_options.is_empty() {
            let pick = picked(&add_preferred.read(), &preferred_options);
            let mut languages = preferred.clone();
            languages.push(pick.clone());
            preferred_rows.push(add_line(
                "Add a language",
                "pref-lang-add-dd",
                pick,
                preferred_options,
                move |tag: String| add_preferred.set(tag),
                act(TranslationAction::SetPreferredLanguages { languages }),
            ));
        }

        // --- What happens with a page in another language ---
        let list_card = |title: &str,
                         empty: &str,
                         list: &[String],
                         toggle: fn(String) -> TranslationAction,
                         options: Vec<(String, String)>,
                         mut pick: State<String>,
                         key: &'static str| {
            let mut rows = vec![subsection_heading(title, list.is_empty().then_some(empty))];
            if !list.is_empty() {
                rows.push(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(2.0, 8.0, 0.0, 8.0))
                        .direction(Direction::Horizontal)
                        .content(Content::wrap())
                        .spacing(6.0)
                        .children(list.iter().map(|tag| {
                            ListTagChip {
                                label: language_display_name(tag),
                                on_remove: act(toggle(tag.clone())).into(),
                                key: DiffKey::from(&format!("{key}-{tag}")),
                            }
                            .into_element()
                        }))
                        .into_element(),
                );
            }
            if !options.is_empty() {
                let chosen = picked(&pick.read(), &options);
                rows.push(add_line(
                    "Add a language",
                    key,
                    chosen.clone(),
                    options,
                    move |tag: String| pick.set(tag),
                    act(toggle(chosen)),
                ));
            }
            settings_card(rows)
        };
        let always_card = list_card(
            "Always translate",
            "Pages in these languages are translated without asking. None yet.",
            &state.always_translate_languages,
            |language| TranslationAction::ToggleAlwaysLanguage {
                language,
                tab_id: None,
                from_settings: true,
            },
            all_languages()
                .filter(|(tag, _)| !state.should_always_translate(tag))
                .collect(),
            add_always,
            "always-tr-dd",
        );
        let never_card = list_card(
            "Never translate",
            "Pages in these languages are left as they are. None yet.",
            &state.never_translate_languages,
            |language| TranslationAction::ToggleNeverLanguage {
                language,
                tab_id: None,
                from_settings: true,
            },
            all_languages()
                .filter(|(tag, _)| !state.should_never_translate_language(tag))
                .collect(),
            add_never,
            "never-tr-dd",
        );

        let mut site_rows = vec![subsection_heading(
            "Websites left as they are",
            state
                .never_translate_sites
                .is_empty()
                .then_some("None yet. Choose \"Never translate this site\" in the translation panel."),
        )];
        site_rows.extend(state.never_translate_sites.iter().map(|site| {
            site_line(
                &theme,
                format!("never-site-{site}"),
                site.clone(),
                vec![
                    SettingsButton::new(
                        "Remove",
                        act(TranslationAction::ToggleNeverSite {
                            origin: site.clone(),
                            tab_id: None,
                            from_settings: true,
                        }),
                    )
                    .into_element(),
                ],
            )
        }));

        // --- Language packs on this computer (Firefox 160 `translations-settings-download-languages`) ---
        let pack_options: Vec<(String, String)> = SUPPORTED_LANGUAGES
            .iter()
            .filter(|language| language.tag != "en")
            .map(|language| {
                let installed = if state.is_language_installed(language.tag) {
                    ", installed"
                } else {
                    ""
                };
                (
                    language.tag.to_string(),
                    format!(
                        "{} ({} MB){installed}",
                        language.display_name,
                        language.format_size_mb()
                    ),
                )
            })
            .collect();
        let pack = picked(&download_pick.read(), &pack_options);
        let pack_installed = state.is_language_installed(&pack);
        let pack_downloading = state.is_language_downloading(&pack);

        let mut download_buttons =
            vec![SettingsButton::new("Download all", act(TranslationAction::DownloadAllLanguages)).into_element()];
        if state.installed_languages.iter().any(|tag| tag != "en") && !*confirm_delete_all.read() {
            download_buttons
                .push(SettingsButton::new("Remove all", move |_| confirm_delete_all.set(true)).into_element());
        }
        let mut pack_rows = vec![action_row(
            "downloads",
            false,
            "Language packs",
            Some("Kept in your profile, so a page is translated here and never sent anywhere."),
            download_buttons,
        )];
        if *confirm_delete_all.read() {
            let remove_all = act(TranslationAction::RemoveAllLanguages);
            pack_rows.push(site_line(
                &theme,
                "dl-pack-remove-all".to_string(),
                "Delete all downloaded language packs?".to_string(),
                vec![
                    SettingsButton::new("Cancel", move |_| confirm_delete_all.set(false)).into_element(),
                    SettingsButton::new("Delete all", move |_| {
                        remove_all(());
                        confirm_delete_all.set(false);
                    })
                    .danger(true)
                    .into_element(),
                ],
            ));
        }
        let download_pack = act(TranslationAction::DownloadLanguage { language: pack.clone() });
        pack_rows.push(field_line(vec![
            rect()
                .width(Size::flex(1.0))
                .child(
                    SettingsDropdownRow::new("Language", pack, pack_options, move |tag: String| {
                        download_pick.set(tag);
                    })
                    .key("dl-pack-dd"),
                )
                .into_element(),
            SettingsButton::new(
                if pack_downloading {
                    "Downloading\u{2026}"
                } else if pack_installed {
                    "Installed"
                } else {
                    "Download"
                },
                download_pack,
            )
            .primary(!pack_installed && !pack_downloading)
            .disabled(pack_installed || pack_downloading)
            .into_element(),
        ]));

        // The ones on their way or failed come first, so their progress stays in view.
        let mut tracked: Vec<String> = Vec::new();
        for tag in state
            .downloading_languages
            .iter()
            .chain(state.failed_downloads.keys())
            .chain(state.installed_languages.iter().filter(|tag| *tag != "en"))
        {
            if !tracked.iter().any(|have| is_same_language(have, tag)) {
                tracked.push(tag.clone());
            }
        }
        let confirming = confirm_delete.read().clone();
        for tag in &tracked {
            let name = language_display_name(tag);
            let size = find_supported_language(tag)
                .map(|language| language.format_size_mb())
                .unwrap_or_else(|| "18".to_string());
            let downloading = state.is_language_downloading(tag);
            let failed = state.failed_downloads.get(tag);
            let key = format!("dl-pack-{tag}");
            if confirming
                .as_deref()
                .is_some_and(|pending| is_same_language(pending, tag))
            {
                let remove = act(TranslationAction::RemoveLanguage { language: tag.clone() });
                pack_rows.push(site_line(
                    &theme,
                    key,
                    format!("Delete {name} ({size} MB)?"),
                    vec![
                        SettingsButton::new("Cancel", move |_| confirm_delete.set(None)).into_element(),
                        SettingsButton::new("Delete", move |_| {
                            remove(());
                            confirm_delete.set(None);
                        })
                        .danger(true)
                        .into_element(),
                    ],
                ));
                continue;
            }
            let mut trailing: Vec<Element> = Vec::new();
            if downloading {
                trailing.push(Spinner::new(13.0, detail_color(&theme)).into_element());
                trailing.push(state_tag("Downloading\u{2026}", UiTone::Warning));
            } else {
                if failed.is_some() {
                    trailing.push(state_tag("Failed", UiTone::Danger));
                    trailing.push(
                        SettingsButton::new(
                            "Try again",
                            act(TranslationAction::DownloadLanguage { language: tag.clone() }),
                        )
                        .into_element(),
                    );
                }
                if state.is_language_installed(tag) {
                    let tag = tag.clone();
                    trailing.push(state_tag("Installed", UiTone::Success));
                    trailing.push(
                        SettingsButton::new("Remove", move |_| confirm_delete.set(Some(tag.clone()))).into_element(),
                    );
                }
            }
            pack_rows.push(site_line(&theme, key, format!("{name}, {size} MB"), trailing));
            if let Some(error) = failed.filter(|_| !downloading) {
                pack_rows.push(quiet_note(format!("{name} did not download: {error}")));
            }
        }
        if tracked.is_empty() {
            pack_rows.push(quiet_note(
                "None yet. The pack a page needs downloads by itself when you translate the page.",
            ));
        }

        let mut language_rows = vec![subsection_heading(
            "Websites are shown in",
            Some("The first one a website speaks. Pages are also translated into them."),
        )];
        language_rows.extend(preferred_rows);

        settings_group_section(vec![
            subsection_heading("Languages and translation", None),
            settings_card(language_rows),
            tile_grid(
                width,
                vec![
                    ControlTile::switch("translate", "Translate pages", state.enabled)
                        .detail(format!("On this computer, with {}", state.engine_name))
                        .on_press(act(TranslationAction::SetEnabled {
                            enabled: !state.enabled,
                        }))
                        .into_element(),
                    ControlTile::switch("chat", "Always offer", state.automatically_popup)
                        .detail("Asks once for each website in another language")
                        .disabled(!state.enabled)
                        .on_press(act(TranslationAction::SetAutomaticallyPopup {
                            enabled: !state.automatically_popup,
                        }))
                        .into_element(),
                ],
            ),
            always_card,
            never_card,
            settings_card(site_rows),
            settings_card(pack_rows),
        ])
    }
}

/// `value` while it can still be picked, or the first that can.
fn picked(value: &str, options: &[(String, String)]) -> String {
    options
        .iter()
        .find(|(tag, _)| tag == value)
        .or_else(|| options.first())
        .map(|(tag, _)| tag.clone())
        .unwrap_or_default()
}

/// A language to pick, and the button that adds it to a list.
fn add_line(
    title: &str,
    key: &'static str,
    picked: String,
    options: Vec<(String, String)>,
    on_pick: impl Into<EventHandler<String>>,
    on_add: impl Into<EventHandler<()>>,
) -> Element {
    field_line(vec![
        rect()
            .width(Size::flex(1.0))
            .child(SettingsDropdownRow::new(title, picked, options, on_pick).key(key))
            .into_element(),
        SettingsButton::new("Add", on_add).icon("add").into_element(),
    ])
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
        let bg = feedback.background(
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
            plate_color(&theme, Plate::Open),
        );
        let on_remove = self.on_remove.clone();
        let pad = Gaps::new(5.0, 9.0, 5.0, 12.0);
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(999.0), pad))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(5.0)
                .padding(pad)
                .margin(Gaps::new(0.0, 0.0, 6.0, 0.0))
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
