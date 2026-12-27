/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing Browser Data Import, Default Browser prompt, Settings → General, and Spell Checking
//! context menu surfaces.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::menus::ContextMenuCard;
use crate::ui::core_view::use_core;
use crate::ui::import::{DefaultBrowserPromptCard, ImportDialogCard};
use crate::ui::settings::SettingsView;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::default_browser::{DefaultBrowserState, DefaultBrowserStatus};
use zendia_browser_core::import::{
    ALL_PROFILES_ID, ImportDialogState, ImportJobPhase, ImportProfileInfo, ImportResourceKind, ImportSourceInfo,
    ImportSummary,
};
use zendia_browser_core::menus::{PageContextMenuKind, PageContextMenuRequest, build_page_context_menu};
use zendia_browser_core::model::TabId;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::spellcheck::{SpellCheckState, SpellLanguageInfo};
use zendia_keymap::KeyTable;

#[derive(Clone)]
pub struct ImportDefaultSpellSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for ImportDefaultSpellSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for ImportDefaultSpellSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ImportDefaultSpellSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn sample_sources() -> Vec<ImportSourceInfo> {
    vec![
        ImportSourceInfo {
            key: "chrome".to_string(),
            name: "Google Chrome".to_string(),
            available_resources: vec![
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Passwords,
            ],
            profiles: vec![
                ImportProfileInfo {
                    id: "Default".to_string(),
                    name: "Personal".to_string(),
                    path: "/fake/.config/google-chrome/Default".to_string(),
                    available_resources: vec![
                        ImportResourceKind::Bookmarks,
                        ImportResourceKind::History,
                        ImportResourceKind::Passwords,
                    ],
                    is_all_profiles: false,
                },
                ImportProfileInfo {
                    id: "Profile 1".to_string(),
                    name: "Work".to_string(),
                    path: "/fake/.config/google-chrome/Profile 1".to_string(),
                    available_resources: vec![ImportResourceKind::Bookmarks, ImportResourceKind::History],
                    is_all_profiles: false,
                },
                ImportProfileInfo {
                    id: ALL_PROFILES_ID.to_string(),
                    name: "All profiles".to_string(),
                    path: String::new(),
                    available_resources: vec![
                        ImportResourceKind::Bookmarks,
                        ImportResourceKind::History,
                        ImportResourceKind::Passwords,
                    ],
                    is_all_profiles: true,
                },
            ],
        },
        ImportSourceInfo {
            key: "zen".to_string(),
            name: "Zen".to_string(),
            available_resources: ImportResourceKind::ALL.to_vec(),
            profiles: vec![ImportProfileInfo {
                id: "default-release".to_string(),
                name: "Default (release)".to_string(),
                path: "/fake/.zen/default-release".to_string(),
                available_resources: ImportResourceKind::ALL.to_vec(),
                is_all_profiles: false,
            }],
        },
        ImportSourceInfo {
            key: "firefox".to_string(),
            name: "Firefox".to_string(),
            available_resources: vec![
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Passwords,
            ],
            profiles: vec![ImportProfileInfo {
                id: "default-release".to_string(),
                name: "default-release".to_string(),
                path: "/fake/.mozilla/firefox/default-release".to_string(),
                available_resources: vec![
                    ImportResourceKind::Bookmarks,
                    ImportResourceKind::History,
                    ImportResourceKind::Passwords,
                ],
                is_all_profiles: false,
            }],
        },
        ImportSourceInfo {
            key: "arc".to_string(),
            name: "Arc".to_string(),
            available_resources: vec![
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Spaces,
            ],
            profiles: vec![ImportProfileInfo {
                id: "Default".to_string(),
                name: "Default".to_string(),
                path: "/fake/.config/Arc/User Data/Default".to_string(),
                available_resources: vec![
                    ImportResourceKind::Bookmarks,
                    ImportResourceKind::History,
                    ImportResourceKind::Spaces,
                ],
                is_all_profiles: false,
            }],
        },
        ImportSourceInfo {
            key: "ardia".to_string(),
            name: "Ardia".to_string(),
            available_resources: vec![
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Spaces,
            ],
            profiles: vec![ImportProfileInfo {
                id: "Default".to_string(),
                name: "Default".to_string(),
                path: "/fake/.config/ardia/Default".to_string(),
                available_resources: vec![
                    ImportResourceKind::Bookmarks,
                    ImportResourceKind::History,
                    ImportResourceKind::Spaces,
                ],
                is_all_profiles: false,
            }],
        },
        ImportSourceInfo {
            key: "brave".to_string(),
            name: "Brave".to_string(),
            available_resources: vec![ImportResourceKind::Bookmarks, ImportResourceKind::History],
            profiles: vec![ImportProfileInfo {
                id: "Default".to_string(),
                name: "Default".to_string(),
                path: "/fake/.config/BraveSoftware/Brave-Browser/Default".to_string(),
                available_resources: vec![ImportResourceKind::Bookmarks, ImportResourceKind::History],
                is_all_profiles: false,
            }],
        },
    ]
}

