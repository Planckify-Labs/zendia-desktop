/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub translator bridge: connects Ladybird's `HubClient::translator_*` / `HubServer::view_translate_*`
//! protocol to [`zendia_browser_core::translation::LocalTranslatorBackend`] and [`StubBackend`].
//!
//! Runs detection, model downloads, and unit translation on an ordered background worker thread so
//! the Freya UI thread never blocks.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{
    Hub_ViewState, Web_TranslationLanguageSample, Web_TranslationRun, Web_TranslationUnit,
    WebView_Translator_TargetLanguage,
};
use libipc_rust::wire::{Utf8String, Utf16String};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::stub::{StubBackend, TranslationHubSink};
use zendia_browser_core::translation::{
    LocalTranslatorBackend, TranslationAction, TranslationRunData, TranslationTargetInfo, TranslationUnitData,
    canonical_translation_tag, is_same_language,
};

fn active_profile_dir() -> Option<PathBuf> {
    zendia_browser_core::profiles::active_profile_dir()
}

fn http_fetch_bytes(url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let response = zendia_site_security::fetch::fetch(url, max_bytes)?;
    Ok(response.bytes)
}

/// Correlates Hub's view-less `translator_detect_language` callbacks with views finishing navigation,
/// and passes user-selected "Translate from" overrides through to `translator_create_session`.
#[derive(Default)]
struct TranslationCorrelation {
    /// Views that recently finished loading (`ViewLoadFinish`) and are awaiting a `TranslatorDetectLanguage` reply.
    views_awaiting_detection: VecDeque<(u64, String)>,
    /// Detection results that arrived before their matching `ViewLoadFinish` arrived on the UI task.
    unmatched_detections: VecDeque<(Option<String>, Option<String>)>,
    /// User-chosen `(target_language, source_language)` overrides waiting for Hub's `TranslatorCreateSession`.
    pending_source_overrides: VecDeque<(String, String)>,
}

fn correlation() -> &'static Mutex<TranslationCorrelation> {
    static CORR: OnceLock<Mutex<TranslationCorrelation>> = OnceLock::new();
    CORR.get_or_init(|| Mutex::new(TranslationCorrelation::default()))
}

enum TranslationJob {
    DetectLanguage {
        core: Arc<StubBackend>,
        adapter: Arc<HubTabAdapter>,
        request_id: u64,
        declared_language: Option<String>,
        text: String,
    },
    TargetLanguages {
        core: Arc<StubBackend>,
        request_id: u64,
        source_language: String,
        candidates: Vec<String>,
    },
    CreateSession {
        core: Arc<StubBackend>,
        session_id: u64,
        source_language: String,
        target_language: String,
        prefer_higher_quality: bool,
    },
    ChooseSessionModelAgain {
        core: Arc<StubBackend>,
        session_id: u64,
        prefer_higher_quality: bool,
    },
    CloseSession {
        core: Arc<StubBackend>,
        session_id: u64,
    },
    Translate {
        core: Arc<StubBackend>,
        request_id: u64,
        session_id: u64,
        unit: TranslationUnitData,
    },
    DownloadLanguages {
        core: Arc<StubBackend>,
        adapter: Arc<HubTabAdapter>,
        languages: Vec<String>,
        pending_translate: Option<(TabId, String, String)>,
    },
}

