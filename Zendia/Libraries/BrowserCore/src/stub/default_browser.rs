/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers for OS default-browser detection, registration, and Firefox-parity startup prompt rules.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::default_browser::{
    DefaultBrowserBackend, DefaultBrowserStatus, MakeDefaultBrowserResult, StartupPromptDecision,
    evaluate_startup_prompt,
};
use crate::events::{Event, ViewRequest};
use std::sync::Arc;

pub type DefaultBrowserStatusSink = Arc<dyn Fn(DefaultBrowserStatus) + Send + Sync>;

impl StubBackend {
    /// Installs the OS default-browser backend (`LinuxDefaultBrowserBackend` in live runs).
    pub fn attach_default_browser_backend(&self, backend: Arc<dyn DefaultBrowserBackend>) {
        *self
            .default_browser_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = backend;
    }

    /// Registers a callback invoked whenever the known default-browser status changes (used to notify Hub).
    pub fn attach_default_browser_status_sink(&self, sink: DefaultBrowserStatusSink) {
        *self
            .default_browser_status_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(sink);
    }

    /// Returns the attached default-browser backend.
    pub fn default_browser_backend(&self) -> Arc<dyn DefaultBrowserBackend> {
        self.default_browser_backend
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn notify_default_browser_status_sink(&self, status: DefaultBrowserStatus) {
        let sink = self
            .default_browser_status_sink
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        if let Some(sink) = sink {
            sink(status);
        }
    }

    /// Records an updated OS default-browser status and notifies views and Hub.
    pub fn apply_default_browser_status(&self, status: DefaultBrowserStatus, message: Option<String>) {
        let updated = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.default_browser.status = status;
            state.model.default_browser.checking = false;
            state.model.default_browser.making_default = false;
            state.model.default_browser.last_error = message;
            if status == DefaultBrowserStatus::Default {
                state.model.default_browser.prompt_visible = false;
            }
            state.model.default_browser.clone()
        };
        self.bus.publish(Event::DefaultBrowserChanged { state: updated });
        self.notify_default_browser_status_sink(status);
    }

    /// Runs Firefox's `DefaultBrowserCheck.sys.mjs` startup prompt evaluation after the initial status check returns.
    pub fn evaluate_startup_default_browser_check(&self, status: DefaultBrowserStatus, recovering_session: bool) {
        let backend = self.default_browser_backend();
        let is_flatpak = backend.is_flatpak();

        let (decision, browser_settings, db_state) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.default_browser.status = status;
            state.model.default_browser.checking = false;
            let onboarding_active = state.model.onboarding.active;
            let decision = evaluate_startup_prompt(
                status,
                state.model.settings.check_default_browser,
                state.model.settings.skip_default_browser_check_on_first_run,
                state.model.settings.did_skip_default_browser_check_on_first_run,
                onboarding_active,
                recovering_session,
                is_flatpak,
            );
            let mut settings_changed = false;
            match decision {
                StartupPromptDecision::SkipFirstRun => {
                    state.model.settings.did_skip_default_browser_check_on_first_run = true;
                    state.model.settings.default_browser_check_count =
                        state.model.settings.default_browser_check_count.saturating_add(1);
                    settings_changed = true;
                }
                StartupPromptDecision::ShowPrompt => {
                    state.model.settings.default_browser_check_count =
                        state.model.settings.default_browser_check_count.saturating_add(1);
                    state.model.default_browser.prompt_visible = true;
                    settings_changed = true;
                }
                StartupPromptDecision::NoPrompt => {}
            }
            (
                decision,
                settings_changed.then(|| state.model.settings.clone()),
                state.model.default_browser.clone(),
            )
        };

        if let Some(settings) = browser_settings {
            self.bus.publish(Event::BrowserSettingsChanged { settings });
        }
        self.bus.publish(Event::DefaultBrowserChanged { state: db_state });
        self.notify_default_browser_status_sink(status);
        if decision == StartupPromptDecision::ShowPrompt {
            self.request_view(ViewRequest::DefaultBrowserPromptOpen);
        }
    }

    /// Queries the attached backend for current default-browser status and updates the model.
    pub fn check_default_browser_sync(&self) -> DefaultBrowserStatus {
        let backend = self.default_browser_backend();
        let status = backend.check_status();
        self.apply_default_browser_status(status, None);
        status
    }

    /// Registers Zendia as the default browser through the attached backend and updates the model, views, and Hub.
    pub fn set_as_default_browser_sync(&self) -> MakeDefaultBrowserResult {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.default_browser.making_default = true;
            let snapshot = state.model.default_browser.clone();
            drop(state);
            self.bus.publish(Event::DefaultBrowserChanged { state: snapshot });
        }

        let backend = self.default_browser_backend();
        let result = backend.set_as_default();

        let (db_state, was_prompt_open) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let was_open = state.model.default_browser.prompt_visible;
            state.model.default_browser.status = result.status;
            state.model.default_browser.making_default = false;
            state.model.default_browser.last_error = if result.failed {
                result.system_message.clone()
            } else {
                None
            };
            if !result.failed {
                state.model.default_browser.prompt_visible = false;
            }
            (state.model.default_browser.clone(), was_open)
        };

        self.bus.publish(Event::DefaultBrowserChanged { state: db_state });
        self.notify_default_browser_status_sink(result.status);
        if was_prompt_open && !result.failed {
            self.request_view(ViewRequest::DefaultBrowserPromptClose);
        }
        result
    }

    pub(super) fn handle_default_browser_command(&self, command: Command) -> CommandResult {
        match command {
            Command::DefaultBrowserCheck => {
                let _ = self.check_default_browser_sync();
                Ok(())
            }
            Command::DefaultBrowserSet => {
                let result = self.set_as_default_browser_sync();
                if result.failed {
                    let msg = result
                        .system_message
                        .unwrap_or_else(|| "Could not set Zendia as default browser".to_string());
                    self.toast(&msg);
                    return Err(CommandError::Failed(msg));
                }
                self.toast("Zendia is now your default browser");
                Ok(())
            }
            Command::DefaultBrowserDismissPrompt { dont_ask_again } => {
                let (db_state, updated_settings) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.default_browser.prompt_visible = false;
                    let settings = if dont_ask_again {
                        state.model.settings.check_default_browser = false;
                        Some(state.model.settings.clone())
                    } else {
                        None
                    };
                    (state.model.default_browser.clone(), settings)
                };
                if let Some(settings) = updated_settings {
                    self.bus.publish(Event::BrowserSettingsChanged { settings });
                }
                self.bus.publish(Event::DefaultBrowserChanged { state: db_state });
                self.request_view(ViewRequest::DefaultBrowserPromptClose);
                Ok(())
            }
            Command::DefaultBrowserShowPrompt => {
                let db_state = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.default_browser.prompt_visible = true;
                    state.model.default_browser.clone()
                };
                self.bus.publish(Event::DefaultBrowserChanged { state: db_state });
                self.request_view(ViewRequest::DefaultBrowserPromptOpen);
                Ok(())
            }
            other => Err(CommandError::UnknownCommand(other.name().to_string())),
        }
    }
}
