/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing Full-Page Translation: address bar translate button (offered, active with
//! target language badge, and busy spinner), Liquid Glass translation panel in every Firefox 160 state,
//! and Settings → General → Languages & Translations.

use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, gallery_sample_model, glass_backdrop, state_caption};
use crate::ui::chrome::address_bar::translation_panel::TranslationPanelCard;
use crate::ui::chrome::toolbar::LocationBar;
use crate::ui::settings::languages::LanguagesTranslationsSection;
use freya::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;
use zendia_browser_core::model::TabId;
use zendia_browser_core::translation::{PageTranslationStatus, TabTranslationState, TranslationState};

#[derive(Clone)]
pub struct TranslationSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for TranslationSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for TranslationSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl TranslationSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn configure_translation_model(gallery_core: &GalleryCore, state_id: &str) -> TabId {
    let mut model = gallery_sample_model();
    let tab_id = model.active_tab.unwrap_or(TabId(1));
    if let Some(tab) = model.tabs.iter_mut().find(|t| t.id == tab_id) {
        tab.url = "https://bonjour.example.fr/articles/guide".to_string();
        tab.title = "Guide de bienvenue — Bonjour".to_string();
    }

    let mut tr = TranslationState {
        enabled: true,
        automatically_popup: true,
        prefer_higher_quality: false,
        has_ever_translated: state_id != "offer-intro",
        preferred_languages: vec!["en".to_string()],
        always_translate_languages: vec!["de".to_string()],
        never_translate_languages: vec!["es".to_string()],
        never_translate_sites: vec!["https://docs.example.org".to_string()],
        most_recent_target_languages: vec!["en".to_string()],
        installed_languages: vec!["fr".to_string(), "de".to_string()],
        downloading_languages: Vec::new(),
        failed_downloads: BTreeMap::new(),
        engine_name: "On-device Translator".to_string(),
        models_dir: Some("/home/user/.config/zendia/translations/models".to_string()),
    };

    let tab_state = match state_id {
        "offer-intro" | "offer-default" | "settings-menu" => TabTranslationState {
            detected_language: Some("fr".to_string()),
            declared_language: Some("fr".to_string()),
            is_detected_supported: true,
            source_language: Some("fr".to_string()),
            target_language: Some("en".to_string()),
            active_source_language: None,
            active_target_language: None,
            status: PageTranslationStatus::Idle,
            offered: true,
            targets: Vec::new(),
            site_origin: Some("https://bonjour.example.fr".to_string()),
            higher_quality_available: state_id == "settings-menu",
        },
        "revisit-translated" => TabTranslationState {
            detected_language: Some("fr".to_string()),
            declared_language: Some("fr".to_string()),
            is_detected_supported: true,
            source_language: Some("fr".to_string()),
            target_language: Some("en".to_string()),
            active_source_language: Some("fr".to_string()),
            active_target_language: Some("en".to_string()),
            status: PageTranslationStatus::Translated,
            offered: true,
            targets: Vec::new(),
            site_origin: Some("https://bonjour.example.fr".to_string()),
            higher_quality_available: false,
        },
        "unsupported" => TabTranslationState {
            detected_language: Some("la".to_string()),
            declared_language: Some("la".to_string()),
            is_detected_supported: false,
            source_language: None,
            target_language: Some("en".to_string()),
            active_source_language: None,
            active_target_language: None,
            status: PageTranslationStatus::Idle,
            offered: true,
            targets: Vec::new(),
            site_origin: Some("https://latin.example.org".to_string()),
            higher_quality_available: false,
        },
        "error-loading" => {
            // Put the error state on the active tab and a downloading state on a secondary tab so both render side by side.
            let busy_tab = TabId(909);
            model.tab_translations.insert(
                busy_tab,
                TabTranslationState {
                    detected_language: Some("fr".to_string()),
                    declared_language: Some("fr".to_string()),
                    is_detected_supported: true,
                    source_language: Some("fr".to_string()),
                    target_language: Some("en".to_string()),
                    active_source_language: Some("fr".to_string()),
                    active_target_language: Some("en".to_string()),
                    status: PageTranslationStatus::DownloadingModel {
                        language: "fr".to_string(),
                    },
                    offered: true,
                    targets: Vec::new(),
                    site_origin: Some("https://bonjour.example.fr".to_string()),
                    higher_quality_available: false,
                },
            );
            TabTranslationState {
                detected_language: Some("fr".to_string()),
                declared_language: Some("fr".to_string()),
                is_detected_supported: true,
                source_language: Some("fr".to_string()),
                target_language: Some("en".to_string()),
                active_source_language: Some("fr".to_string()),
                active_target_language: Some("en".to_string()),
                status: PageTranslationStatus::Error("HTTP 503 downloading fr.json".to_string()),
                offered: true,
                targets: Vec::new(),
                site_origin: Some("https://bonjour.example.fr".to_string()),
                higher_quality_available: false,
            }
        }
        "settings-languages" => {
            tr.preferred_languages = vec!["en".to_string(), "fr".to_string()];
            tr.downloading_languages = vec!["ja".to_string()];
            tr.failed_downloads
                .insert("es".to_string(), "Connection refused (offline test server)".to_string());
            TabTranslationState::default()
        }
        _ => TabTranslationState::default(),
    };