fn translation_worker() -> &'static mpsc::Sender<TranslationJob> {
    static WORKER: OnceLock<mpsc::Sender<TranslationJob>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<TranslationJob>();
        let _ = std::thread::Builder::new()
            .name("zendia-translator".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        TranslationJob::DetectLanguage {
                            core,
                            adapter,
                            request_id,
                            declared_language,
                            text,
                        } => {
                            let backend = core.translator_backend();
                            let detected = backend.detect_language(declared_language.as_deref(), &text);
                            // Reply to Hub immediately so Hub's PageTranslation state advances first.
                            // When a page has non-empty text in an unrecognized language, report `"und"` to Hub
                            // so manual "Change source language" in the panel can still start a session while
                            // target_languages("und", ...) stays empty (no false auto-offer).
                            let hub_lang = detected
                                .clone()
                                .or_else(|| (!text.trim().is_empty()).then(|| "und".to_string()));
                            hub::connection().post_or_log(server::TranslatorLanguageDetected {
                                request_id,
                                language: hub_lang.as_deref().map(Utf8String::from),
                            });

                            let matched_view = {
                                let mut corr = correlation().lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(pair) = corr.views_awaiting_detection.pop_front() {
                                    Some(pair)
                                } else {
                                    if corr.unmatched_detections.len() >= 16 {
                                        corr.unmatched_detections.pop_front();
                                    }
                                    corr.unmatched_detections
                                        .push_back((declared_language.clone(), detected.clone()));
                                    None
                                }
                            };

                            if let Some((view_id, url)) = matched_view {
                                let tab_id = adapter.tab_id_for_view(view_id);
                                core.on_page_language_detected(tab_id, &url, declared_language, detected);
                            }
                        }
                        TranslationJob::TargetLanguages {
                            core,
                            request_id,
                            source_language,
                            candidates,
                        } => {
                            let backend = core.translator_backend();
                            let targets = backend
                                .target_languages(&source_language, &candidates)
                                .into_iter()
                                .map(|t| WebView_Translator_TargetLanguage {
                                    language: Utf8String::from(t.language.as_str()),
                                    needs_download: t.needs_download,
                                    faster_after_download: t.faster_after_download,
                                    higher_quality_available: t.higher_quality_available,
                                    downloading: t.downloading,
                                    languages_to_download: t
                                        .languages_to_download
                                        .iter()
                                        .map(|l| Utf8String::from(l.as_str()))
                                        .collect(),
                                })
                                .collect();
                            hub::connection().post_or_log(server::TranslatorTargetLanguagesReady {
                                request_id,
                                target_languages: targets,
                            });
                        }
                        TranslationJob::CreateSession {
                            core,
                            session_id,
                            source_language,
                            target_language,
                            prefer_higher_quality,
                        } => {
                            let effective_source = {
                                let mut corr = correlation().lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(pos) = corr
                                    .pending_source_overrides
                                    .iter()
                                    .position(|(tgt, _)| is_same_language(tgt, &target_language))
                                {
                                    corr.pending_source_overrides
                                        .remove(pos)
                                        .map(|(_, src)| src)
                                        .unwrap_or(source_language)
                                } else {
                                    source_language
                                }
                            };
                            core.translator_backend().create_session(
                                session_id,
                                &effective_source,
                                &target_language,
                                prefer_higher_quality,
                            );
                        }
                        TranslationJob::ChooseSessionModelAgain {
                            core,
                            session_id,
                            prefer_higher_quality,
                        } => {
                            core.translator_backend()
                                .choose_session_model_again(session_id, prefer_higher_quality);
                        }
                        TranslationJob::CloseSession { core, session_id } => {
                            core.translator_backend().close_session(session_id);
                        }
                        TranslationJob::Translate {
                            core,
                            request_id,
                            session_id,
                            unit,
                        } => {
                            let runs = core.translator_backend().translate_unit(session_id, unit).map(|runs| {
                                runs.into_iter()
                                    .map(|r| Web_TranslationRun {
                                        text: Utf16String::from(r.text.as_str()),
                                        token: r.token,
                                        keep_as_is: r.keep_as_is,
                                    })
                                    .collect()
                            });
                            hub::connection().post_or_log(server::TranslatorTranslationFinished { request_id, runs });
                        }
                        TranslationJob::DownloadLanguages {
                            core,
                            adapter,
                            languages,
                            pending_translate,
                        } => {
                            let backend = core.translator_backend();
                            let mut all_ok = true;
                            for lang in languages {
                                let res = backend.download_language(&lang);
                                if res.is_err() {
                                    all_ok = false;
                                }
                                core.on_language_download_finished(&lang, res);
                            }
                            hub::connection().post_or_log(server::TranslatorLanguagesChanged);

                            if all_ok
                                && let Some((tab_id, source, target)) = pending_translate
                                && let Some(view_id) = adapter.view_id_for_tab_opt(tab_id)
                            {
                                {
                                    let mut corr = correlation().lock().unwrap_or_else(|e| e.into_inner());
                                    if corr.pending_source_overrides.len() >= 16 {
                                        corr.pending_source_overrides.pop_front();
                                    }
                                    corr.pending_source_overrides
                                        .push_back((target.clone(), source.clone()));
                                }
                                hub::connection().post_or_log(server::ViewTranslateTo {
                                    view_id,
                                    target_language: Utf8String::from(target.as_str()),
                                });
                            }
                        }
                    }
                }
            });
        tx
    })
}

