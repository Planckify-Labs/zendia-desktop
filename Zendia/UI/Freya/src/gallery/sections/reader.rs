/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing Zendia's native Reader View across all Firefox colour schemes (Auto, Light, Dark, Sepia,
//! Contrast, Gray, Custom), the Text & Layout popover (with Advanced expanded), Read Aloud (Narrate) playback with
//! paragraph highlighting, right-to-left Arabic layout, Loading/Error states, and About → Licenses.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::about::AboutDialogCard;
use crate::ui::page::{ReaderPopover, ReaderView};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::model::TabId;
use zendia_browser_core::reader::{
    NarratePlaybackState, ReaderColorScheme, ReaderCustomColors, ReaderFontType, ReaderTabSession,
    sample_article_english, sample_article_rtl, sample_tts_voices,
};

const READER_TAB: TabId = TabId(12);
const LOADING_TAB: TabId = TabId(11);
const ERROR_TAB: TabId = TabId(10);

#[derive(Clone)]
pub struct ReaderSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for ReaderSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for ReaderSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ReaderSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn configure_fixture(state_id: &str, gallery_core: &GalleryCore) {
    let stub = gallery_core.stub();
    let mut model = super::gallery_sample_model();
    model.theme = stub.model().theme.clone();
    model.active_tab = Some(READER_TAB);
    if let Some(win) = model.windows.first_mut() {
        win.active_tab = Some(READER_TAB);
    }
    model.reader_voices = sample_tts_voices();

    let mut reader_settings = zendia_browser_core::reader::ReaderSettings::default();
    let article = if state_id == "rtl-article" {
        sample_article_rtl()
    } else {
        sample_article_english()
    };

    let mut session = ReaderTabSession::ready(READER_TAB, article.clone(), (0.0, 420.0), 0.0);
    session
        .visited_links
        .insert("https://github.com/mozilla/readability".to_string());

    match state_id {
        "theme-light" => {
            reader_settings.color_scheme = ReaderColorScheme::Light;
        }
        "theme-dark" => {
            reader_settings.color_scheme = ReaderColorScheme::Dark;
        }
        "theme-sepia" => {
            reader_settings.color_scheme = ReaderColorScheme::Sepia;
        }
        "theme-contrast" => {
            reader_settings.color_scheme = ReaderColorScheme::Contrast;
        }
        "theme-gray" => {
            reader_settings.color_scheme = ReaderColorScheme::Gray;
        }
        "theme-custom" => {
            reader_settings.color_scheme = ReaderColorScheme::Custom;
            reader_settings.custom_colors = ReaderCustomColors {
                foreground: "#ECFDF5".to_string(),
                background: "#0B2926".to_string(),
                unvisited_links: "#5EEAD4".to_string(),
                visited_links: "#C4B5FD".to_string(),
                selection_highlight: "#134E4A".to_string(),
            };
        }
        "typography-popover" => {
            reader_settings.color_scheme = ReaderColorScheme::Auto;
            reader_settings.font_type = ReaderFontType::Serif;
            reader_settings.font_size = 6;
            reader_settings.content_width = 4;
            reader_settings.line_height = 5;
            reader_settings.character_spacing = 2;
            reader_settings.word_spacing = 2;
        }
        "narrate-speaking" => {
            reader_settings.color_scheme = ReaderColorScheme::Auto;
            reader_settings.narrate_rate = 15;
            session.narrate.state = NarratePlaybackState::Speaking;
            session.narrate.current_segment = Some(2);
            session.narrate.utterance_id = 42;
        }
        "rtl-article" => {
            reader_settings.color_scheme = ReaderColorScheme::Auto;
        }
        "loading-error" => {
            model
                .reader_sessions
                .insert(LOADING_TAB, ReaderTabSession::loading(LOADING_TAB));
            model.reader_sessions.insert(
                ERROR_TAB,
                ReaderTabSession::error(ERROR_TAB, "Failed to load article from page".to_string(), (0.0, 0.0)),
            );
        }
        _ => {
            reader_settings.color_scheme = ReaderColorScheme::Auto;
        }
    }

    model.settings.reader = reader_settings;
    model.reader_sessions.insert(READER_TAB, session);
    model.tab_reader.insert(READER_TAB, (true, true));
    stub.replace_model(model);
}

impl Component for ReaderSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let seeded = use_state(|| false);
        if !*seeded.peek() {
            configure_fixture(&self.state_id, &self.gallery_core);
            let mut s = seeded;
            s.set(true);
        }

        if self.state_id == "loading-error" {
            return rect()
                .width(Size::fill())
                .height(Size::fill())
                .padding(Gaps::new_all(20.0))
                .spacing(16.0)
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(300.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .spacing(16.0)
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(12.0))
                                .overflow(Overflow::Clip)
                                .border(
                                    Border::new()
                                        .width(1.0)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(theme.color(ThemeRole::BorderSubtle)),
                                )
                                .child(
                                    ReaderView::for_tab(ERROR_TAB)
                                        .key("gallery-reader-error")
                                        .width(Size::fill())
                                        .height(Size::fill()),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(12.0))
                                .overflow(Overflow::Clip)
                                .border(
                                    Border::new()
                                        .width(1.0)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(theme.color(ThemeRole::BorderSubtle)),
                                )
                                .child(
                                    ReaderView::for_tab(LOADING_TAB)
                                        .key("gallery-reader-loading")
                                        .width(Size::fill())
                                        .height(Size::fill()),
                                ),
                        ),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .center()
                        .child(AboutDialogCard::new().show_licenses(true)),
                )
                .into_element();
        }

        let initial_popover = match self.state_id.as_str() {
            "typography-popover" => Some(ReaderPopover::Typography),
            "theme-light" | "theme-custom" => Some(ReaderPopover::Theme),
            "narrate-speaking" => Some(ReaderPopover::Narrate),
            _ => None,
        };
        let initial_advanced = self.state_id == "typography-popover";
        let mut view = ReaderView::for_tab(READER_TAB)
            .key(format!("gallery-reader-{}", self.state_id))
            .initial_popover(initial_popover)
            .initial_advanced_open(initial_advanced)
            .width(Size::fill())
            .height(Size::fill());
        if self.state_id == "theme-custom" {
            view = view.initial_color_tab_custom(true);
        } else if self.state_id == "theme-light" {
            view = view.initial_color_tab_custom(false);
        }

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new_all(16.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .corner_radius(CornerRadius::new_all(14.0))
                    .overflow(Overflow::Clip)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::BorderSubtle)),
                    )
                    .child(view),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
