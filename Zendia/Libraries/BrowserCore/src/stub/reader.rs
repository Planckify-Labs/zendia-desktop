/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub backend handling for Reader View extraction, typography/colour settings, Read Aloud (Narrate) playback,
//! scroll restoration, and Print → "Simplify page".

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::TabId;
use crate::reader::{
    FONT_SIZE_DEFAULT, FONT_SIZE_MAX, FONT_SIZE_MIN, NARRATE_PREV_THRESHOLD_MS, NARRATE_RATE_MAX, NARRATE_RATE_MIN,
    NarratePlaybackState, ReaderAction, ReaderArticle, ReaderColorScheme, ReaderSessionStatus, ReaderTabSession,
    SLIDER_MAX, SLIDER_MIN, render_simplified_print_html, sample_article_english, suggested_simplified_filename,
};
use crate::tts::{TtsBackend, TtsEvent};
use std::sync::Arc;
use std::time::Instant;
use zendia_automation::{AutomationRequest, ReaderExtractedBlock};

const MAX_REMEMBERED_READER_SCROLLS: usize = 128;

struct SpeakJob {
    utterance_id: u64,
    text: String,
    voice: Option<String>,
    lang: Option<String>,
    rate: i32,
}

fn is_reader_candidate_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with("http://") || trimmed.starts_with("https://") || trimmed.starts_with("file://")
}

impl StubBackend {
    /// Installs the platform [`TtsBackend`] and publishes its initial voice list.
    pub fn attach_tts_backend(&self, backend: Arc<dyn TtsBackend>) {
        let voices = backend.list_voices();
        *self.tts_backend.lock().unwrap_or_else(|e| e.into_inner()) = backend;
        self.update_reader_voices(voices);
    }

    /// Stops any active Read Aloud speech immediately (called on browser shutdown).
    pub fn stop_tts(&self) {
        let backend = self.current_tts_backend();
        backend.stop();
    }

    fn current_tts_backend(&self) -> Arc<dyn TtsBackend> {
        Arc::clone(&self.tts_backend.lock().unwrap_or_else(|e| e.into_inner()))
    }