struct LiveTranslationHubSink {
    core: Arc<StubBackend>,
    adapter: Arc<HubTabAdapter>,
}

impl TranslationHubSink for LiveTranslationHubSink {
    fn translate_to(&self, tab_id: TabId, source_language: &str, target_language: &str) {
        let Some(view_id) = self.adapter.view_id_for_tab_opt(tab_id) else {
            return;
        };
        {
            let mut corr = correlation().lock().unwrap_or_else(|e| e.into_inner());
            if corr.pending_source_overrides.len() >= 16 {
                corr.pending_source_overrides.pop_front();
            }
            corr.pending_source_overrides
                .push_back((target_language.to_string(), source_language.to_string()));
        }
        hub::connection().post_or_log(server::ViewTranslateTo {
            view_id,
            target_language: Utf8String::from(target_language),
        });
    }

    fn show_original(&self, tab_id: TabId) {
        let Some(view_id) = self.adapter.view_id_for_tab_opt(tab_id) else {
            return;
        };
        hub::connection().post_or_log(server::ViewShowOriginal { view_id });
    }

    fn download_languages(&self, languages: Vec<String>, pending_translate: Option<(TabId, String, String)>) {
        let _ = translation_worker().send(TranslationJob::DownloadLanguages {
            core: Arc::clone(&self.core),
            adapter: Arc::clone(&self.adapter),
            languages,
            pending_translate,
        });
    }

    fn prefer_higher_quality(&self, tab_id: Option<TabId>, prefer: bool) {
        let view_id = tab_id
            .and_then(|tid| self.adapter.view_id_for_tab_opt(tid))
            .or_else(|| {
                self.core
                    .model()
                    .active_tab
                    .and_then(|tid| self.adapter.view_id_for_tab_opt(tid))
            });
        if let Some(view_id) = view_id {
            hub::connection().post_or_log(server::ViewPreferHigherQualityTranslation {
                view_id,
                prefers_higher_quality: prefer,
            });
        }
    }

    fn notify_languages_changed(&self) {
        hub::connection().post_or_log(server::TranslatorLanguagesChanged);
    }

    fn push_preferred_languages(&self, languages: &[String]) {
        let expanded = expand_preferred_languages_for_web(languages);
        self.adapter
            .post_settings_change(serde_json::json!({ "languages": expanded }));
        hub::connection().post_or_log(server::TranslatorLanguagesChanged);
    }
}

/// Detects the current OS locale tag (e.g. `"zh-CN"`, `"en-US"`).
pub fn system_locale() -> String {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if len > 1 {
            let tag = String::from_utf16_lossy(&buf[..(len as usize - 1)]).trim().to_string();
            if !tag.is_empty() {
                return tag;
            }
        }
    }
    std::env::var("LANG")
        .ok()
        .and_then(|lang| lang.split('.').next().map(|tag| tag.replace('_', "-")))
        .filter(|tag| !tag.is_empty() && tag != "C" && tag != "POSIX")
        .unwrap_or_else(|| "en-US".to_string())
}