    model.translation = tr;
    model.tab_translations.insert(tab_id, tab_state);
    gallery_core.stub().replace_model(model);
    tab_id
}

impl Component for TranslationSection {
    fn render(&self) -> impl IntoElement {
        let state_id = self.state_id.clone();
        let gallery_core = Arc::clone(&self.gallery_core);
        let tab_id = use_hook(move || configure_translation_model(&gallery_core, &state_id));
        let location = use_state(|| "https://bonjour.example.fr/articles/guide".to_string());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);

        match self.state_id.as_str() {
            "settings-languages" => ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new_all(20.0))
                        .child(LanguagesTranslationsSection),
                )
                .into_element(),
            "error-loading" => rect()
                .width(Size::fill())
                .padding(Gaps::new_all(20.0))
                .spacing(16.0)
                .child(demo_card(
                    "Downloading & Error States",
                    "Busy download indicator ('Please wait…') alongside retryable translation error banner.",
                    glass_backdrop(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::center())
                            .cross_align(Alignment::start())
                            .spacing(20.0)
                            .child(
                                rect()
                                    .spacing(6.0)
                                    .child(state_caption("DOWNLOADING MODEL"))
                                    .child(TranslationPanelCard::new(TabId(909), |_| {})),
                            )
                            .child(
                                rect()
                                    .spacing(6.0)
                                    .child(state_caption("TRANSLATION ERROR"))
                                    .child(TranslationPanelCard::new(tab_id, |_| {})),
                            ),
                    ),
                ))
                .into_element(),
            other => {
                let (title, subtitle) = match other {
                    "offer-intro" => (
                        "First-Run Translation Offer",
                        "Intro panel with on-device privacy explanation plus offered address bar translate icon.",
                    ),
                    "offer-default" => (
                        "Default Translation Panel",
                        "Standard Translate from / Translate to offer panel with Cancel and Translate actions.",
                    ),
                    "revisit-translated" => (
                        "Translated Revisit State",
                        "Active address bar translate pill with target language badge (EN) and Show original revisit card.",
                    ),
                    "settings-menu" => (
                        "Panel Settings Menu",
                        "Gear menu with Always translate, Never translate language/site, Always offer, Higher-quality models, and Manage languages.",
                    ),
                    "unsupported" => (
                        "Unsupported Language",
                        "Fallback card offering 'Change source language' to manually pick a supported language.",
                    ),
                    _ => ("Full-Page Translation", "Translation surface preview."),
                };
                let open_settings = other == "settings-menu";
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new_all(20.0))
                    .spacing(16.0)
                    .child(demo_card(
                        title,
                        subtitle,
                        rect()
                            .width(Size::fill())
                            .spacing(16.0)
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .spacing(6.0)
                                    .child(state_caption("ADDRESS BAR TRANSLATE BUTTON"))
                                    .child(LocationBar {
                                        location,
                                        location_a11y_id,
                                        compact_sidebar: false,
                                        floating: false,
                                    }),
                            )
                            .child(glass_backdrop(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .main_align(Alignment::center())
                                    .child(TranslationPanelCard::new(tab_id, |_| {}).with_settings_open(open_settings)),
                            )),
                    ))
                    .into_element()
            }
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