fn sample_import_state(state_id: &str) -> ImportDialogState {
    let sources = sample_sources();
    match state_id {
        "import-zen-spaces" => ImportDialogState {
            open: false,
            sources,
            selected_source_key: Some("zen".to_string()),
            selected_profile_id: Some("default-release".to_string()),
            selected_resources: ImportResourceKind::ALL.to_vec(),
            bookmarks_as_pinned_folders: true,
            phase: ImportJobPhase::Idle,
            last_summary: None,
        },
        "import-progress" => ImportDialogState {
            open: false,
            sources,
            selected_source_key: Some("zen".to_string()),
            selected_profile_id: Some("default-release".to_string()),
            selected_resources: ImportResourceKind::ALL.to_vec(),
            bookmarks_as_pinned_folders: true,
            phase: ImportJobPhase::Running {
                source_name: "Zen".to_string(),
            },
            last_summary: None,
        },
        "import-done" => ImportDialogState {
            open: false,
            sources,
            selected_source_key: Some("zen".to_string()),
            selected_profile_id: Some("default-release".to_string()),
            selected_resources: ImportResourceKind::ALL.to_vec(),
            bookmarks_as_pinned_folders: true,
            phase: ImportJobPhase::Done,
            last_summary: Some(ImportSummary {
                source_key: "zen".to_string(),
                source_name: "Zen".to_string(),
                profile_name: "Default (release)".to_string(),
                bookmarks_imported: 48,
                pinned_folders_imported: 5,
                pinned_tabs_imported: 19,
                history_imported: 312,
                passwords_imported: 14,
                spaces_imported: 3,
                essentials_imported: 4,
                cookies_imported: 1_204,
                warnings: vec![
                    "1 encrypted password could not be decrypted (keyring locked or unavailable).".to_string(),
                ],
            }),
        },
        "import-empty" => ImportDialogState {
            open: false,
            sources: Vec::new(),
            selected_source_key: None,
            selected_profile_id: None,
            selected_resources: Vec::new(),
            bookmarks_as_pinned_folders: true,
            phase: ImportJobPhase::Idle,
            last_summary: None,
        },
        _ => ImportDialogState {
            open: false,
            sources,
            selected_source_key: Some("chrome".to_string()),
            selected_profile_id: Some("Default".to_string()),
            selected_resources: vec![
                ImportResourceKind::Bookmarks,
                ImportResourceKind::History,
                ImportResourceKind::Passwords,
            ],
            bookmarks_as_pinned_folders: true,
            phase: ImportJobPhase::Idle,
            last_summary: None,
        },
    }
}

fn sample_spellcheck_state() -> SpellCheckState {
    SpellCheckState {
        enabled: true,
        engine_available: true,
        engine_name: "Hunspell 1.7.5".to_string(),
        available_languages: vec![
            SpellLanguageInfo {
                code: "en-US".to_string(),
                display_name: "English (United States)".to_string(),
                dic_path: "/usr/share/hunspell/en_US.dic".to_string(),
            },
            SpellLanguageInfo {
                code: "es-ES".to_string(),
                display_name: "Spanish (Spain)".to_string(),
                dic_path: "/usr/share/hunspell/es_ES.dic".to_string(),
            },
            SpellLanguageInfo {
                code: "fr-FR".to_string(),
                display_name: "French (France)".to_string(),
                dic_path: "/usr/share/hunspell/fr_FR.dic".to_string(),
            },
        ],
        active_languages: vec!["en-US".to_string()],
        personal_words: vec!["Zendia".to_string(), "Ladybird".to_string(), "Freya".to_string()],
        user_dictionary_dir: Some("/home/user/.config/Zendia/dictionaries".to_string()),
    }
}

fn apply_fixture(gallery_core: &GalleryCore, state_id: &str) {
    let stub = gallery_core.stub();
    let mut model = super::gallery_sample_model();
    model.theme = stub.model().theme.clone();
    model.import_dialog = sample_import_state(state_id);
    model.default_browser = DefaultBrowserState {
        status: DefaultBrowserStatus::NotDefault,
        checking: false,
        making_default: false,
        prompt_visible: false,
        last_error: None,
    };
    model.spellcheck = sample_spellcheck_state();
    stub.replace_model(model);
}