/// Expands a preferred language list for HTTP `Accept-Language` / `navigator.languages`, adding standard region/base
/// fallbacks so sites like `cn.bing.com` recognize Simplified/Traditional Chinese (`zh-CN` / `zh-TW` alongside
/// `zh-Hans` / `zh-Hant` and `zh`).
pub fn expand_preferred_languages_for_web(languages: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push_unique = |tag: &str| {
        let trimmed = tag.trim();
        if !trimmed.is_empty() && !out.iter().any(|existing| existing.eq_ignore_ascii_case(trimmed)) {
            out.push(trimmed.to_string());
        }
    };
    for raw in languages {
        let normalized = raw.trim().replace('_', "-");
        if normalized.is_empty() {
            continue;
        }
        let lower = normalized.to_ascii_lowercase();
        if lower == "zh-hans" {
            push_unique("zh-CN");
            push_unique("zh-Hans");
            push_unique("zh");
        } else if lower == "zh-hant" {
            push_unique("zh-TW");
            push_unique("zh-Hant");
            push_unique("zh");
        } else {
            push_unique(&normalized);
            if let Some((base, _)) = normalized.split_once('-') {
                if base.eq_ignore_ascii_case("zh") {
                    if lower.contains("-tw") || lower.contains("-hk") || lower.contains("-mo") {
                        push_unique("zh-Hant");
                    } else {
                        push_unique("zh-Hans");
                    }
                }
                push_unique(base);
            }
        }
    }
    if out.is_empty() {
        out.push("en-US".to_string());
        out.push("en".to_string());
    }
    out
}

/// Builds the OS-derived preferred language list (e.g. `"zh-CN"` -> `["zh-CN", "zh-Hans", "zh"]`).
pub fn system_preferred_language_tags() -> Vec<String> {
    expand_preferred_languages_for_web(&[system_locale()])
}

impl HubTabAdapter {
    /// Installs the on-device translation backend, loads `<profile>/translations.json`, attaches the Hub
    /// translation sink, and syncs persisted preferred languages to Hub.
    pub fn start_translation_backend(self: &Arc<Self>) {
        let profile_dir = active_profile_dir();
        let backend = Arc::new(LocalTranslatorBackend::from_env(
            profile_dir.clone(),
            Some(Arc::new(http_fetch_bytes)),
        ));
        self.core
            .set_system_preferred_languages(system_preferred_language_tags());
        self.core.attach_translator_backend(backend, profile_dir);
        self.core.attach_translation_hub_sink(Arc::new(LiveTranslationHubSink {
            core: Arc::clone(&self.core),
            adapter: Arc::clone(self),
        }));
        let preferred = self.core.model().translation.preferred_languages;
        if !preferred.is_empty() {
            let expanded = expand_preferred_languages_for_web(&preferred);
            self.post_settings_change(serde_json::json!({ "languages": expanded }));
        }
    }

    /// Resets per-tab translation state and any stale pending detection entry when `view_id` commits navigation.
    pub(super) fn on_document_committed_translation(&self, view_id: u64) {
        {
            let mut corr = correlation().lock().unwrap_or_else(|e| e.into_inner());
            corr.views_awaiting_detection.retain(|(vid, _)| *vid != view_id);
        }
        let tab_id = self.tab_id_for_view(view_id);
        let url = self.core.model().tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();
        self.core.on_tab_navigation_reset_translation(tab_id, &url);
    }

