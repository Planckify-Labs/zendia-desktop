/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers and Hub bridge helpers for Hunspell spell checking, language toggles, and personal dictionary.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::spellcheck::{SpellCheckBackend, SpellCheckState, SpellingErrorSpan, normalize_language_code};
use std::sync::Arc;

impl StubBackend {
    /// Installs the spell-checking backend (typically [`crate::spellcheck::HunspellBackend`]) and syncs core state.
    pub fn attach_spell_check_backend(&self, backend: Arc<dyn SpellCheckBackend>) {
        *self
            .spellcheck_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = backend;
        self.sync_spellcheck_state_from_backend(true);
    }

    /// Returns the currently attached spell-check backend.
    pub fn spell_check_backend(&self) -> Arc<dyn SpellCheckBackend> {
        self.spellcheck_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Synchronizes `model.spellcheck` (and optionally pushes persisted `settings.spellcheck_languages` to the backend).
    pub(super) fn sync_spellcheck_state_from_backend(&self, apply_saved_languages: bool) {
        let backend = self.spell_check_backend();
        let (enabled, saved_langs) = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.model.settings.spellcheck_default != 0,
                state.model.settings.spellcheck_languages.clone(),
            )
        };
        if apply_saved_languages && !saved_langs.is_empty() {
            backend.set_active_languages(saved_langs);
        }
        let snapshot = SpellCheckState {
            enabled,
            engine_available: backend.engine_available(),
            engine_name: backend.engine_name(),
            available_languages: backend.available_languages(),
            active_languages: backend.active_languages(),
            personal_words: backend.personal_words(),
            user_dictionary_dir: backend.user_dictionary_dir().map(|p| p.to_string_lossy().into_owned()),
        };
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.spellcheck = snapshot.clone();
        }
        self.bus.publish(Event::SpellCheckChanged { state: snapshot });
    }

    /// Checks `text` for misspelled words in `document_tag`. Returns empty when spell checking is disabled in Settings.
    pub fn spell_check_text(&self, document_tag: i64, text: &str) -> Vec<SpellingErrorSpan> {
        let enabled = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.settings.spellcheck_default != 0
        };
        if !enabled {
            return Vec::new();
        }
        self.spell_check_backend().check_text(document_tag, text)
    }

    /// Suggests spelling replacements for `word` in `document_tag`.
    pub fn spell_check_guesses(&self, document_tag: i64, word: &str) -> Vec<String> {
        let enabled = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.settings.spellcheck_default != 0
        };
        if !enabled {
            return Vec::new();
        }
        self.spell_check_backend().guesses(document_tag, word)
    }

    /// Ignores `word` for the lifetime of `document_tag`.
    pub fn spell_check_ignore(&self, document_tag: i64, word: &str) {
        self.spell_check_backend().ignore_word(document_tag, word);
    }

    /// Adds `word` to the profile's personal dictionary (`persdict.dat`) and publishes [`Event::SpellCheckChanged`].
    pub fn spell_check_learn(&self, word: &str) {
        let trimmed = word.trim();
        if trimmed.is_empty() {
            return;
        }
        let backend = self.spell_check_backend();
        backend.learn_word(trimmed);
        self.sync_spellcheck_state_from_backend(false);
    }

    /// Releases per-document ignored words when a page closes.
    pub fn spell_check_close_document(&self, document_tag: i64) {
        self.spell_check_backend().close_document(document_tag);
    }

    pub(super) fn handle_spellcheck_command(&self, command: Command) -> CommandResult {
        match command {
            Command::SpellCheckSetEnabled { enabled } => {
                let (settings, sc_state) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.spellcheck_default = if enabled { 1 } else { 0 };
                    state.model.spellcheck.enabled = enabled;
                    (state.model.settings.clone(), state.model.spellcheck.clone())
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                self.bus.publish(Event::SpellCheckChanged { state: sc_state });
                Ok(())
            }
            Command::SpellCheckToggleLanguage { language, enabled } => {
                let norm = normalize_language_code(&language);
                if norm.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "spellcheck.toggle_language".to_string(),
                        message: "language must not be empty".to_string(),
                    });
                }
                let backend = self.spell_check_backend();
                let mut active = backend.active_languages();
                let currently_on = active.iter().any(|code| code.eq_ignore_ascii_case(&norm));
                let target_on = enabled.unwrap_or(!currently_on);
                if target_on && !currently_on {
                    active.push(norm);
                } else if !target_on && currently_on {
                    active.retain(|code| !code.eq_ignore_ascii_case(&norm));
                }
                backend.set_active_languages(active);
                let effective = backend.active_languages();
                let (settings, sc_state) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.settings.spellcheck_languages = effective.clone();
                    state.model.spellcheck.active_languages = effective;
                    state.model.spellcheck.available_languages = backend.available_languages();
                    (state.model.settings.clone(), state.model.spellcheck.clone())
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                self.bus.publish(Event::SpellCheckChanged { state: sc_state });
                Ok(())
            }
            Command::SpellCheckLearn { word } => {
                let trimmed = word.trim();
                if trimmed.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "spellcheck.learn".to_string(),
                        message: "word must not be empty".to_string(),
                    });
                }
                self.spell_check_learn(trimmed);
                Ok(())
            }
            Command::SpellCheckUnlearn { word } => {
                let trimmed = word.trim();
                if trimmed.is_empty() {
                    return Err(CommandError::InvalidArgument {
                        command: "spellcheck.unlearn".to_string(),
                        message: "word must not be empty".to_string(),
                    });
                }
                self.spell_check_backend().unlearn_word(trimmed);
                self.sync_spellcheck_state_from_backend(false);
                Ok(())
            }
            Command::SpellCheckRefreshDictionaries => {
                self.spell_check_backend().refresh_dictionaries();
                self.sync_spellcheck_state_from_backend(false);
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}