impl Component for ImportDefaultSpellSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let settings_group = use_state(|| SettingsGroupId::General);
        let settings_search = use_state(String::new);
        let state_id = self.state_id.clone();
        let gallery_core = Arc::clone(&self.gallery_core);
        use_hook(move || {
            apply_fixture(&gallery_core, &state_id);
        });
        let (live_import, live_db) = {
            let model = core.model().read();
            (model.import_dialog.clone(), model.default_browser.clone())
        };

        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let backdrop_bg = if is_dark {
            Color::from_rgb(20, 24, 36)
        } else {
            Color::from_rgb(225, 232, 244)
        };
        let blob_a = if is_dark {
            Rgba::from_rgb_alpha(96, 132, 235, 0.24).to_color()
        } else {
            Rgba::from_rgb_alpha(96, 132, 235, 0.22).to_color()
        };
        let blob_b = if is_dark {
            Rgba::from_rgb_alpha(232, 114, 158, 0.20).to_color()
        } else {
            Rgba::from_rgb_alpha(232, 114, 158, 0.18).to_color()
        };

        let content: Element = match self.state_id.as_str() {
            "settings-general" => rect()
                .width(Size::fill())
                .height(Size::px(790.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .overflow(Overflow::Clip)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.color(ThemeRole::Border)),
                )
                .child(SettingsView::new(settings_group, settings_search).key("gallery-settings-general"))
                .into_element(),
            "spell-context-menu" => {
                let req = PageContextMenuRequest {
                    tab_id: Some(TabId(1)),
                    kind: PageContextMenuKind::Page,
                    is_editable: true,
                    misspelled_word: Some("browsr".to_string()),
                    spelling_guesses: vec!["browser".to_string(), "browsed".to_string(), "browses".to_string()],
                    spell_check_available: true,
                    spell_check_enabled: true,
                    spell_check_languages: vec![
                        ("en-US".to_string(), "English (United States)".to_string()),
                        ("es-ES".to_string(), "Spanish (Spain)".to_string()),
                        ("fr-FR".to_string(), "French (France)".to_string()),
                    ],
                    active_spell_check_languages: vec!["en-US".to_string()],
                    can_report_website_issue: true,
                    can_inspect_element: true,
                    ..PageContextMenuRequest::default()
                };
                let key_table = KeyTable::standard();
                let items = build_page_context_menu(&req, &[], Some(&key_table));
                rect()
                    .width(Size::fill())
                    .min_height(Size::px(540.0))
                    .padding(Gaps::new_all(28.0))
                    .corner_radius(CornerRadius::new_all(14.0))
                    .background(backdrop_bg)
                    .center()
                    .child(ContextMenuCard::new(items).key("spell-ctx-menu"))
                    .into_element()
            }
            "default-prompt" => glass_stage(
                backdrop_bg,
                blob_a,
                blob_b,
                DefaultBrowserPromptCard::new(live_db)
                    .key("gallery-default-prompt")
                    .into_element(),
            ),
            _ => {
                let state = if live_import.sources.is_empty() && self.state_id != "import-empty" {
                    sample_import_state(&self.state_id)
                } else {
                    live_import
                };
                glass_stage(
                    backdrop_bg,
                    blob_a,
                    blob_b,
                    ImportDialogCard::new(state)
                        .key(format!("gallery-import-{}", self.state_id))
                        .into_element(),
                )
            }
        };

        rect().width(Size::fill()).padding(Gaps::new_all(20.0)).child(content)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn glass_stage(backdrop_bg: Color, blob_a: Color, blob_b: Color, card: Element) -> Element {
    rect()
        .width(Size::fill())
        .height(Size::px(760.0))
        .corner_radius(CornerRadius::new_all(14.0))
        .overflow(Overflow::Clip)
        .background(backdrop_bg)
        .child(
            rect()
                .position(Position::new_absolute().left(48.0).top(36.0))
                .width(Size::px(280.0))
                .height(Size::px(280.0))
                .corner_radius(CornerRadius::new_all(140.0))
                .background(blob_a),
        )
        .child(
            rect()
                .position(Position::new_absolute().right(64.0).bottom(36.0))
                .width(Size::px(260.0))
                .height(Size::px(260.0))
                .corner_radius(CornerRadius::new_all(130.0))
                .background(blob_b),
        )
        .child(
            rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .center()
                .child(card),
        )
        .into_element()
}
