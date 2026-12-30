/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers, Firefox Translations state machine, and Hub bridge helpers for full-page translation,
//! page IME composition tracking, and screen reader activation state.

use super::StubBackend;
use crate::commands::{CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::ime::ImeCompositionState;
use crate::model::{TabId, WindowId};
use crate::settings::SettingsGroupId;
use crate::translation::{
    CheckboxPageAction, CheckboxPageActionResult, MAX_RECENT_TARGET_LANGUAGES, PageTranslationStatus,
    SUPPORTED_LANGUAGES, TabTranslationState, TranslationAction, TranslationOfferDecision, TranslationProfileData,
    TranslationTargetInfo, TranslatorBackend, canonical_translation_tag, evaluate_offer, is_same_language,
    is_supported_language, load_profile_data, normalize_lang_tag, save_profile_data, translatable_host,
    translatable_site_origin,
};
use std::path::PathBuf;
use std::sync::Arc;

/// Bridge from [`StubBackend`] out to the Hub IPC translator controller in `UI/Freya`.
pub trait TranslationHubSink: Send + Sync {
    /// Ask Hub to translate `tab_id` from `source_language` to `target_language` (installing a per-view source
    /// language override if the user changed "Translate from").
    fn translate_to(&self, tab_id: TabId, source_language: &str, target_language: &str);

    /// Ask Hub to restore `tab_id` to its original untranslated page.
    fn show_original(&self, tab_id: TabId);

    /// Download offline translation language model pack(s) in the background. When `pending_translate` is
    /// `Some((tab_id, source, target))`, starts translating `tab_id` automatically once all required packs succeed.
    fn download_languages(&self, languages: Vec<String>, pending_translate: Option<(TabId, String, String)>);

    /// Forward `view_prefer_higher_quality_translation` to Hub.
    fn prefer_higher_quality(&self, tab_id: Option<TabId>, prefer: bool);

    /// Notify Hub (`translator_languages_changed`) that installed offline models changed.
    fn notify_languages_changed(&self);

    /// Push updated preferred website languages (`Accept-Language` / Hub `languages`) to Hub settings.
    fn push_preferred_languages(&self, languages: &[String]);
}

impl StubBackend {
    /// Seeds the OS-detected preferred website languages used whenever the user has not explicitly customized
    /// `preferred_languages` in settings or `<profile>/translations.json`.
    pub fn set_system_preferred_languages(&self, languages: Vec<String>) {
        let cleaned: Vec<String> = languages
            .into_iter()
            .map(|l| l.trim().replace('_', "-"))
            .filter(|l| !l.is_empty())
            .collect();
        if cleaned.is_empty() {
            return;
        }
        let tr_state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.settings.preferred_languages.is_empty() {
                state.model.translation.preferred_languages = cleaned;
                Some(state.model.translation.clone())
            } else {
                None
            }
        };
        if let Some(state) = tr_state {
            self.bus.publish(Event::TranslationChanged { state });
        }
    }

    /// Installs the translator backend (typically [`crate::translation::LocalTranslatorBackend`]), loads
    /// `<profile>/translations.json` if `profile_dir` is given, and publishes [`Event::TranslationChanged`].
    pub fn attach_translator_backend(&self, backend: Arc<dyn TranslatorBackend>, profile_dir: Option<PathBuf>) {
        *self
            .translator_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = backend.clone();

        let profile_data = profile_dir.as_deref().map(load_profile_data);
        let (tr_state, settings_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.translation_profile_dir = profile_dir;
            if let Some(data) = profile_data {
                if !data.preferred_languages.is_empty() {
                    state.model.translation.preferred_languages = data.preferred_languages.clone();
                    state.model.settings.preferred_languages = data.preferred_languages;
                }
                state.model.translation.always_translate_languages = data.always_translate_languages;
                state.model.translation.never_translate_languages = data.never_translate_languages;
                state.model.translation.never_translate_sites = data.never_translate_sites;
                state.model.translation.most_recent_target_languages = data.most_recent_target_languages;
                state.model.translation.has_ever_translated = data.has_ever_translated;
                state.model.settings.translations_has_ever_translated = data.has_ever_translated;
            }
            state.model.translation.enabled = state.model.settings.translations_enabled;
            state.model.translation.automatically_popup = state.model.settings.translations_automatically_popup;
            state.model.translation.prefer_higher_quality = state.model.settings.translations_prefer_higher_quality;
            if !state.model.settings.preferred_languages.is_empty() {
                state.model.translation.preferred_languages = state.model.settings.preferred_languages.clone();
            }
            state.model.translation.installed_languages = backend.installed_languages();
            state.model.translation.engine_name = backend.engine_name();
            state.model.translation.models_dir = backend.models_dir().map(|p| p.to_string_lossy().into_owned());
            (state.model.translation.clone(), state.model.settings.clone())
        };
        self.bus.publish(Event::TranslationChanged { state: tr_state });
        self.bus.publish(Event::BrowserSettingsChanged {
            settings: settings_changed,
        });
    }

    /// Attaches the Hub IPC sink used to forward translation commands to the engine.
    pub fn attach_translation_hub_sink(&self, sink: Arc<dyn TranslationHubSink>) {
        *self
            .translation_hub_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(sink);
    }

    /// Returns the currently attached translator backend.
    pub fn translator_backend(&self) -> Arc<dyn TranslatorBackend> {
        self.translator_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn current_translation_hub_sink(&self) -> Option<Arc<dyn TranslationHubSink>> {
        self.translation_hub_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Syncs `model.translation` scalar preferences from `model.settings` (called after `apply_browser_settings`
    /// or `settings.set` / `settings.reset_group`).
    pub(super) fn sync_translation_state_from_settings(&self) {
        let backend = self.translator_backend();
        let tr_state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.translation.enabled = state.model.settings.translations_enabled;
            state.model.translation.automatically_popup = state.model.settings.translations_automatically_popup;
            state.model.translation.prefer_higher_quality = state.model.settings.translations_prefer_higher_quality;
            state.model.translation.has_ever_translated =
                state.model.translation.has_ever_translated || state.model.settings.translations_has_ever_translated;
            if !state.model.settings.preferred_languages.is_empty() {
                state.model.translation.preferred_languages = state.model.settings.preferred_languages.clone();
            }
            state.model.translation.installed_languages = backend.installed_languages();
            state.model.translation.engine_name = backend.engine_name();
            state.model.translation.models_dir = backend.models_dir().map(|p| p.to_string_lossy().into_owned());
            state.model.translation.clone()
        };
        self.bus.publish(Event::TranslationChanged { state: tr_state });
    }

    fn persist_translation_profile(&self) {
        let (dir, data) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(dir) = state.translation_profile_dir.clone() else {
                return;
            };
            let t = &state.model.translation;
            let data = TranslationProfileData {
                // Only persist `preferred_languages` when the user has explicitly customized them so
                // unrelated translation actions (e.g. "Never translate this site") don't freeze OS-default locales.
                preferred_languages: state.model.settings.preferred_languages.clone(),
                always_translate_languages: t.always_translate_languages.clone(),
                never_translate_languages: t.never_translate_languages.clone(),
                never_translate_sites: t.never_translate_sites.clone(),
                most_recent_target_languages: t.most_recent_target_languages.clone(),
                has_ever_translated: t.has_ever_translated,
            };
            (dir, data)
        };
        save_profile_data(&dir, &data);
    }

    /// Clears ephemeral translation state belonging to private browsing windows (called on private session reset).
    pub fn clear_private_translation_state(&self) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.private_never_translate_sites.clear();
    }

    /// Resets per-tab translation state when `tab_id` commits a new top-level navigation.
    pub fn on_tab_navigation_reset_translation(&self, tab_id: TabId, new_url: &str) {
        let site_origin = translatable_site_origin(new_url);
        let cleared = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            // Keep `pending_retranslate` only if we are reloading the same origin (switching target language).
            let keep_pending = state
                .translation_pending_retranslate
                .get(&tab_id)
                .is_some_and(|(expected_origin, _, _)| expected_origin == &site_origin);
            if !keep_pending {
                state.translation_pending_retranslate.remove(&tab_id);
            }
            state.model.tab_translations.remove(&tab_id).is_some()
        };
        if cleared {
            self.bus.publish(Event::TabTranslationChanged { tab_id, state: None });
        }
    }

    /// Called by the Hub translator adapter when a page's language has been detected after load finish.
    pub fn on_page_language_detected(
        &self,
        tab_id: TabId,
        url: &str,
        declared_language: Option<String>,
        detected_language: Option<String>,
    ) {
        let site_origin = translatable_site_origin(url);
        let host = translatable_host(url);
        let detected_canon = detected_language
            .as_deref()
            .map(canonical_translation_tag)
            .filter(|s| !s.is_empty() && s != "und");
        let declared_canon = declared_language
            .as_deref()
            .map(canonical_translation_tag)
            .filter(|s| !s.is_empty() && s != "und");

        let (tab_state, decision, pending_retranslate, tab_window, is_active_in_window) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let is_private = state.model.private_tabs.contains(&tab_id);
            let private_never_site = is_private
                && site_origin
                    .as_deref()
                    .is_some_and(|orig| state.private_never_translate_sites.contains(orig));
            let already_offered_host = host
                .as_deref()
                .is_some_and(|h| state.translation_offered_hosts.contains(h));

            let decision = evaluate_offer(
                &state.model.translation,
                url,
                detected_canon.as_deref(),
                already_offered_host,
                private_never_site,
            );

            let pending = state.translation_pending_retranslate.remove(&tab_id);
            let supported = detected_canon.as_deref().is_some_and(is_supported_language);
            let source_lang = detected_canon.clone().filter(|l| is_supported_language(l));
            let exclude: Vec<&str> = source_lang.iter().map(String::as_str).collect();
            let default_target = state.model.translation.top_preferred_target_language(&exclude);

            let tab_snap = {
                let entry = state.model.tab_translations.entry(tab_id).or_default();
                entry.declared_language = declared_canon;
                entry.detected_language = detected_canon;
                entry.is_detected_supported = supported;
                if entry.source_language.is_none() || !entry.is_translated() {
                    entry.source_language = source_lang;
                }
                if entry.target_language.is_none() {
                    entry.target_language = default_target;
                }
                entry.site_origin = site_origin;
                entry.offered = match &decision {
                    TranslationOfferDecision::HideButton => entry.is_translated(),
                    TranslationOfferDecision::ShowButtonOnly
                    | TranslationOfferDecision::AutoPopup
                    | TranslationOfferDecision::AutoTranslate { .. } => true,
                };
                entry.clone()
            };

            let tab_window = state.model.tab_windows.get(&tab_id).copied();
            let is_active_in_window = match tab_window {
                Some(win_id) => state
                    .model
                    .windows
                    .iter()
                    .find(|w| w.id == win_id)
                    .is_some_and(|w| w.active_tab == Some(tab_id)),
                None => state.model.active_tab == Some(tab_id),
            };

            if matches!(decision, TranslationOfferDecision::AutoPopup)
                && is_active_in_window
                && let Some(h) = host
            {
                state.translation_offered_hosts.insert(h);
            }

            (tab_snap, decision, pending, tab_window, is_active_in_window)
        };

        self.bus.publish(Event::TabTranslationChanged {
            tab_id,
            state: Some(tab_state),
        });

        // Re-translation requested after switching target language on an already-translated page takes priority.
        if let Some((_, source, target)) = pending_retranslate {
            let _ = self.translate_tab_internal(tab_id, source, target, false);
            return;
        }

        match decision {
            TranslationOfferDecision::AutoTranslate {
                source_language,
                target_language,
            } => {
                let _ = self.translate_tab_internal(tab_id, source_language, target_language, false);
            }
            TranslationOfferDecision::AutoPopup if is_active_in_window => {
                self.bus.publish(Event::ViewRequested {
                    window: tab_window,
                    request: ViewRequest::TranslationPanelOpen {
                        tab_id,
                        auto_opened: true,
                    },
                });
            }
            _ => {}
        }
    }

    /// Called by `UI/Freya`'s Hub adapter whenever `Hub::ViewState` updates translation fields for `tab_id`.
    pub fn on_view_translation_state_changed(
        &self,
        tab_id: TabId,
        is_translated: bool,
        hub_offered: bool,
        targets: Vec<TranslationTargetInfo>,
        target_language: Option<String>,
        prefers_higher_quality: bool,
    ) {
        let mut persist_profile = false;
        let (tab_changed, tr_changed, settings_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let translations_enabled = state.model.translation.enabled;
            let tab_url = state
                .model
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| t.url.clone())
                .unwrap_or_default();

            let mut global_changed = false;
            if state.model.translation.prefer_higher_quality != prefers_higher_quality {
                state.model.translation.prefer_higher_quality = prefers_higher_quality;
                state.model.settings.translations_prefer_higher_quality = prefers_higher_quality;
                global_changed = true;
            }
            if is_translated && !state.model.translation.has_ever_translated {
                state.model.translation.has_ever_translated = true;
                state.model.settings.translations_has_ever_translated = true;
                global_changed = true;
                persist_profile = true;
            }

            let higher_quality_available = targets.iter().any(|t| t.higher_quality_available);
            let entry = state.model.tab_translations.entry(tab_id).or_default();
            let before = entry.clone();

            if entry.site_origin.is_none() {
                entry.site_origin = translatable_site_origin(&tab_url);
            }
            entry.targets = targets;
            entry.higher_quality_available = higher_quality_available;

            if is_translated {
                entry.status = PageTranslationStatus::Translated;
                if let Some(target) = target_language {
                    let canon = canonical_translation_tag(&target);
                    if !canon.is_empty() {
                        entry.active_target_language = Some(canon.clone());
                        entry.target_language = Some(canon);
                    }
                }
                if entry.active_source_language.is_none() {
                    entry.active_source_language = entry
                        .source_language
                        .clone()
                        .or_else(|| entry.detected_language.clone());
                }
                entry.offered = true;
            } else {
                if matches!(entry.status, PageTranslationStatus::Translated) {
                    entry.status = PageTranslationStatus::Idle;
                    entry.active_source_language = None;
                    entry.active_target_language = None;
                }
                if hub_offered && translations_enabled {
                    entry.offered = true;
                }
            }

            let tab_out = if *entry != before { Some(entry.clone()) } else { None };
            let tr_out = global_changed.then(|| state.model.translation.clone());
            let settings_out = global_changed.then(|| state.model.settings.clone());
            (tab_out, tr_out, settings_out)
        };

        if persist_profile {
            self.persist_translation_profile();
        }
        if let Some(tr_state) = tr_changed {
            self.bus.publish(Event::TranslationChanged { state: tr_state });
        }
        if let Some(settings) = settings_changed {
            self.bus.publish(Event::BrowserSettingsChanged { settings });
        }
        if let Some(tab_state) = tab_changed {
            self.bus.publish(Event::TabTranslationChanged {
                tab_id,
                state: Some(tab_state),
            });
        }
    }

    /// Called by the Hub translation worker when an offline model pack download starts.
    pub fn on_language_download_started(&self, language: &str) {
        let tag = canonical_translation_tag(language);
        if tag.is_empty() || tag == "en" {
            return;
        }
        let tr_state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if !state
                .model
                .translation
                .downloading_languages
                .iter()
                .any(|l| is_same_language(l, &tag))
            {
                state.model.translation.downloading_languages.push(tag.clone());
            }
            state.model.translation.failed_downloads.remove(&tag);
            state.model.translation.clone()
        };
        self.bus.publish(Event::TranslationChanged { state: tr_state });
    }

    /// Called by the Hub translation worker when an offline model pack download completes or fails.
    pub fn on_language_download_finished(&self, language: &str, result: Result<(), String>) {
        let tag = canonical_translation_tag(language);
        if tag.is_empty() {
            return;
        }
        let installed = self.translator_backend().installed_languages();
        let (tr_state, updated_tabs) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .translation
                .downloading_languages
                .retain(|l| !is_same_language(l, &tag));
            state.model.translation.installed_languages = installed;

            let mut changed_tabs = Vec::new();
            match result {
                Ok(()) => {
                    state.model.translation.failed_downloads.remove(&tag);
                }
                Err(err) => {
                    state
                        .model
                        .translation
                        .failed_downloads
                        .insert(tag.clone(), err.clone());
                    for (&tid, tab_state) in &mut state.model.tab_translations {
                        if matches!(
                            &tab_state.status,
                            PageTranslationStatus::DownloadingModel { language } if is_same_language(language, &tag)
                        ) {
                            tab_state.status = PageTranslationStatus::Error(err.clone());
                            changed_tabs.push((tid, tab_state.clone()));
                        }
                    }
                }
            }
            (state.model.translation.clone(), changed_tabs)
        };
        self.bus.publish(Event::TranslationChanged { state: tr_state });
        for (tab_id, tab_state) in updated_tabs {
            self.bus.publish(Event::TabTranslationChanged {
                tab_id,
                state: Some(tab_state),
            });
        }
    }

    /// Updates core's tracked page IME composition state so keymaps (e.g. Vim mode) stay out of the way
    /// while a CJK/dead-key IME is composing preedit text inside the web page.
    pub fn set_ime_composition(
        &self,
        tab_id: Option<TabId>,
        preedit_text: String,
        preedit_cursor: Option<(usize, usize)>,
    ) {
        let next = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match tab_id {
                Some(tid) if !preedit_text.is_empty() => {
                    state.model.ime.set_preedit(tid, preedit_text, preedit_cursor);
                }
                _ => {
                    state.model.ime.clear();
                }
            }
            state.model.ime.clone()
        };
        self.bus.publish(Event::ImeCompositionChanged { state: next });
    }

    /// Returns a snapshot of the current page IME composition state.
    pub fn ime_composition(&self) -> ImeCompositionState {
        self.state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .model
            .ime
            .clone()
    }

    /// Records whether an assistive technology / screen reader is currently active on AccessKit / AT-SPI.
    pub fn set_screen_reader_active(&self, active: bool) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.screen_reader_active == active {
                false
            } else {
                state.model.screen_reader_active = active;
                true
            }
        };
        if changed {
            self.bus.publish(Event::ScreenReaderActiveChanged { active });
        }
    }

    fn resolve_translation_tab(&self, window: Option<WindowId>, explicit: Option<TabId>) -> Option<TabId> {
        if let Some(tid) = explicit {
            return Some(tid);
        }
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(win_id) = window
            && let Some(win) = state.model.windows.iter().find(|w| w.id == win_id)
            && let Some(active) = win.active_tab
        {
            return Some(active);
        }
        state.model.active_tab
    }

    fn translate_tab_internal(
        &self,
        tab_id: TabId,
        source_language: String,
        target_language: String,
        record_recent: bool,
    ) -> CommandResult {
        let src = canonical_translation_tag(&source_language);
        let dst = canonical_translation_tag(&target_language);
        if !is_supported_language(&src) {
            return Err(CommandError::InvalidArgument {
                command: "translation.translate".to_string(),
                message: format!("unsupported source language `{source_language}`"),
            });
        }
        if !is_supported_language(&dst) {
            return Err(CommandError::InvalidArgument {
                command: "translation.translate".to_string(),
                message: format!("unsupported target language `{target_language}`"),
            });
        }
        if is_same_language(&src, &dst) {
            return Err(CommandError::InvalidArgument {
                command: "translation.translate".to_string(),
                message: "source and target languages must differ".to_string(),
            });
        }

        let backend = self.translator_backend();
        let installed = backend.installed_languages();
        let mut missing = Vec::new();
        if src != "en" && !installed.iter().any(|l| is_same_language(l, &src)) {
            missing.push(src.clone());
        }
        if dst != "en" && !installed.iter().any(|l| is_same_language(l, &dst)) {
            missing.push(dst.clone());
        }

        let sink = self.current_translation_hub_sink();
        let (tab_state, tr_state, was_already_translated) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if record_recent {
                let recents = &mut state.model.translation.most_recent_target_languages;
                recents.retain(|l| !is_same_language(l, &dst));
                recents.insert(0, dst.clone());
                recents.truncate(MAX_RECENT_TARGET_LANGUAGES);
            }
            for lang in &missing {
                if !state
                    .model
                    .translation
                    .downloading_languages
                    .iter()
                    .any(|l| is_same_language(l, lang))
                {
                    state.model.translation.downloading_languages.push(lang.clone());
                }
                state.model.translation.failed_downloads.remove(lang);
            }

            let tab_url = state
                .model
                .tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| t.url.clone())
                .unwrap_or_default();
            let entry = state.model.tab_translations.entry(tab_id).or_default();
            if entry.site_origin.is_none() {
                entry.site_origin = translatable_site_origin(&tab_url);
            }
            let was_translated = entry.is_translated();
            entry.source_language = Some(src.clone());
            entry.target_language = Some(dst.clone());
            entry.active_source_language = Some(src.clone());
            entry.active_target_language = Some(dst.clone());
            entry.offered = true;
            if let Some(first_missing) = missing.first() {
                entry.status = PageTranslationStatus::DownloadingModel {
                    language: first_missing.clone(),
                };
            } else {
                entry.status = PageTranslationStatus::Translating;
            }
            let origin_copy = entry.site_origin.clone();
            let tab_snap = entry.clone();
            if was_translated {
                state
                    .translation_pending_retranslate
                    .insert(tab_id, (origin_copy, src.clone(), dst.clone()));
            }
            (tab_snap, state.model.translation.clone(), was_translated)
        };

        if record_recent {
            self.persist_translation_profile();
        }
        self.bus.publish(Event::TranslationChanged { state: tr_state });
        self.bus.publish(Event::TabTranslationChanged {
            tab_id,
            state: Some(tab_state),
        });

        if let Some(sink) = sink {
            if !missing.is_empty() {
                sink.download_languages(missing, Some((tab_id, src, dst)));
            } else {
                let _ = was_already_translated;
                sink.translate_to(tab_id, &src, &dst);
            }
        } else {
            // Headless / test / gallery path with no live Hub sink attached: perform download & mark translated directly.
            for lang in &missing {
                let res = backend.download_language(lang);
                self.on_language_download_finished(lang, res.clone());
                if res.is_err() {
                    return Ok(());
                }
            }
            self.on_view_translation_state_changed(tab_id, true, true, Vec::new(), Some(dst), false);
        }

        Ok(())
    }

    fn show_original_internal(&self, tab_id: TabId) {
        let tab_state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.translation_pending_retranslate.remove(&tab_id);
            let entry = state.model.tab_translations.entry(tab_id).or_default();
            entry.status = PageTranslationStatus::Idle;
            entry.active_source_language = None;
            entry.active_target_language = None;
            entry.clone()
        };
        self.bus.publish(Event::TabTranslationChanged {
            tab_id,
            state: Some(tab_state),
        });
        if let Some(sink) = self.current_translation_hub_sink() {
            sink.show_original(tab_id);
        }
    }

    fn checkbox_state_for_tab(&self, tab_id: TabId, lang: &str, origin: Option<&str>) -> CheckboxPageAction {
        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let is_private = state.model.private_tabs.contains(&tab_id);
        let tab_tr = state.model.tab_translations.get(&tab_id);
        let translations_active = tab_tr.is_some_and(TabTranslationState::is_translated);
        let eff_origin = origin.or_else(|| tab_tr.and_then(|t| t.site_origin.as_deref()));
        let never_site = eff_origin.is_some_and(|orig| {
            state.model.translation.should_never_translate_site(orig)
                || (is_private && state.private_never_translate_sites.contains(orig))
        });
        CheckboxPageAction {
            translations_active,
            always_translate_language: state.model.translation.should_always_translate(lang),
            never_translate_language: state.model.translation.should_never_translate_language(lang),
            never_translate_site: never_site,
        }
    }

    fn apply_checkbox_page_action(
        &self,
        window: Option<WindowId>,
        tab_id: TabId,
        source_lang: &str,
        result: CheckboxPageActionResult,
    ) {
        match result {
            CheckboxPageActionResult::NoChange => {}
            CheckboxPageActionResult::RestorePage => {
                self.show_original_internal(tab_id);
                self.bus.publish(Event::ViewRequested {
                    window,
                    request: ViewRequest::TranslationPanelClose,
                });
            }
            CheckboxPageActionResult::TranslatePage => {
                let target = {
                    let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state
                        .model
                        .tab_translations
                        .get(&tab_id)
                        .and_then(|t| t.target_language.clone())
                        .filter(|t| !is_same_language(t, source_lang))
                        .or_else(|| state.model.translation.top_preferred_target_language(&[source_lang]))
                        .unwrap_or_else(|| "en".to_string())
                };
                let _ = self.translate_tab_internal(tab_id, source_lang.to_string(), target, false);
                self.bus.publish(Event::ViewRequested {
                    window,
                    request: ViewRequest::TranslationPanelClose,
                });
            }
            CheckboxPageActionResult::ClosePanel => {
                self.bus.publish(Event::ViewRequested {
                    window,
                    request: ViewRequest::TranslationPanelClose,
                });
            }
        }
    }

    /// Executes any [`TranslationAction`] command.
    pub(super) fn handle_translation_action(
        &self,
        window: Option<WindowId>,
        action: TranslationAction,
    ) -> CommandResult {
        match action {
            TranslationAction::PanelOpen { tab_id } => {
                let Some(tid) = self.resolve_translation_tab(window, tab_id) else {
                    return Err(CommandError::TargetNotFound {
                        command: "translation.panel.open".to_string(),
                        target: "active tab".to_string(),
                    });
                };
                // Ensure TabTranslationState has site_origin and sensible default target language.
                let updated = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let tab_url = state
                        .model
                        .tabs
                        .iter()
                        .find(|t| t.id == tid)
                        .map(|t| t.url.clone())
                        .unwrap_or_default();
                    let preferred_target = {
                        let existing_src = state
                            .model
                            .tab_translations
                            .get(&tid)
                            .and_then(|t| t.source_language.clone().or_else(|| t.detected_language.clone()));
                        let exclude: Vec<&str> = existing_src.iter().map(String::as_str).collect();
                        state.model.translation.top_preferred_target_language(&exclude)
                    };
                    let entry = state.model.tab_translations.entry(tid).or_default();
                    if entry.site_origin.is_none() {
                        entry.site_origin = translatable_site_origin(&tab_url);
                    }
                    if entry.target_language.is_none() {
                        entry.target_language = preferred_target;
                    }
                    entry.clone()
                };
                self.bus.publish(Event::TabTranslationChanged {
                    tab_id: tid,
                    state: Some(updated),
                });
                self.bus.publish(Event::ViewRequested {
                    window,
                    request: ViewRequest::TranslationPanelOpen {
                        tab_id: tid,
                        auto_opened: false,
                    },
                });
                Ok(())
            }
            TranslationAction::PanelClose => {
                self.bus.publish(Event::ViewRequested {
                    window,
                    request: ViewRequest::TranslationPanelClose,
                });
                Ok(())
            }
            TranslationAction::Translate {
                tab_id,
                source_language,
                target_language,
            } => {
                let Some(tid) = self.resolve_translation_tab(window, tab_id) else {
                    return Err(CommandError::TargetNotFound {
                        command: "translation.translate".to_string(),
                        target: "active tab".to_string(),
                    });
                };
                self.translate_tab_internal(tid, source_language, target_language, true)
            }
            TranslationAction::ShowOriginal { tab_id } => {
                let Some(tid) = self.resolve_translation_tab(window, tab_id) else {
                    return Err(CommandError::TargetNotFound {
                        command: "translation.show_original".to_string(),
                        target: "active tab".to_string(),
                    });
                };
                self.show_original_internal(tid);
                Ok(())
            }
            TranslationAction::ToggleAlwaysLanguage {
                language,
                tab_id,
                from_settings,
            } => {
                let tag = canonical_translation_tag(&language);
                if !is_supported_language(&tag) {
                    return Err(CommandError::InvalidArgument {
                        command: "translation.always_translate_language".to_string(),
                        message: format!("unsupported language `{language}`"),
                    });
                }
                let resolved_tab = if from_settings {
                    None
                } else {
                    self.resolve_translation_tab(window, tab_id)
                };
                let page_action = resolved_tab.map(|tid| {
                    self.checkbox_state_for_tab(tid, &tag, None)
                        .on_always_translate_language()
                });

                let tr_state = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let list = &mut state.model.translation.always_translate_languages;
                    if let Some(pos) = list.iter().position(|l| is_same_language(l, &tag)) {
                        list.remove(pos);
                    } else {
                        list.push(tag.clone());
                        state
                            .model
                            .translation
                            .never_translate_languages
                            .retain(|l| !is_same_language(l, &tag));
                    }
                    state.model.translation.clone()
                };
                self.persist_translation_profile();
                self.bus.publish(Event::TranslationChanged { state: tr_state });

                if let (Some(tid), Some(action)) = (resolved_tab, page_action) {
                    self.apply_checkbox_page_action(window, tid, &tag, action);
                }
                Ok(())
            }
            TranslationAction::ToggleNeverLanguage {
                language,
                tab_id,
                from_settings,
            } => {
                let tag = canonical_translation_tag(&language);
                if !is_supported_language(&tag) {
                    return Err(CommandError::InvalidArgument {
                        command: "translation.never_translate_language".to_string(),
                        message: format!("unsupported language `{language}`"),
                    });
                }
                let resolved_tab = if from_settings {
                    None
                } else {
                    self.resolve_translation_tab(window, tab_id)
                };
                let page_action = resolved_tab.map(|tid| {
                    self.checkbox_state_for_tab(tid, &tag, None)
                        .on_never_translate_language()
                });

                let tr_state = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let list = &mut state.model.translation.never_translate_languages;
                    if let Some(pos) = list.iter().position(|l| is_same_language(l, &tag)) {
                        list.remove(pos);
                    } else {
                        list.push(tag.clone());
                        state
                            .model
                            .translation
                            .always_translate_languages
                            .retain(|l| !is_same_language(l, &tag));
                    }
                    state.model.translation.clone()
                };
                self.persist_translation_profile();
                self.bus.publish(Event::TranslationChanged { state: tr_state });

                if let (Some(tid), Some(action)) = (resolved_tab, page_action) {
                    self.apply_checkbox_page_action(window, tid, &tag, action);
                }
                Ok(())
            }
            TranslationAction::ToggleNeverSite {
                origin,
                tab_id,
                from_settings,
            } => {
                let normalized = translatable_site_origin(&origin).unwrap_or_else(|| origin.trim().to_string());
                if normalized.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "translation.never_translate_site".to_string(),
                        message: "origin must not be empty".to_string(),
                    });
                }
                let resolved_tab = if from_settings {
                    None
                } else {
                    self.resolve_translation_tab(window, tab_id)
                };
                let (source_lang, page_action, is_private) = if let Some(tid) = resolved_tab {
                    let (src, priv_tab) = {
                        let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        let src = state
                            .model
                            .tab_translations
                            .get(&tid)
                            .and_then(|t| t.source_language.clone().or_else(|| t.detected_language.clone()))
                            .unwrap_or_default();
                        (src, state.model.private_tabs.contains(&tid))
                    };
                    let act = self
                        .checkbox_state_for_tab(tid, &src, Some(&normalized))
                        .on_never_translate_site();
                    (src, Some(act), priv_tab)
                } else {
                    (String::new(), None, false)
                };

                let (tr_state, should_persist) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    if is_private {
                        // Never write private browsing site origins to disk.
                        if !state.private_never_translate_sites.remove(&normalized) {
                            state.private_never_translate_sites.insert(normalized.clone());
                        }
                        (state.model.translation.clone(), false)
                    } else {
                        let list = &mut state.model.translation.never_translate_sites;
                        if let Some(pos) = list.iter().position(|s| s.eq_ignore_ascii_case(&normalized)) {
                            list.remove(pos);
                        } else {
                            list.push(normalized.clone());
                        }
                        (state.model.translation.clone(), true)
                    }
                };
                if should_persist {
                    self.persist_translation_profile();
                }
                self.bus.publish(Event::TranslationChanged { state: tr_state });

                if let (Some(tid), Some(action)) = (resolved_tab, page_action) {
                    self.apply_checkbox_page_action(window, tid, &source_lang, action);
                }
                Ok(())
            }
            TranslationAction::SetAutomaticallyPopup { enabled } => {
                let (tr_state, settings) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.translation.automatically_popup = enabled;
                    state.model.settings.translations_automatically_popup = enabled;
                    (state.model.translation.clone(), state.model.settings.clone())
                };
                self.bus.publish(Event::TranslationChanged { state: tr_state });
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                Ok(())
            }
            TranslationAction::SetEnabled { enabled } => {
                let (tr_state, settings, hidden_tabs) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.translation.enabled = enabled;
                    state.model.settings.translations_enabled = enabled;
                    let mut updated_tabs = Vec::new();
                    if !enabled {
                        for (&tid, tab_tr) in &mut state.model.tab_translations {
                            if !tab_tr.is_translated() && tab_tr.offered {
                                tab_tr.offered = false;
                                updated_tabs.push((tid, tab_tr.clone()));
                            }
                        }
                    }
                    (
                        state.model.translation.clone(),
                        state.model.settings.clone(),
                        updated_tabs,
                    )
                };
                self.bus.publish(Event::TranslationChanged { state: tr_state });
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                for (tab_id, tab_state) in hidden_tabs {
                    self.bus.publish(Event::TabTranslationChanged {
                        tab_id,
                        state: Some(tab_state),
                    });
                }
                if !enabled {
                    self.bus.publish(Event::ViewRequested {
                        window,
                        request: ViewRequest::TranslationPanelClose,
                    });
                }
                Ok(())
            }
            TranslationAction::SetPreferHigherQuality { prefer, tab_id } => {
                let resolved_tab = self.resolve_translation_tab(window, tab_id);
                let (tr_state, settings) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.translation.prefer_higher_quality = prefer;
                    state.model.settings.translations_prefer_higher_quality = prefer;
                    (state.model.translation.clone(), state.model.settings.clone())
                };
                self.bus.publish(Event::TranslationChanged { state: tr_state });
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                if let Some(sink) = self.current_translation_hub_sink() {
                    sink.prefer_higher_quality(resolved_tab, prefer);
                }
                Ok(())
            }
            TranslationAction::DownloadLanguage { language } => {
                let tag = canonical_translation_tag(&language);
                if !is_supported_language(&tag) {
                    return Err(CommandError::InvalidArgument {
                        command: "translation.download_language".to_string(),
                        message: format!("unsupported language `{language}`"),
                    });
                }
                if tag == "en" {
                    return Ok(());
                }
                self.on_language_download_started(&tag);
                if let Some(sink) = self.current_translation_hub_sink() {
                    sink.download_languages(vec![tag], None);
                } else {
                    let res = self.translator_backend().download_language(&tag);
                    self.on_language_download_finished(&tag, res);
                }
                Ok(())
            }
            TranslationAction::DownloadAllLanguages => {
                let installed = self.translator_backend().installed_languages();
                let to_download: Vec<String> = SUPPORTED_LANGUAGES
                    .iter()
                    .filter(|l| l.tag != "en" && !installed.iter().any(|i| is_same_language(i, l.tag)))
                    .map(|l| l.tag.to_string())
                    .collect();
                if to_download.is_empty() {
                    return Ok(());
                }
                for lang in &to_download {
                    self.on_language_download_started(lang);
                }
                if let Some(sink) = self.current_translation_hub_sink() {
                    sink.download_languages(to_download, None);
                } else {
                    let backend = self.translator_backend();
                    for lang in &to_download {
                        let res = backend.download_language(lang);
                        self.on_language_download_finished(lang, res);
                    }
                }
                Ok(())
            }
            TranslationAction::RemoveLanguage { language } => {
                let tag = canonical_translation_tag(&language);
                let backend = self.translator_backend();
                backend.remove_language(&tag).map_err(CommandError::Failed)?;
                let installed = backend.installed_languages();
                let tr_state = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.translation.installed_languages = installed;
                    state.model.translation.failed_downloads.remove(&tag);
                    state.model.translation.clone()
                };
                self.bus.publish(Event::TranslationChanged { state: tr_state });
                if let Some(sink) = self.current_translation_hub_sink() {
                    sink.notify_languages_changed();
                }
                Ok(())
            }
            TranslationAction::RemoveAllLanguages => {
                let backend = self.translator_backend();
                for lang in backend.installed_languages() {
                    let _ = backend.remove_language(&lang);
                }
                let installed = backend.installed_languages();
                let tr_state = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.translation.installed_languages = installed;
                    state.model.translation.failed_downloads.clear();
                    state.model.translation.clone()
                };
                self.bus.publish(Event::TranslationChanged { state: tr_state });
                if let Some(sink) = self.current_translation_hub_sink() {
                    sink.notify_languages_changed();
                }
                Ok(())
            }
            TranslationAction::SetPreferredLanguages { languages } => {
                let mut normalized: Vec<String> = Vec::new();
                for raw in languages {
                    let tag = normalize_lang_tag(&raw);
                    if !tag.is_empty() && !normalized.iter().any(|existing| existing.eq_ignore_ascii_case(&tag)) {
                        normalized.push(tag);
                    }
                }
                if normalized.is_empty() {
                    normalized.push("en".to_string());
                }
                let (tr_state, settings) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.translation.preferred_languages = normalized.clone();
                    state.model.settings.preferred_languages = normalized.clone();
                    (state.model.translation.clone(), state.model.settings.clone())
                };
                self.persist_translation_profile();
                self.bus.publish(Event::TranslationChanged { state: tr_state });
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                if let Some(sink) = self.current_translation_hub_sink() {
                    sink.push_preferred_languages(&normalized);
                }
                Ok(())
            }
            TranslationAction::OpenSettings => {
                self.bus.publish(Event::ViewRequested {
                    window,
                    request: ViewRequest::SettingsOpen {
                        group: Some(SettingsGroupId::General),
                    },
                });
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::translation::StubTranslatorBackend;

    #[test]
    fn foreign_page_auto_pops_once_per_host_and_translates() {
        let backend = StubBackend::new();
        // Off by default; this checks the rules with it turned on.
        backend
            .invoke(Command::Translation(
                crate::translation::TranslationAction::SetAutomaticallyPopup { enabled: true },
            ))
            .unwrap();
        let tab_id = backend.model().active_tab.unwrap();
        let sub = backend.subscribe();

        backend.on_page_language_detected(
            tab_id,
            "https://bonjour.example/article",
            Some("fr".to_string()),
            Some("fr".to_string()),
        );

        let mut saw_auto_popup = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::TranslationPanelOpen { auto_opened: true, .. },
                    ..
                }
            ) {
                saw_auto_popup = true;
            }
        }
        assert!(saw_auto_popup, "first foreign host visit must auto-open panel");
        let tab_tr = backend.model().tab_translations.get(&tab_id).cloned().unwrap();
        assert!(tab_tr.offered);
        assert_eq!(tab_tr.detected_language.as_deref(), Some("fr"));
        assert_eq!(tab_tr.target_language.as_deref(), Some("en"));

        // Second page on same host must NOT auto-popup again.
        backend.on_page_language_detected(
            tab_id,
            "https://bonjour.example/second",
            Some("fr".to_string()),
            Some("fr".to_string()),
        );
        let mut saw_second_popup = false;
        while let Ok(ev) = sub.try_recv() {
            if matches!(
                ev,
                Event::ViewRequested {
                    request: ViewRequest::TranslationPanelOpen { auto_opened: true, .. },
                    ..
                }
            ) {
                saw_second_popup = true;
            }
        }
        assert!(!saw_second_popup, "same host must not auto-popup twice in a session");

        // Translating installs model (stub) and marks tab translated + records has_ever_translated.
        backend
            .invoke(Command::Translation(TranslationAction::Translate {
                tab_id: Some(tab_id),
                source_language: "fr".to_string(),
                target_language: "en".to_string(),
            }))
            .unwrap();
        let model = backend.model();
        assert!(model.translation.has_ever_translated);
        assert!(model.translation.is_language_installed("fr"));
        assert!(model.tab_translations.get(&tab_id).unwrap().is_translated());

        // Show original returns to Idle.
        backend
            .invoke(Command::Translation(TranslationAction::ShowOriginal {
                tab_id: Some(tab_id),
            }))
            .unwrap();
        assert!(!backend.model().tab_translations.get(&tab_id).unwrap().is_translated());
    }

    #[test]
    fn checkbox_actions_and_private_site_isolation() {
        let tmp = std::env::temp_dir().join(format!("zendia-tr-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let backend = StubBackend::new();
        backend.attach_translator_backend(
            Arc::new(StubTranslatorBackend::with_installed(&["fr"])),
            Some(tmp.clone()),
        );
        let tab_id = backend.model().active_tab.unwrap();

        backend.on_page_language_detected(
            tab_id,
            "https://paris.example/",
            Some("fr".to_string()),
            Some("fr".to_string()),
        );

        // Toggle "Always translate French" on untranslated page -> translates immediately!
        backend
            .invoke(Command::Translation(TranslationAction::ToggleAlwaysLanguage {
                language: "fr".to_string(),
                tab_id: Some(tab_id),
                from_settings: false,
            }))
            .unwrap();
        assert!(backend.model().translation.should_always_translate("fr"));
        assert!(backend.model().tab_translations.get(&tab_id).unwrap().is_translated());

        // Toggle "Never translate this site" while translated -> restores page and records origin on disk!
        backend
            .invoke(Command::Translation(TranslationAction::ToggleNeverSite {
                origin: "https://paris.example".to_string(),
                tab_id: Some(tab_id),
                from_settings: false,
            }))
            .unwrap();
        assert!(!backend.model().tab_translations.get(&tab_id).unwrap().is_translated());
        assert!(
            backend
                .model()
                .translation
                .should_never_translate_site("https://paris.example")
        );

        // Private tab must NEVER persist site origins to translations.json.
        {
            let mut st = backend.state.lock().unwrap();
            st.model.private_tabs.insert(tab_id);
        }
        backend
            .invoke(Command::Translation(TranslationAction::ToggleNeverSite {
                origin: "https://secret-private.example".to_string(),
                tab_id: Some(tab_id),
                from_settings: false,
            }))
            .unwrap();
        let persisted = load_profile_data(&tmp);
        assert!(
            !persisted
                .never_translate_sites
                .iter()
                .any(|s| s.contains("secret-private.example")),
            "private site origin must never be persisted to translations.json"
        );
        backend.clear_private_translation_state();
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ime_and_screen_reader_events_apply_to_model() {
        let backend = StubBackend::new();
        let mut model = backend.model();
        let sub = backend.subscribe();
        let tab_id = model.active_tab.unwrap();

        backend.set_ime_composition(Some(tab_id), "にほん".to_string(), Some((0, 9)));
        backend.set_screen_reader_active(true);

        while let Ok(ev) = sub.try_recv() {
            model.apply_event(&ev);
        }
        assert!(model.ime.is_composing);
        assert_eq!(model.ime.preedit_text, "にほん");
        assert!(model.screen_reader_active);
    }
}