    /// Records that `view_id` finished loading so its upcoming `TranslatorDetectLanguage` request maps back to it.
    pub(super) fn on_load_finish_translation(&self, view_id: u64) {
        if !self.has_view(view_id) || self.has_pip_view(view_id) {
            return;
        }
        let tab_id = self.tab_id_for_view(view_id);
        let url = self.core.model().tab(tab_id).map(|t| t.url.clone()).unwrap_or_default();

        let immediate = {
            let mut corr = correlation().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pair) = corr.unmatched_detections.pop_front() {
                Some(pair)
            } else {
                corr.views_awaiting_detection.retain(|(vid, _)| *vid != view_id);
                if corr.views_awaiting_detection.len() >= 16 {
                    corr.views_awaiting_detection.pop_front();
                }
                corr.views_awaiting_detection.push_back((view_id, url.clone()));
                None
            }
        };
        if let Some((declared, detected)) = immediate {
            self.core.on_page_language_detected(tab_id, &url, declared, detected);
        }
    }

    /// Syncs Hub-reported `Hub_ViewState` translation flags and targets onto `BrowserModel::tab_translations`.
    pub(super) fn on_view_state_translation(&self, view_id: u64, state: &Hub_ViewState) {
        let tab_id = self.tab_id_for_view(view_id);
        let targets: Vec<TranslationTargetInfo> = state
            .translation_targets
            .iter()
            .map(|t| TranslationTargetInfo {
                language: t.language.as_str().unwrap_or_default().to_string(),
                needs_download: t.needs_download,
                faster_after_download: t.faster_after_download,
                higher_quality_available: t.higher_quality_available,
                downloading: t.downloading,
                languages_to_download: t
                    .languages_to_download
                    .iter()
                    .filter_map(|l| l.as_str().ok().map(str::to_string))
                    .collect(),
            })
            .collect();
        let target_language = state
            .translation_target_language
            .as_ref()
            .and_then(|s| s.as_str().ok())
            .map(canonical_translation_tag)
            .filter(|s| !s.is_empty());

        self.core.on_view_translation_state_changed(
            tab_id,
            state.is_translated,
            state.translation_offered,
            targets,
            target_language,
            state.translation_prefers_higher_quality,
        );
    }

    pub fn on_translator_detect_language(self: &Arc<Self>, request_id: u64, sample: Web_TranslationLanguageSample) {
        let declared_language = sample
            .declared_language
            .and_then(|s| s.into_string().ok())
            .filter(|s| !s.trim().is_empty());
        let text = sample.text.to_string_lossy();
        let _ = translation_worker().send(TranslationJob::DetectLanguage {
            core: Arc::clone(&self.core),
            adapter: Arc::clone(self),
            request_id,
            declared_language,
            text,
        });
    }

    pub fn on_translator_target_languages(
        &self,
        request_id: u64,
        source_language: Utf8String,
        candidates: Vec<Utf8String>,
    ) {
        let _ = translation_worker().send(TranslationJob::TargetLanguages {
            core: Arc::clone(&self.core),
            request_id,
            source_language: source_language.into_string().unwrap_or_default(),
            candidates: candidates.into_iter().filter_map(|c| c.into_string().ok()).collect(),
        });
    }

    pub fn on_translator_create_session(
        &self,
        session_id: u64,
        source_language: Utf8String,
        target_language: Utf8String,
        prefer_higher_quality: bool,
    ) {
        let _ = translation_worker().send(TranslationJob::CreateSession {
            core: Arc::clone(&self.core),
            session_id,
            source_language: source_language.into_string().unwrap_or_default(),
            target_language: target_language.into_string().unwrap_or_default(),
            prefer_higher_quality,
        });
    }

    pub fn on_translator_choose_session_model_again(&self, session_id: u64, prefer_higher_quality: bool) {
        let _ = translation_worker().send(TranslationJob::ChooseSessionModelAgain {
            core: Arc::clone(&self.core),
            session_id,
            prefer_higher_quality,
        });
    }

    pub fn on_translator_close_session(&self, session_id: u64) {
        let _ = translation_worker().send(TranslationJob::CloseSession {
            core: Arc::clone(&self.core),
            session_id,
        });
    }

    pub fn on_translator_translate(&self, request_id: u64, session_id: u64, unit: Web_TranslationUnit) {
        let converted = TranslationUnitData {
            id: unit.id,
            runs: unit
                .runs
                .into_iter()
                .map(|r| TranslationRunData {
                    text: r.text.to_string_lossy(),
                    token: r.token,
                    keep_as_is: r.keep_as_is,
                })
                .collect(),
        };
        let _ = translation_worker().send(TranslationJob::Translate {
            core: Arc::clone(&self.core),
            request_id,
            session_id,
            unit: converted,
        });
    }

    pub fn on_translator_open_language_download_settings(&self) {
        let _ = self.core.invoke(Command::Translation(TranslationAction::OpenSettings));
    }
}