    fn update_reader_voices(&self, voices: Vec<crate::tts::TtsVoice>) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.model.reader_voices == voices {
                false
            } else {
                state.model.reader_voices = voices.clone();
                true
            }
        };
        if changed {
            self.bus.publish(Event::ReaderVoicesChanged { voices });
        }
    }

    /// Seeds a [`ReaderTabSession`] directly on `tab_id` (for gallery fixtures and unit tests).
    pub fn seed_reader_session(&self, tab_id: TabId, session: ReaderTabSession) {
        let available = matches!(session.status, ReaderSessionStatus::Ready);
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.reader_sessions.insert(tab_id, session.clone());
        }
        self.bus.publish(Event::TabReaderSessionChanged {
            tab_id,
            session: Some(session),
        });
        self.feed_tab_reader_state(tab_id, Some(available), Some(true));
    }

    /// Returns whether `tab_id` currently has an open Reader View session.
    pub(super) fn is_reader_active(&self, tab_id: TabId) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.model.reader_sessions.contains_key(&tab_id)
    }

    /// Handles an asynchronous [`TtsEvent`] reported by the platform TTS backend.
    pub fn on_tts_event(&self, event: TtsEvent) {
        match event {
            TtsEvent::VoicesChanged(voices) => self.update_reader_voices(voices),
            TtsEvent::Started { utterance_id } => {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let target = state
                    .model
                    .reader_sessions
                    .iter()
                    .find(|(_, s)| {
                        s.narrate.utterance_id == utterance_id && s.narrate.state == NarratePlaybackState::Speaking
                    })
                    .map(|(tab_id, _)| *tab_id);
                if let Some(tab_id) = target {
                    state.narrate_started_at.insert(tab_id, Instant::now());
                }
            }
            TtsEvent::Finished { utterance_id } => {
                let mut next_speak: Option<SpeakJob> = None;
                let mut published: Option<(TabId, ReaderTabSession)> = None;
                {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let target = state
                        .model
                        .reader_sessions
                        .iter()
                        .find(|(_, s)| {
                            s.narrate.utterance_id == utterance_id && s.narrate.state == NarratePlaybackState::Speaking
                        })
                        .map(|(tab_id, _)| *tab_id);
                    if let Some(tab_id) = target {
                        let reader_settings = state.model.settings.reader.clone();
                        let rate = reader_settings.narrate_rate;
                        let next_uid = state.next_utterance_id.wrapping_add(1).max(1);
                        let mut advanced = false;
                        if let Some(session) = state.model.reader_sessions.get_mut(&tab_id)
                            && let Some(article) = session.article.as_ref()
                        {
                            let next_idx = session.narrate.current_segment.map_or(0, |i| i + 1);
                            if let Some(seg) = article.narrate_segments.get(next_idx) {
                                let voice = reader_settings.voice_for_language(article.lang.as_deref());
                                let voice_opt = (voice != "automatic").then_some(voice);
                                let lang_opt = article.lang.clone();
                                let text = seg.text.clone();
                                session.narrate.current_segment = Some(next_idx);
                                session.narrate.utterance_id = next_uid;
                                session.narrate.error = None;
                                next_speak = Some(SpeakJob {
                                    utterance_id: next_uid,
                                    text,
                                    voice: voice_opt,
                                    lang: lang_opt,
                                    rate,
                                });
                                published = Some((tab_id, session.clone()));
                                advanced = true;
                            } else {
                                session.narrate.state = NarratePlaybackState::Stopped;
                                session.narrate.current_segment = None;
                                session.narrate.utterance_id = 0;
                                published = Some((tab_id, session.clone()));
                            }
                        }
                        if advanced {
                            state.next_utterance_id = next_uid;
                            state.narrate_started_at.insert(tab_id, Instant::now());
                        } else {
                            state.narrate_started_at.remove(&tab_id);
                        }
                    }
                }
                if let Some((tab_id, session)) = published {
                    self.bus.publish(Event::TabReaderSessionChanged {
                        tab_id,
                        session: Some(session),
                    });
                }
                if let Some(job) = next_speak {
                    self.current_tts_backend().speak(
                        job.utterance_id,
                        &job.text,
                        job.voice.as_deref(),
                        job.lang.as_deref(),
                        job.rate,
                    );
                }
            }
            TtsEvent::Error { utterance_id, message } => {
                let published = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let target = state
                        .model
                        .reader_sessions
                        .iter()
                        .find(|(_, s)| s.narrate.utterance_id == utterance_id)
                        .map(|(tab_id, _)| *tab_id);
                    if let Some(tab_id) = target {
                        state.narrate_started_at.remove(&tab_id);
                        state.model.reader_sessions.get_mut(&tab_id).map(|session| {
                            session.narrate.state = NarratePlaybackState::Stopped;
                            session.narrate.utterance_id = 0;
                            session.narrate.error = Some(message);
                            (tab_id, session.clone())
                        })
                    } else {
                        None
                    }
                };
                if let Some((tab_id, session)) = published {
                    self.bus.publish(Event::TabReaderSessionChanged {
                        tab_id,
                        session: Some(session),
                    });
                }
            }
        }
    }

    /// Toggles Reader View on `tab_id` (or the active tab).
    pub(super) fn handle_reader_toggle(&self, tab_id: Option<TabId>) -> CommandResult {
        let target = self.resolve_target_tab(tab_id, "site.reader_mode.toggle")?;
        if self.is_reader_active(target) {
            self.close_reader_for_tab(target, true);
            Ok(())
        } else {
            self.open_reader_for_tab(target)
        }
    }

    pub(super) fn open_reader_for_tab(&self, tab_id: TabId) -> CommandResult {
        if self.is_reader_active(tab_id) {
            return Ok(());
        }
        let tab_info = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .tab(tab_id)
                .map(|t| (t.url.clone(), t.title.clone()))
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: "reader.open".to_string(),
                    target: format!("tab {}", tab_id.0),
                })?
        };

        if let Some(source) = self.current_tab_source() {
            if !is_reader_candidate_url(&tab_info.0) {
                self.show_toast("Reader view is not available on this page".to_string(), None, None);
                return Ok(());
            }
            let loading = ReaderTabSession::loading(tab_id);
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.reader_sessions.insert(tab_id, loading.clone());
            }
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(loading),
            });
            self.feed_tab_reader_state(tab_id, None, Some(true));
            source.run_automation(tab_id, AutomationRequest::ExtractReaderArticle { for_simplify: false })
        } else {
            // Standalone stub (tests / gallery without a live Hub): open with the sample article.
            let mut article = sample_article_english();
            if !tab_info.0.is_empty() && is_reader_candidate_url(&tab_info.0) {
                article.url = tab_info.0.clone();
                article.display_domain = crate::reader::display_domain_for_url(&tab_info.0);
            }
            let saved_scroll = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.is_private || state.model.private_tabs.contains(&tab_id) {
                    0.0
                } else {
                    state.reader_scroll_positions.get(&article.url).copied().unwrap_or(0.0)
                }
            };
            let session = ReaderTabSession::ready(tab_id, article, (0.0, 0.0), saved_scroll);
            self.seed_reader_session(tab_id, session);
            Ok(())
        }
    }

    /// Closes Reader View on `tab_id`, stops Read Aloud if active, saves reader scroll offset (when not private),
    /// and optionally restores the original page's saved scroll offset.
    pub(super) fn close_reader_for_tab(&self, tab_id: TabId, restore_scroll: bool) {
        let (removed, was_speaking) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let removed = state.model.reader_sessions.remove(&tab_id);
            let was_speaking = removed
                .as_ref()
                .is_some_and(|s| s.narrate.state != NarratePlaybackState::Stopped);
            state.narrate_started_at.remove(&tab_id);
            if let Some(ref session) = removed
                && !state.is_private
                && !state.model.private_tabs.contains(&tab_id)
                && let Some(ref article) = session.article
                && session.reader_scroll_y > 0.0
            {
                if state.reader_scroll_positions.len() >= MAX_REMEMBERED_READER_SCROLLS {
                    state.reader_scroll_positions.clear();
                }
                state
                    .reader_scroll_positions
                    .insert(article.url.clone(), session.reader_scroll_y);
            }
            (removed, was_speaking)
        };

        if was_speaking {
            self.current_tts_backend().stop();
        }
        let Some(session) = removed else {
            return;
        };
        self.bus
            .publish(Event::TabReaderSessionChanged { tab_id, session: None });
        if restore_scroll {
            self.feed_tab_reader_state(tab_id, None, Some(false));
            if let Some(source) = self.current_tab_source() {
                let (x, y) = session.original_scroll;
                let _ = source.run_automation(tab_id, AutomationRequest::ReaderRestoreScroll { x, y });
            }
        }
    }

    /// Called by `on_tab_navigated` and `on_tab_closed` to drop any open Reader session and halt speech cleanly.
    pub(super) fn on_tab_reader_cleared(&self, tab_id: TabId) {
        self.close_reader_for_tab(tab_id, false);
    }

    /// Receives an extracted article from `tab_id`'s Automation World (`ExtractReaderArticle`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn on_reader_article_extracted(
        &self,
        tab_id: TabId,
        for_simplify: bool,
        ok: bool,
        url: String,
        title: String,
        byline: Option<String>,
        site_name: Option<String>,
        excerpt: Option<String>,
        dir: Option<String>,
        lang: Option<String>,
        length: usize,
        content_html: String,
        blocks: Vec<ReaderExtractedBlock>,
        scroll_x: f64,
        scroll_y: f64,
        text_plain_doc: bool,
        message: Option<String>,
    ) {
        if for_simplify {
            if !ok {
                self.show_toast(
                    message.unwrap_or_else(|| "Unable to simplify this page for printing.".to_string()),
                    None,
                    None,
                );
                return;
            }
            let article = ReaderArticle::build(
                url,
                title,
                byline,
                site_name,
                excerpt,
                dir,
                lang,
                length,
                content_html,
                blocks,
                text_plain_doc,
            );
            let settings = {
                let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.settings.reader.clone()
            };
            let html = render_simplified_print_html(&article, &settings);
            let suggested_name = suggested_simplified_filename(&article);
            self.request_view(ViewRequest::ReaderSaveSimplified {
                tab_id,
                html,
                suggested_name,
            });
            return;
        }

        // Ignore stale extraction results if the user closed Reader View or navigated away.
        let still_waiting = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.reader_sessions.contains_key(&tab_id)
        };
        if !still_waiting {
            return;
        }

        if ok {
            let article = ReaderArticle::build(
                url,
                title,
                byline,
                site_name,
                excerpt,
                dir,
                lang,
                length,
                content_html,
                blocks,
                text_plain_doc,
            );
            let session = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let saved_scroll = if state.is_private || state.model.private_tabs.contains(&tab_id) {
                    0.0
                } else {
                    state.reader_scroll_positions.get(&article.url).copied().unwrap_or(0.0)
                };
                let session = ReaderTabSession::ready(tab_id, article, (scroll_x, scroll_y), saved_scroll);
                state.model.reader_sessions.insert(tab_id, session.clone());
                session
            };
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(session),
            });
            self.feed_tab_reader_state(tab_id, Some(true), Some(true));
        } else {
            let err = message.unwrap_or_else(|| "Failed to load article from page".to_string());
            let session = ReaderTabSession::error(tab_id, err, (scroll_x, scroll_y));
            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                state.model.reader_sessions.insert(tab_id, session.clone());
            }
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(session),
            });
        }
    }

    fn mutate_reader_settings(&self, mutate: impl FnOnce(&mut crate::reader::ReaderSettings)) -> bool {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let before = state.model.settings.reader.clone();
            mutate(&mut state.model.settings.reader);
            if state.model.settings.reader != before {
                Some(state.model.settings.clone())
            } else {
                None
            }
        };
        if let Some(settings) = updated {
            self.bus.publish(Event::BrowserSettingsChanged { settings });
            true
        } else {
            false
        }
    }

    fn restart_active_narrate_if_speaking(&self) {
        let active_speaking: Option<(TabId, usize)> = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .model
                .reader_sessions
                .iter()
                .find(|(_, s)| s.narrate.state == NarratePlaybackState::Speaking)
                .and_then(|(tab_id, s)| s.narrate.current_segment.map(|idx| (*tab_id, idx)))
        };
        if let Some((tab_id, seg_idx)) = active_speaking {
            self.speak_narrate_segment(tab_id, seg_idx);
        }
    }

    fn stop_other_narrating_tabs(&self, except: TabId) {
        let stopped_sessions: Vec<(TabId, ReaderTabSession)> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut out = Vec::new();
            let others: Vec<TabId> = state
                .model
                .reader_sessions
                .iter()
                .filter(|(id, s)| **id != except && s.narrate.state != NarratePlaybackState::Stopped)
                .map(|(id, _)| *id)
                .collect();
            for other in others {
                state.narrate_started_at.remove(&other);
                if let Some(session) = state.model.reader_sessions.get_mut(&other) {
                    session.narrate.state = NarratePlaybackState::Stopped;
                    session.narrate.current_segment = None;
                    session.narrate.utterance_id = 0;
                    session.narrate.error = None;
                    out.push((other, session.clone()));
                }
            }
            out
        };
        for (tab_id, session) in stopped_sessions {
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(session),
            });
        }
    }

    fn speak_narrate_segment(&self, tab_id: TabId, seg_idx: usize) {
        self.stop_other_narrating_tabs(tab_id);
        let prepared: Option<(ReaderTabSession, SpeakJob)> = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let reader_settings = state.model.settings.reader.clone();
            let rate = reader_settings.narrate_rate;
            let next_uid = state.next_utterance_id.wrapping_add(1).max(1);
            let mut result = None;
            if let Some(session) = state.model.reader_sessions.get_mut(&tab_id)
                && let Some(article) = session.article.as_ref()
                && !article.narrate_segments.is_empty()
            {
                let clamped = seg_idx.min(article.narrate_segments.len() - 1);
                let text = article.narrate_segments[clamped].text.clone();
                let voice = reader_settings.voice_for_language(article.lang.as_deref());
                let voice_opt = (voice != "automatic").then_some(voice);
                let lang_opt = article.lang.clone();
                session.narrate.state = NarratePlaybackState::Speaking;
                session.narrate.current_segment = Some(clamped);
                session.narrate.utterance_id = next_uid;
                session.narrate.error = None;
                result = Some((
                    session.clone(),
                    SpeakJob {
                        utterance_id: next_uid,
                        text,
                        voice: voice_opt,
                        lang: lang_opt,
                        rate,
                    },
                ));
            }
            if result.is_some() {
                state.next_utterance_id = next_uid;
                state.narrate_started_at.insert(tab_id, Instant::now());
            }
            result
        };

        if let Some((session, job)) = prepared {
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(session),
            });
            self.current_tts_backend().speak(
                job.utterance_id,
                &job.text,
                job.voice.as_deref(),
                job.lang.as_deref(),
                job.rate,
            );
        }
    }

    fn handle_narrate_play(&self, tab_id: TabId) {
        enum Action {
            Resume(Box<ReaderTabSession>),
            Speak(usize),
            None,
        }
        let action = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(session) = state.model.reader_sessions.get_mut(&tab_id)
                && let Some(article) = session.article.as_ref()
                && !article.narrate_segments.is_empty()
            {
                match session.narrate.state {
                    NarratePlaybackState::Speaking => Action::None,
                    NarratePlaybackState::Paused if session.narrate.utterance_id != 0 => {
                        session.narrate.state = NarratePlaybackState::Speaking;
                        session.narrate.error = None;
                        let snap = Box::new(session.clone());
                        state.narrate_started_at.insert(tab_id, Instant::now());
                        Action::Resume(snap)
                    }
                    NarratePlaybackState::Paused | NarratePlaybackState::Stopped => {
                        let start = session
                            .narrate
                            .current_segment
                            .unwrap_or(0)
                            .min(article.narrate_segments.len() - 1);
                        Action::Speak(start)
                    }
                }
            } else {
                Action::None
            }
        };

        match action {
            Action::Resume(session) => {
                self.bus.publish(Event::TabReaderSessionChanged {
                    tab_id,
                    session: Some(*session),
                });
                self.current_tts_backend().resume();
            }
            Action::Speak(idx) => self.speak_narrate_segment(tab_id, idx),
            Action::None => {}
        }
    }

    fn handle_narrate_pause(&self, tab_id: TabId) {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.reader_sessions.get_mut(&tab_id).and_then(|session| {
                if session.narrate.state == NarratePlaybackState::Speaking {
                    session.narrate.state = NarratePlaybackState::Paused;
                    Some(session.clone())
                } else {
                    None
                }
            })
        };
        if let Some(session) = updated {
            self.current_tts_backend().pause();
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(session),
            });
        }
    }

    fn handle_narrate_stop(&self, tab_id: TabId) {
        let (updated, had_playback) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.narrate_started_at.remove(&tab_id);
            if let Some(session) = state.model.reader_sessions.get_mut(&tab_id) {
                let had = session.narrate.state != NarratePlaybackState::Stopped
                    || session.narrate.current_segment.is_some()
                    || session.narrate.error.is_some();
                session.narrate.state = NarratePlaybackState::Stopped;
                session.narrate.current_segment = None;
                session.narrate.utterance_id = 0;
                session.narrate.error = None;
                (had.then(|| session.clone()), had)
            } else {
                (None, false)
            }
        };
        if had_playback {
            self.current_tts_backend().stop();
        }
        if let Some(session) = updated {
            self.bus.publish(Event::TabReaderSessionChanged {
                tab_id,
                session: Some(session),
            });
        }
    }

    fn handle_narrate_step(&self, tab_id: TabId, forward: bool) {
        enum StepAction {
            Speak(usize),
            UpdatePaused(Box<ReaderTabSession>),
            Stop,
            None,
        }
        let action = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let elapsed_ms = state
                .narrate_started_at
                .get(&tab_id)
                .map_or(0, |t| t.elapsed().as_millis());
            if let Some(session) = state.model.reader_sessions.get_mut(&tab_id)
                && let Some(article) = session.article.as_ref()
                && !article.narrate_segments.is_empty()
            {
                let total = article.narrate_segments.len();
                let current = session.narrate.current_segment.unwrap_or(0).min(total - 1);
                let next_idx = if forward {
                    if current + 1 < total { Some(current + 1) } else { None }
                } else if session.narrate.state == NarratePlaybackState::Speaking
                    && elapsed_ms >= u128::from(NARRATE_PREV_THRESHOLD_MS)
                {
                    // Firefox Narrator.sys.mjs: after 2000ms into a paragraph, Back restarts the current paragraph.
                    Some(current)
                } else {
                    Some(current.saturating_sub(1))
                };

                match (session.narrate.state, next_idx) {
                    (NarratePlaybackState::Speaking, Some(idx)) => StepAction::Speak(idx),
                    (NarratePlaybackState::Speaking, None) => StepAction::Stop,
                    (NarratePlaybackState::Paused, Some(idx)) => {
                        session.narrate.current_segment = Some(idx);
                        // Force a fresh speak() on resume since the underlying TTS paused a different paragraph.
                        session.narrate.utterance_id = 0;
                        StepAction::UpdatePaused(Box::new(session.clone()))
                    }
                    (NarratePlaybackState::Stopped, Some(idx)) => StepAction::Speak(idx),
                    _ => StepAction::None,
                }
            } else {
                StepAction::None
            }
        };

        match action {
            StepAction::Speak(idx) => self.speak_narrate_segment(tab_id, idx),
            StepAction::UpdatePaused(session) => {
                self.current_tts_backend().stop();
                self.bus.publish(Event::TabReaderSessionChanged {
                    tab_id,
                    session: Some(*session),
                });
            }
            StepAction::Stop => self.handle_narrate_stop(tab_id),
            StepAction::None => {}
        }
    }

    /// Executes a [`ReaderAction`] command.
    pub(super) fn handle_reader_action(&self, action: ReaderAction) -> CommandResult {
        let name = action.name();
        match action {
            ReaderAction::Open { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.open_reader_for_tab(target)
            }
            ReaderAction::Close { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.close_reader_for_tab(target, true);
                Ok(())
            }
            ReaderAction::SetFontSize { size } => {
                let clamped = size.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX);
                self.mutate_reader_settings(|r| r.font_size = clamped);
                Ok(())
            }
            ReaderAction::ChangeFontSize { delta } => {
                self.mutate_reader_settings(|r| {
                    let next = i16::from(r.font_size) + i16::from(delta);
                    r.font_size = next.clamp(i16::from(FONT_SIZE_MIN), i16::from(FONT_SIZE_MAX)) as u8;
                });
                Ok(())
            }
            ReaderAction::ResetFontSize => {
                self.mutate_reader_settings(|r| r.font_size = FONT_SIZE_DEFAULT);
                Ok(())
            }
            ReaderAction::SetFontType { font_type } => {
                self.mutate_reader_settings(|r| r.font_type = font_type);
                Ok(())
            }
            ReaderAction::SetFontWeight { font_weight } => {
                self.mutate_reader_settings(|r| r.font_weight = font_weight);
                Ok(())
            }
            ReaderAction::SetContentWidth { width } => {
                let clamped = width.clamp(SLIDER_MIN, SLIDER_MAX);
                self.mutate_reader_settings(|r| r.content_width = clamped);
                Ok(())
            }
            ReaderAction::SetLineHeight { line_height } => {
                let clamped = line_height.clamp(SLIDER_MIN, SLIDER_MAX);
                self.mutate_reader_settings(|r| r.line_height = clamped);
                Ok(())
            }
            ReaderAction::SetCharacterSpacing { spacing } => {
                let clamped = spacing.clamp(SLIDER_MIN, SLIDER_MAX);
                self.mutate_reader_settings(|r| r.character_spacing = clamped);
                Ok(())
            }
            ReaderAction::SetWordSpacing { spacing } => {
                let clamped = spacing.clamp(SLIDER_MIN, SLIDER_MAX);
                self.mutate_reader_settings(|r| r.word_spacing = clamped);
                Ok(())
            }
            ReaderAction::SetTextAlignment { alignment } => {
                self.mutate_reader_settings(|r| r.text_alignment = alignment);
                Ok(())
            }
            ReaderAction::ResetTextLayout => {
                self.mutate_reader_settings(|r| r.reset_text_layout());
                Ok(())
            }
            ReaderAction::SetColorScheme { scheme } => {
                self.mutate_reader_settings(|r| {
                    r.color_scheme = scheme;
                    if scheme != ReaderColorScheme::Custom {
                        r.last_preset_scheme = scheme;
                    }
                });
                Ok(())
            }
            ReaderAction::SelectColorTab { custom } => {
                self.mutate_reader_settings(|r| {
                    if custom {
                        if r.color_scheme != ReaderColorScheme::Custom {
                            r.last_preset_scheme = r.color_scheme;
                        }
                        r.color_scheme = ReaderColorScheme::Custom;
                    } else {
                        r.color_scheme = if r.last_preset_scheme == ReaderColorScheme::Custom {
                            ReaderColorScheme::Auto
                        } else {
                            r.last_preset_scheme
                        };
                    }
                });
                Ok(())
            }
            ReaderAction::SetCustomColor { slot, hex } => {
                let mut valid = true;
                self.mutate_reader_settings(|r| {
                    if r.custom_colors.set(slot, hex.clone()) {
                        if r.color_scheme != ReaderColorScheme::Custom {
                            r.last_preset_scheme = r.color_scheme;
                        }
                        r.color_scheme = ReaderColorScheme::Custom;
                    } else {
                        valid = false;
                    }
                });
                if !valid {
                    return Err(CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("invalid hex colour `{hex}`"),
                    });
                }
                Ok(())
            }
            ReaderAction::ResetCustomColors => {
                self.mutate_reader_settings(|r| r.reset_custom_colors());
                Ok(())
            }
            ReaderAction::NarrateToggle { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                let is_speaking = {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .model
                        .reader_sessions
                        .get(&target)
                        .is_some_and(|s| s.narrate.state == NarratePlaybackState::Speaking)
                };
                if is_speaking {
                    self.handle_narrate_pause(target);
                } else {
                    self.handle_narrate_play(target);
                }
                Ok(())
            }
            ReaderAction::NarratePlay { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.handle_narrate_play(target);
                Ok(())
            }
            ReaderAction::NarratePause { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.handle_narrate_pause(target);
                Ok(())
            }
            ReaderAction::NarrateStop { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.handle_narrate_stop(target);
                Ok(())
            }
            ReaderAction::NarrateNext { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.handle_narrate_step(target, true);
                Ok(())
            }
            ReaderAction::NarratePrev { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                self.handle_narrate_step(target, false);
                Ok(())
            }
            ReaderAction::NarrateSetRate { rate } => {
                let clamped = rate.clamp(NARRATE_RATE_MIN, NARRATE_RATE_MAX);
                let changed = self.mutate_reader_settings(|r| r.narrate_rate = clamped);
                if changed {
                    self.restart_active_narrate_if_speaking();
                }
                Ok(())
            }
            ReaderAction::NarrateSetVoice { voice_id, lang } => {
                let resolved_lang = lang.or_else(|| {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state
                        .model
                        .active_tab
                        .and_then(|id| state.model.reader_sessions.get(&id))
                        .and_then(|s| s.article.as_ref())
                        .and_then(|a| a.lang.clone())
                });
                let changed = self.mutate_reader_settings(|r| {
                    r.set_voice_for_language(resolved_lang.as_deref(), voice_id);
                });
                if changed {
                    self.restart_active_narrate_if_speaking();
                }
                Ok(())
            }
            ReaderAction::SetScroll { tab_id, scroll_y } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let clamped = scroll_y.max(0.0);
                let is_private = state.is_private || state.model.private_tabs.contains(&target);
                let url_to_save = if let Some(session) = state.model.reader_sessions.get_mut(&target) {
                    session.reader_scroll_y = clamped;
                    session.article.as_ref().map(|a| a.url.clone())
                } else {
                    None
                };
                if !is_private && let Some(url) = url_to_save {
                    if state.reader_scroll_positions.len() >= MAX_REMEMBERED_READER_SCROLLS {
                        state.reader_scroll_positions.clear();
                    }
                    state.reader_scroll_positions.insert(url, clamped);
                }
                Ok(())
            }
            ReaderAction::OpenLink { tab_id, url, new_tab } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                let trimmed = url.trim();
                if trimmed.is_empty() {
                    return Ok(());
                }
                let (same_as_article, updated_session) = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(session) = state.model.reader_sessions.get_mut(&target) {
                        let same = session.article.as_ref().is_some_and(|a| a.url == trimmed);
                        session.visited_links.insert(trimmed.to_string());
                        (same, Some(session.clone()))
                    } else {
                        (false, None)
                    }
                };
                if new_tab {
                    if let Some(session) = updated_session {
                        self.bus.publish(Event::TabReaderSessionChanged {
                            tab_id: target,
                            session: Some(session),
                        });
                    }
                    self.invoke(Command::TabNew {
                        url: Some(trimmed.to_string()),
                        after: Some(target),
                        activate: true,
                    })
                } else if same_as_article {
                    self.close_reader_for_tab(target, true);
                    Ok(())
                } else {
                    self.close_reader_for_tab(target, false);
                    self.invoke(Command::NavigationLoadUrl {
                        input: trimmed.to_string(),
                        tab_id: Some(target),
                    })
                }
            }
            ReaderAction::SimplifyPage { tab_id } => {
                let target = self.resolve_target_tab(tab_id, name)?;
                let existing = {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let article = state.model.reader_sessions.get(&target).and_then(|s| s.article.clone());
                    let settings = state.model.settings.reader.clone();
                    article.map(|a| (a, settings))
                };
                if let Some((article, settings)) = existing {
                    let html = render_simplified_print_html(&article, &settings);
                    let suggested_name = suggested_simplified_filename(&article);
                    self.request_view(ViewRequest::ReaderSaveSimplified {
                        tab_id: target,
                        html,
                        suggested_name,
                    });
                    return Ok(());
                }
                if let Some(source) = self.current_tab_source() {
                    source.run_automation(target, AutomationRequest::ExtractReaderArticle { for_simplify: true })
                } else {
                    let article = sample_article_english();
                    let settings = {
                        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        state.model.settings.reader.clone()
                    };
                    let html = render_simplified_print_html(&article, &settings);
                    let suggested_name = suggested_simplified_filename(&article);
                    self.request_view(ViewRequest::ReaderSaveSimplified {
                        tab_id: target,
                        html,
                        suggested_name,
                    });
                    Ok(())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::{CustomColorSlot, ReaderFontType, ReaderFontWeight, ReaderTextAlignment, sample_tts_voices};
    use crate::tts::{TtsBackend, TtsEvent, TtsVoice};
    use std::sync::Mutex;
    use std::time::Duration;

    #[derive(Default)]
    struct MockTtsBackend {
        voices: Mutex<Vec<TtsVoice>>,
        spoken: Mutex<Vec<SpeakJob>>,
        paused: Mutex<u32>,
        resumed: Mutex<u32>,
        stopped: Mutex<u32>,
    }

    impl MockTtsBackend {
        fn with_voices(voices: Vec<TtsVoice>) -> Self {
            Self {
                voices: Mutex::new(voices),
                ..Self::default()
            }
        }
    }

    impl TtsBackend for MockTtsBackend {
        fn list_voices(&self) -> Vec<TtsVoice> {
            self.voices.lock().unwrap().clone()
        }

        fn speak(&self, utterance_id: u64, text: &str, voice_id: Option<&str>, lang: Option<&str>, rate: i32) {
            self.spoken.lock().unwrap().push(SpeakJob {
                utterance_id,
                text: text.to_string(),
                voice: voice_id.map(str::to_string),
                lang: lang.map(str::to_string),
                rate,
            });
        }

        fn pause(&self) {
            *self.paused.lock().unwrap() += 1;
        }

        fn resume(&self) {
            *self.resumed.lock().unwrap() += 1;
        }

        fn stop(&self) {
            *self.stopped.lock().unwrap() += 1;
        }
    }

    #[test]
    fn toggle_open_close_zoom_and_settings_persist_in_model() {
        let core = StubBackend::new();
        let tab_id = core.model().active_tab.unwrap();

        // Toggle open in standalone stub opens sample article.
        core.invoke(Command::SiteReaderModeToggle { tab_id: None }).unwrap();
        assert!(core.model().reader_sessions.contains_key(&tab_id));
        assert!(core.model().tab_reader.get(&tab_id).copied().unwrap_or_default().1);

        // ZoomIn / ZoomOut / ZoomReset adjust reader font_size while in Reader View.
        let before = core.model().settings.reader.font_size;
        core.invoke(Command::ZoomIn { tab_id: None }).unwrap();
        assert_eq!(core.model().settings.reader.font_size, before + 1);
        core.invoke(Command::ZoomOut { tab_id: None }).unwrap();
        assert_eq!(core.model().settings.reader.font_size, before);
        core.invoke(Command::Reader(ReaderAction::SetFontSize { size: 12 }))
            .unwrap();
        core.invoke(Command::ZoomReset { tab_id: None }).unwrap();
        assert_eq!(core.model().settings.reader.font_size, FONT_SIZE_DEFAULT);

        // Typography & colour actions update model.settings.reader.
        core.invoke(Command::Reader(ReaderAction::SetFontType {
            font_type: ReaderFontType::Serif,
        }))
        .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetFontWeight {
            font_weight: ReaderFontWeight::Bold,
        }))
        .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetContentWidth { width: 7 }))
            .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetLineHeight { line_height: 6 }))
            .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetCharacterSpacing { spacing: 4 }))
            .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetWordSpacing { spacing: 5 }))
            .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetTextAlignment {
            alignment: ReaderTextAlignment::Justify,
        }))
        .unwrap();
        core.invoke(Command::Reader(ReaderAction::SetColorScheme {
            scheme: ReaderColorScheme::Sepia,
        }))
        .unwrap();
        core.invoke(Command::Reader(ReaderAction::SelectColorTab { custom: true }))
            .unwrap();
        assert_eq!(core.model().settings.reader.color_scheme, ReaderColorScheme::Custom);
        core.invoke(Command::Reader(ReaderAction::SetCustomColor {
            slot: CustomColorSlot::Background,
            hex: "#112233".into(),
        }))
        .unwrap();
        assert_eq!(core.model().settings.reader.custom_colors.background, "#112233");
        core.invoke(Command::Reader(ReaderAction::SelectColorTab { custom: false }))
            .unwrap();
        assert_eq!(core.model().settings.reader.color_scheme, ReaderColorScheme::Sepia);

        // Reset text layout restores defaults without losing colour scheme.
        core.invoke(Command::Reader(ReaderAction::ResetTextLayout)).unwrap();
        assert_eq!(core.model().settings.reader.font_type, ReaderFontType::SansSerif);
        assert_eq!(core.model().settings.reader.content_width, 3);
        assert_eq!(core.model().settings.reader.color_scheme, ReaderColorScheme::Sepia);

        // Toggle closes reader view.
        core.invoke(Command::SiteReaderModeToggle { tab_id: None }).unwrap();
        assert!(!core.model().reader_sessions.contains_key(&tab_id));
        assert!(!core.model().tab_reader.get(&tab_id).copied().unwrap_or_default().1);
    }

    #[test]
    fn narrate_play_auto_advance_pause_prev_threshold_and_rate_change() {
        let core = StubBackend::new();
        let mock = Arc::new(MockTtsBackend::with_voices(sample_tts_voices()));
        core.attach_tts_backend(Arc::clone(&mock) as Arc<dyn TtsBackend>);
        assert_eq!(core.model().reader_voices.len(), 3);

        let tab_id = core.model().active_tab.unwrap();
        core.invoke(Command::Reader(ReaderAction::Open { tab_id: Some(tab_id) }))
            .unwrap();

        // Play starts speaking segment 0 (title).
        core.invoke(Command::Reader(ReaderAction::NarratePlay { tab_id: Some(tab_id) }))
            .unwrap();
        let uid0 = {
            let m = core.model();
            let s = m.reader_sessions.get(&tab_id).unwrap();
            assert_eq!(s.narrate.state, NarratePlaybackState::Speaking);
            assert_eq!(s.narrate.current_segment, Some(0));
            s.narrate.utterance_id
        };
        assert_eq!(mock.spoken.lock().unwrap().len(), 1);

        // Finishing utterance 0 automatically advances to segment 1.
        core.on_tts_event(TtsEvent::Finished { utterance_id: uid0 });
        let uid1 = {
            let m = core.model();
            let s = m.reader_sessions.get(&tab_id).unwrap();
            assert_eq!(s.narrate.state, NarratePlaybackState::Speaking);
            assert_eq!(s.narrate.current_segment, Some(1));
            s.narrate.utterance_id
        };
        assert_ne!(uid0, uid1);
        assert_eq!(mock.spoken.lock().unwrap().len(), 2);

        // Changing rate while speaking restarts current segment at new rate.
        core.invoke(Command::Reader(ReaderAction::NarrateSetRate { rate: 35 }))
            .unwrap();
        assert_eq!(mock.spoken.lock().unwrap().last().unwrap().rate, 35);
        assert_eq!(
            core.model()
                .reader_sessions
                .get(&tab_id)
                .unwrap()
                .narrate
                .current_segment,
            Some(1)
        );

        // Changing voice while speaking restarts current segment with selected voice.
        core.invoke(Command::Reader(ReaderAction::NarrateSetVoice {
            voice_id: "en-gb-rp".into(),
            lang: Some("en".into()),
        }))
        .unwrap();
        assert_eq!(
            mock.spoken.lock().unwrap().last().unwrap().voice.as_deref(),
            Some("en-gb-rp")
        );

        // PREV_THRESHOLD rule: if >= 2000ms elapsed on segment 1, Prev restarts segment 1.
        {
            let mut state = core.state.lock().unwrap();
            state
                .narrate_started_at
                .insert(tab_id, Instant::now() - Duration::from_millis(2500));
        }
        core.invoke(Command::Reader(ReaderAction::NarratePrev { tab_id: Some(tab_id) }))
            .unwrap();
        assert_eq!(
            core.model()
                .reader_sessions
                .get(&tab_id)
                .unwrap()
                .narrate
                .current_segment,
            Some(1)
        );

        // Immediately pressing Prev again (< 2000ms) jumps back to segment 0.
        core.invoke(Command::Reader(ReaderAction::NarratePrev { tab_id: Some(tab_id) }))
            .unwrap();
        assert_eq!(
            core.model()
                .reader_sessions
                .get(&tab_id)
                .unwrap()
                .narrate
                .current_segment,
            Some(0)
        );

        // Pause -> Toggle resumes -> Stop clears highlight.
        core.invoke(Command::Reader(ReaderAction::NarrateToggle { tab_id: Some(tab_id) }))
            .unwrap();
        assert_eq!(
            core.model().reader_sessions.get(&tab_id).unwrap().narrate.state,
            NarratePlaybackState::Paused
        );
        assert_eq!(*mock.paused.lock().unwrap(), 1);

        core.invoke(Command::Reader(ReaderAction::NarrateToggle { tab_id: Some(tab_id) }))
            .unwrap();
        assert_eq!(
            core.model().reader_sessions.get(&tab_id).unwrap().narrate.state,
            NarratePlaybackState::Speaking
        );
        assert_eq!(*mock.resumed.lock().unwrap(), 1);

        core.invoke(Command::Reader(ReaderAction::NarrateStop { tab_id: Some(tab_id) }))
            .unwrap();
        let s = &core.model().reader_sessions[&tab_id];
        assert_eq!(s.narrate.state, NarratePlaybackState::Stopped);
        assert_eq!(s.narrate.current_segment, None);
    }

    #[test]
    fn simplify_page_emits_view_request_with_html() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        core.invoke(Command::Reader(ReaderAction::SimplifyPage { tab_id: None }))
            .unwrap();
        let mut got_simplify = false;
        while let Ok(ev) = sub.try_recv() {
            if let Event::ViewRequested {
                request:
                    ViewRequest::ReaderSaveSimplified {
                        html, suggested_name, ..
                    },
                ..
            } = ev
            {
                assert!(html.contains("@media print"));
                assert!(suggested_name.ends_with("-simplified.html"));
                got_simplify = true;
            }
        }
        assert!(got_simplify);
    }
}
