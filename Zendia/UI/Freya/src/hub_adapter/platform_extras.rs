/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Hub wiring for Default Browser registration, Hunspell Spell Checking, and background browser import discovery.

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::{Web_SpellingError, WebView_DefaultBrowserStatus};
use libipc_rust::wire::{Utf8String, Utf16String};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, mpsc};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::default_browser::{DefaultBrowserStatus, platform_default_browser_backend};
use zendia_browser_core::import::ImportEnvironment;
use zendia_browser_core::spellcheck::platform_spell_check_backend;
use zendia_browser_core::stub::StubBackend;

/// Maps core [`DefaultBrowserStatus`] onto Hub's `WebView::DefaultBrowserStatus`.
pub(super) fn to_hub_default_browser_status(status: DefaultBrowserStatus) -> WebView_DefaultBrowserStatus {
    match status {
        DefaultBrowserStatus::Unknown => WebView_DefaultBrowserStatus::Unknown,
        DefaultBrowserStatus::Unavailable => WebView_DefaultBrowserStatus::Unavailable,
        DefaultBrowserStatus::NotDefault => WebView_DefaultBrowserStatus::NotDefault,
        DefaultBrowserStatus::Default => WebView_DefaultBrowserStatus::Default,
    }
}

enum SpellCheckJob {
    Check {
        core: Arc<StubBackend>,
        request_id: u64,
        document_tag: i64,
        text: String,
    },
    Guesses {
        core: Arc<StubBackend>,
        request_id: u64,
        document_tag: i64,
        word: String,
    },
    Suggest {
        request_id: u64,
    },
    Ignore {
        core: Arc<StubBackend>,
        document_tag: i64,
        word: String,
    },
    Learn {
        core: Arc<StubBackend>,
        word: String,
    },
    CloseDocument {
        core: Arc<StubBackend>,
        document_tag: i64,
    },
}

/// Single ordered background worker so `learn`/`ignore` always settle before the subsequent `check` request
/// while never blocking the Freya UI thread.
fn spellcheck_worker() -> &'static mpsc::Sender<SpellCheckJob> {
    static WORKER: OnceLock<mpsc::Sender<SpellCheckJob>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SpellCheckJob>();
        let _ = std::thread::Builder::new()
            .name("zendia-spellcheck".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    match job {
                        SpellCheckJob::Check {
                            core,
                            request_id,
                            document_tag,
                            text,
                        } => {
                            let errors = core
                                .spell_check_text(document_tag, &text)
                                .into_iter()
                                .map(|span| Web_SpellingError {
                                    offset: span.offset,
                                    length: span.length,
                                })
                                .collect();
                            hub::connection().post_or_log(server::SpellCheckerChecked { request_id, errors });
                        }
                        SpellCheckJob::Guesses {
                            core,
                            request_id,
                            document_tag,
                            word,
                        } => {
                            let guesses = core
                                .spell_check_guesses(document_tag, &word)
                                .into_iter()
                                .map(|g| Utf16String::from(g.as_str()))
                                .collect();
                            hub::connection().post_or_log(server::SpellCheckerGuessed { request_id, guesses });
                        }
                        SpellCheckJob::Suggest { request_id } => {
                            hub::connection().post_or_log(server::SpellCheckerSuggested {
                                request_id,
                                suggestion: None,
                            });
                        }
                        SpellCheckJob::Ignore {
                            core,
                            document_tag,
                            word,
                        } => {
                            core.spell_check_ignore(document_tag, &word);
                        }
                        SpellCheckJob::Learn { core, word } => {
                            core.spell_check_learn(&word);
                        }
                        SpellCheckJob::CloseDocument { core, document_tag } => {
                            core.spell_check_close_document(document_tag);
                        }
                    }
                }
            });
        tx
    })
}

fn active_profile_dir() -> Option<PathBuf> {
    zendia_browser_core::profiles::active_profile_dir()
}

impl HubTabAdapter {
    /// Installs the platform default-browser backend, forwards status updates to Hub, and runs Firefox's
    /// startup default-browser check off the UI thread.
    pub fn start_default_browser_backend(&self) {
        let backend = platform_default_browser_backend();
        self.core.attach_default_browser_backend(Arc::clone(&backend));
        self.core.attach_default_browser_status_sink(Arc::new(|status| {
            hub::connection().post_or_log(server::DefaultBrowserStatusChanged {
                status: to_hub_default_browser_status(status),
            });
        }));

        let core = Arc::clone(&self.core);
        let _ = std::thread::Builder::new()
            .name("zendia-default-browser-check".to_string())
            .spawn(move || {
                let status = backend.check_status();
                core.evaluate_startup_default_browser_check(status, false);
            });
    }

    /// Handles `HubClient::default_browser_make_default` off the UI thread and reports completion back to Hub.
    pub fn on_hub_default_browser_make_default(&self) {
        let core = Arc::clone(&self.core);
        let _ = std::thread::Builder::new()
            .name("zendia-make-default".to_string())
            .spawn(move || {
                let result = core.set_as_default_browser_sync();
                hub::connection().post_or_log(server::DefaultBrowserMakeDefaultFinished {
                    failed: result.failed,
                    system_message: result.system_message.map(|s| Utf8String::from(s.as_str())),
                });
            });
    }

    /// Installs the platform Hunspell spell-checking backend using the active profile directory and saved languages.
    pub fn start_spell_check_backend(&self) {
        let profile_dir = active_profile_dir();
        let initial_languages = self.core.model().settings.spellcheck_languages;
        let backend = platform_spell_check_backend(profile_dir, initial_languages);
        self.core.attach_spell_check_backend(backend);
    }

    pub fn on_spell_checker_check(&self, request_id: u64, document_tag: i64, text: String) {
        let _ = spellcheck_worker().send(SpellCheckJob::Check {
            core: Arc::clone(&self.core),
            request_id,
            document_tag,
            text,
        });
    }

    pub fn on_spell_checker_guesses(&self, request_id: u64, document_tag: i64, word: String) {
        let _ = spellcheck_worker().send(SpellCheckJob::Guesses {
            core: Arc::clone(&self.core),
            request_id,
            document_tag,
            word,
        });
    }

    pub fn on_spell_checker_suggest(&self, request_id: u64) {
        let _ = spellcheck_worker().send(SpellCheckJob::Suggest { request_id });
    }

    pub fn on_spell_checker_ignore(&self, document_tag: i64, word: String) {
        let _ = spellcheck_worker().send(SpellCheckJob::Ignore {
            core: Arc::clone(&self.core),
            document_tag,
            word,
        });
    }

    pub fn on_spell_checker_learn(&self, word: String) {
        let _ = spellcheck_worker().send(SpellCheckJob::Learn {
            core: Arc::clone(&self.core),
            word,
        });
    }

    pub fn on_spell_checker_close_document(&self, document_tag: i64) {
        let _ = spellcheck_worker().send(SpellCheckJob::CloseDocument {
            core: Arc::clone(&self.core),
            document_tag,
        });
    }

    /// Attaches the browser import environment, scanning for other browsers off the UI thread only on a first run
    /// (onboarding opens on its own then, and the browsers it finds float on its stage).
    pub fn start_import_discovery(&self) {
        let core = Arc::clone(&self.core);
        let _ = std::thread::Builder::new()
            .name("zendia-import-discover".to_string())
            .spawn(move || {
                core.attach_import_environment(ImportEnvironment::from_env());
                if !core.model().onboarding.seen {
                    core.refresh_import_sources();
                }
            });
    }
}
