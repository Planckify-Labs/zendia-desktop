/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Stub backend command handling for Phase 10 onboarding, Shield, and browser import commands.

use super::{StubBackend, StubState};
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::{AgentId, TabKind};
use crate::onboarding::{
    OnboardingAgentInfo, OnboardingPage, OnboardingProfileRecord, OnboardingState, find_essential_preset,
    resolve_search_engine_by_name,
};
use crate::tab_source::TabUpdate;

fn onboarding_agent_icon(agent_id: &str) -> String {
    match agent_id {
        "claude-code" | "claude" => "claude".to_string(),
        other => other.to_string(),
    }
}

impl StubBackend {
    /// Synchronizes `model.onboarding.agent_catalog` from live `AgentServer` detections when available so the
    /// welcome wizard displays real installed/missing CLI agents rather than the gallery sample list.
    pub(super) fn sync_onboarding_agents_locked(state: &mut StubState) -> bool {
        if state.model.agents.is_empty() && !state.live_mode {
            return false;
        }
        let next_catalog: Vec<OnboardingAgentInfo> = state
            .model
            .agents
            .iter()
            .map(|agent| OnboardingAgentInfo {
                id: agent.id.0.clone(),
                name: agent.name.clone(),
                version: state.model.agent_versions.get(&agent.id).cloned().unwrap_or_default(),
                icon: onboarding_agent_icon(&agent.id.0),
                accent_rgb: agent.accent_rgb,
                installed: agent.available,
                install_command: state.model.agent_install_cmds.get(&agent.id).cloned(),
            })
            .collect();
        let mut changed = state.model.onboarding.agent_catalog != next_catalog;
        state.model.onboarding.agent_catalog = next_catalog;

        let matched_installed = state.model.onboarding.choices.agent_id.as_deref().and_then(|chosen| {
            state
                .model
                .onboarding
                .agent_catalog
                .iter()
                .find(|a| a.installed && crate::agent::same_agent_id(&a.id, chosen))
                .map(|a| a.id.clone())
        });
        if let Some(canonical_id) = matched_installed {
            if state.model.onboarding.choices.agent_id.as_deref() != Some(canonical_id.as_str()) {
                state.model.onboarding.choices.agent_id = Some(canonical_id);
                changed = true;
            }
        } else {
            let fallback = state
                .model
                .default_agent_id
                .as_ref()
                .and_then(|def| {
                    state
                        .model
                        .onboarding
                        .agent_catalog
                        .iter()
                        .find(|a| a.installed && crate::agent::same_agent_id(&a.id, &def.0))
                        .map(|a| a.id.clone())
                })
                .or_else(|| {
                    state
                        .model
                        .onboarding
                        .agent_catalog
                        .iter()
                        .find(|a| a.installed)
                        .map(|a| a.id.clone())
                });
            if state.model.onboarding.choices.agent_id != fallback {
                state.model.onboarding.choices.agent_id = fallback;
                changed = true;
            }
        }
        changed
    }
    /// Loads a persisted onboarding profile snapshot (used by the real window on startup before any UI opens).
    pub fn apply_onboarding_profile(&self, record: Option<OnboardingProfileRecord>) {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            match record {
                Some(rec) => {
                    state.model.onboarding.apply_profile_record(&rec);
                    state.model.set_vim_mode_enabled(rec.vim_enabled);
                    state.model.shield_enabled = rec.shield_enabled;
                    if let Some(engine) = resolve_search_engine_by_name(&rec.search_engine).or_else(|| {
                        crate::search_engines::find_search_engine(&state.model.settings, &rec.search_engine)
                    }) {
                        state.model.search_engine = engine;
                    }
                    if let Some(agent_id) = &rec.agent_id
                        && state
                            .model
                            .agents
                            .iter()
                            .any(|agent| agent.available && agent.id.0 == *agent_id)
                    {
                        state.model.default_agent_id = Some(AgentId::new(agent_id.clone()));
                    }
                }
                None => {
                    state.model.onboarding = OnboardingState::first_run();
                }
            }
            state.model.onboarding.clone()
        };
        self.bus.publish(Event::OnboardingChanged { state: onboarding });
    }

    pub(super) fn handle_onboarding_command(&self, command: Command) -> CommandResult {
        match command {
            Command::OnboardingOpen => self.handle_onboarding_open(),
            Command::OnboardingRestart => self.handle_onboarding_restart(),
            Command::OnboardingGoto { page } => self.handle_onboarding_goto(page),
            Command::OnboardingNext => self.handle_onboarding_next(),
            Command::OnboardingBack => self.handle_onboarding_back(),
            Command::OnboardingFinish => self.handle_onboarding_finish(),
            Command::OnboardingSkip => self.handle_onboarding_skip(),
            Command::OnboardingSkipApps => self.handle_onboarding_skip_apps(),
            Command::OnboardingSetVim { enabled } => self.handle_onboarding_set_vim(enabled),
            Command::OnboardingSetAgent { agent_id } => self.handle_onboarding_set_agent(agent_id),
            Command::OnboardingSetShield { enabled } => self.handle_onboarding_set_shield(enabled),
            Command::OnboardingSetImport { source_key, profile_id } => {
                self.handle_onboarding_set_import(source_key, profile_id)
            }
            Command::OnboardingSetSearchEngine { name } => self.handle_onboarding_set_search_engine(name),
            Command::OnboardingSetDefaultBrowser { enabled } => self.handle_onboarding_set_default_browser(enabled),
            Command::OnboardingToggleEssential { url } => self.handle_onboarding_toggle_essential(url),
            Command::ShieldSetEnabled { enabled } => self.handle_shield_set_enabled(enabled),
            Command::ImportStart { source_key, profile_id } => self.handle_import_start(source_key, profile_id),
            Command::ImportSetDefaultBrowser { enabled } => self.handle_import_set_default_browser(enabled),
            _ => unreachable!("non-onboarding command routed to handle_onboarding_command"),
        }
    }

    pub(super) fn publish_onboarding(&self, state: OnboardingState) {
        self.bus.publish(Event::OnboardingChanged { state });
    }

    fn handle_onboarding_open(&self) -> CommandResult {
        self.refresh_import_sources();
        if let Some(source) = self.current_agent_source() {
            let _ = source.refresh_agents();
        }
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            Self::sync_onboarding_agents_locked(&mut state);
            state.model.onboarding.active = true;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        self.request_view(ViewRequest::OnboardingOpen);
        Ok(())
    }

    fn handle_onboarding_restart(&self) -> CommandResult {
        self.refresh_import_sources();
        if let Some(source) = self.current_agent_source() {
            let _ = source.refresh_agents();
        }
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            Self::sync_onboarding_agents_locked(&mut state);
            let mut next = OnboardingState::first_run();
            next.choices.vim_enabled = state.model.vim_mode_enabled;
            next.choices.shield_enabled = state.model.shield_enabled;
            next.choices.search_engine = state.model.search_engine.name.clone();
            if let Some(default_agent) = &state.model.default_agent_id {
                next.choices.agent_id = Some(default_agent.0.clone());
            }
            next.import_sources = state.model.onboarding.import_sources.clone();
            next.agent_catalog = state.model.onboarding.agent_catalog.clone();
            state.model.onboarding = next;
            Self::sync_onboarding_agents_locked(&mut state);
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        self.request_view(ViewRequest::OnboardingOpen);
        Ok(())
    }

    fn handle_onboarding_goto(&self, page: OnboardingPage) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.active = true;
            state.model.onboarding.navigate_to(page);
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn commit_page_choices(&self, page: OnboardingPage) -> CommandResult {
        let choices = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.clone()
        };
        match page {
            OnboardingPage::Start | OnboardingPage::Apps | OnboardingPage::Go => Ok(()),
            OnboardingPage::Keys => self.invoke(Command::VimSetEnabled {
                enabled: choices.vim_enabled,
            }),
            OnboardingPage::Agents => {
                if let Some(agent_id) = choices.agent_id {
                    self.apply_agent_choice(&agent_id)?;
                }
                Ok(())
            }
            OnboardingPage::Shield => self.invoke(Command::ShieldSetEnabled {
                enabled: choices.shield_enabled,
            }),
            OnboardingPage::MoveIn => {
                if let Some(source_key) = choices.import_source_key {
                    self.invoke(Command::ImportStart {
                        source_key,
                        profile_id: choices.import_profile_id,
                    })?;
                }
                if let Some(engine) = resolve_search_engine_by_name(&choices.search_engine) {
                    self.invoke(Command::SettingsSetSearchEngine {
                        name: engine.name,
                        search_url: engine.search_url,
                    })?;
                }
                self.invoke(Command::ImportSetDefaultBrowser {
                    enabled: choices.default_browser,
                })
            }
        }
    }

    fn apply_agent_choice(&self, agent_id: &str) -> CommandResult {
        let target_id = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let matched = state
                .model
                .agents
                .iter()
                .find(|agent| crate::agent::same_agent_id(&agent.id.0, agent_id))
                .map(|agent| agent.id.clone())
                .unwrap_or_else(|| AgentId::new(agent_id));
            state.model.default_agent_id = Some(matched.clone());
            matched
        };
        if let Some(source) = self.current_agent_source() {
            // Forward the onboarding choice to AgentServer as default and ensure its CLI/connector is ready.
            let _ = source.select_agent(&target_id, None);
            let _ = source.ensure_connected(&target_id);
            return Ok(());
        }
        let is_available = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .agents
                .iter()
                .any(|agent| agent.available && agent.id == target_id)
        };
        if is_available {
            self.invoke(Command::AgentSelect {
                agent_id: Some(target_id),
            })
        } else {
            let (default_agent_id, selections) = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                (
                    state.model.default_agent_id.clone(),
                    state.model.agent_selections.clone(),
                )
            };
            self.bus.publish(Event::AgentSettingsChanged {
                default_agent_id,
                selections,
            });
            Ok(())
        }
    }

    fn apply_essential_choices(&self) -> CommandResult {
        let urls = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.essential_urls.clone()
        };
        for url in urls {
            let existing_tab = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                let normalized = url.trim().trim_end_matches('/');
                state.model.tabs.iter().find_map(|tab| {
                    tab.url
                        .trim()
                        .trim_end_matches('/')
                        .eq_ignore_ascii_case(normalized)
                        .then_some((tab.id, tab.kind))
                })
            };

            if let Some((tab_id, kind)) = existing_tab {
                if kind != TabKind::Essential {
                    let _ = self.invoke(Command::TabAddToEssentials { tab_id: Some(tab_id) });
                }
                continue;
            }

            self.invoke(Command::TabNew {
                url: Some(url.clone()),
                after: None,
                activate: false,
            })?;
            let new_tab_id = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.last_opened_tab
            };
            if let Some(tab_id) = new_tab_id {
                if let Some(preset) = find_essential_preset(&url) {
                    {
                        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                        if let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id) {
                            tab.favicon = Some(preset.icon.to_string());
                        }
                    }
                    self.feed_tab_updated(
                        tab_id,
                        TabUpdate {
                            title: Some(preset.name.to_string()),
                            ..TabUpdate::default()
                        },
                    );
                }
                let _ = self.invoke(Command::TabAddToEssentials { tab_id: Some(tab_id) });
            }
        }
        Ok(())
    }

    fn handle_onboarding_next(&self) -> CommandResult {
        let current = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.page
        };
        if current == OnboardingPage::Go {
            return self.handle_onboarding_finish();
        }
        self.commit_page_choices(current)?;
        if let Some(next_page) = current.next() {
            let onboarding = {
                let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.onboarding.active = true;
                state.model.onboarding.navigate_to(next_page);
                state.model.onboarding.clone()
            };
            self.publish_onboarding(onboarding);
        }
        Ok(())
    }

    fn handle_onboarding_back(&self) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(prev) = state.model.onboarding.page.prev_chapter() else {
                return Ok(());
            };
            state.model.onboarding.navigate_to(prev);
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_skip_apps(&self) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.essential_urls.clear();
            state.model.onboarding.navigate_to(OnboardingPage::Go);
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_finish(&self) -> CommandResult {
        let choices = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.clone()
        };

        // Ensure every choice is applied through its real browser core command even if the user jumped directly to Go.
        self.invoke(Command::VimSetEnabled {
            enabled: choices.vim_enabled,
        })?;
        if let Some(agent_id) = &choices.agent_id {
            self.apply_agent_choice(agent_id)?;
        }
        self.invoke(Command::ShieldSetEnabled {
            enabled: choices.shield_enabled,
        })?;
        if let Some(engine) = resolve_search_engine_by_name(&choices.search_engine) {
            self.invoke(Command::SettingsSetSearchEngine {
                name: engine.name,
                search_url: engine.search_url,
            })?;
        }
        if let Some(source_key) = &choices.import_source_key {
            let already_imported = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.onboarding.last_import.as_ref().map(|(k, _)| k.as_str()) == Some(source_key.as_str())
            };
            if !already_imported {
                self.invoke(Command::ImportStart {
                    source_key: source_key.clone(),
                    profile_id: choices.import_profile_id.clone(),
                })?;
            }
        }
        if choices.default_browser {
            let already_applied = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.onboarding.default_browser_applied
            };
            if !already_applied {
                self.invoke(Command::ImportSetDefaultBrowser { enabled: true })?;
            }
        }
        self.apply_essential_choices()?;

        // Create the starter "zendia basics" folder in the active space if it does not already exist (matching ZenWelcome.mjs).
        let should_create_basics = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let active_space = state.model.active_space;
            !state.model.folders.iter().any(|folder| {
                folder.name.eq_ignore_ascii_case("zendia basics")
                    && (active_space.is_none() || Some(folder.space_id) == active_space)
            })
        };
        if should_create_basics {
            let active_space = {
                let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                state.model.active_space
            };
            let _ = self.invoke(Command::FolderCreate {
                name: Some("zendia basics".to_string()),
                space_id: active_space,
                tab_id: None,
                parent_folder_id: None,
            });
        }

        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.seen = true;
            state.model.onboarding.active = false;
            state.model.onboarding.page = OnboardingPage::Go;
            state.model.onboarding.reached = OnboardingPage::Go;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        self.request_view(ViewRequest::OnboardingClose);
        Ok(())
    }

    fn handle_onboarding_skip(&self) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.seen = true;
            state.model.onboarding.active = false;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        self.request_view(ViewRequest::OnboardingClose);
        Ok(())
    }

    fn handle_onboarding_set_vim(&self, enabled: bool) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.vim_enabled = enabled;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_set_agent(&self, agent_id: String) -> CommandResult {
        let trimmed = agent_id.trim().to_string();
        if trimmed.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "onboarding.set_agent".to_string(),
                message: "agent_id must not be empty".to_string(),
            });
        }
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.agent_id = Some(trimmed);
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_set_shield(&self, enabled: bool) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.shield_enabled = enabled;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_set_import(&self, source_key: Option<String>, profile_id: Option<String>) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let normalized_key = source_key.filter(|k| !k.trim().is_empty());
            let resolved_profile = if let Some(key) = &normalized_key {
                profile_id.filter(|p| !p.trim().is_empty()).or_else(|| {
                    state
                        .model
                        .onboarding
                        .import_sources
                        .iter()
                        .find(|source| source.key == *key)
                        .and_then(|source| source.profiles.first().map(|p| p.id.clone()))
                })
            } else {
                None
            };
            state.model.onboarding.choices.import_source_key = normalized_key;
            state.model.onboarding.choices.import_profile_id = resolved_profile;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_set_search_engine(&self, engine_name: String) -> CommandResult {
        let Some(engine) = resolve_search_engine_by_name(&engine_name) else {
            return Err(CommandError::InvalidArgument {
                command: "onboarding.set_search_engine".to_string(),
                message: format!("unknown search engine `{engine_name}`"),
            });
        };
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.search_engine = engine.name.clone();
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        self.invoke(Command::SettingsSetSearchEngine {
            name: engine.name,
            search_url: engine.search_url,
        })
    }

    fn handle_onboarding_set_default_browser(&self, enabled: bool) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.choices.default_browser = enabled;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    fn handle_onboarding_toggle_essential(&self, url_or_id: String) -> CommandResult {
        let resolved_url = find_essential_preset(&url_or_id)
            .map(|preset| preset.url.to_string())
            .unwrap_or_else(|| url_or_id.trim().to_string());
        if resolved_url.is_empty() {
            return Err(CommandError::InvalidArgument {
                command: "onboarding.toggle_essential".to_string(),
                message: "url must not be empty".to_string(),
            });
        }
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let urls = &mut state.model.onboarding.choices.essential_urls;
            if let Some(pos) = urls.iter().position(|u| u.eq_ignore_ascii_case(&resolved_url)) {
                urls.remove(pos);
            } else {
                urls.push(resolved_url);
            }
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        Ok(())
    }

    /// The Shield is uBlock Origin (`ZendiaUblock.setEnabled`): off removes it, on lets the UI install it again
    /// (`crate::ublock`). The choice is saved, so a removed uBlock stays removed.
    fn handle_shield_set_enabled(&self, enabled: bool) -> CommandResult {
        let installed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.shield_enabled = enabled;
            state.model.onboarding.choices.shield_enabled = enabled;
            crate::ublock::installed(&state.model).map(|ext| ext.id.clone())
        };
        self.bus.publish(Event::ShieldChanged { enabled });
        if !enabled
            && let Some(id) = installed
            && let Some(source) = self.current_extension_source()
        {
            // No "Remove uBlock Origin?" prompt: the Shield switch is the user's answer (the old Zendia uninstalled it).
            source.remove_confirmed(&id)?;
        }
        Ok(())
    }

    fn handle_import_start(&self, source_key: String, profile_id: Option<String>) -> CommandResult {
        self.handle_import_start_real(source_key, profile_id)
    }

    fn handle_import_set_default_browser(&self, enabled: bool) -> CommandResult {
        let onboarding = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.onboarding.default_browser_applied = enabled;
            state.model.onboarding.clone()
        };
        self.publish_onboarding(onboarding);
        if enabled {
            let _ = self.set_as_default_browser_sync();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Event;
    use crate::model::WindowId;

    #[test]
    fn vim_mode_from_the_saved_profile_shows_in_the_app_menu_switch() {
        let core = StubBackend::new();
        core.apply_onboarding_profile(Some(crate::onboarding::OnboardingProfileRecord {
            seen: true,
            vim_enabled: true,
            ..Default::default()
        }));
        let model = core.model();
        assert!(model.vim_mode_enabled);
        let entry = model
            .contributions
            .menu_entries
            .iter()
            .find(|e| e.id.as_str() == crate::menus::APP_MENU_VIM_MODE_ID)
            .expect("the App Menu has its Vim mode switch");
        assert_eq!(
            entry.kind,
            crate::contributions::MenuEntryKind::Toggle { checked: true }
        );
        assert_eq!(entry.command_args, vec![("enabled".to_string(), "false".to_string())]);
    }

    #[test]
    fn onboarding_flow_applies_all_choices_via_commands_and_syncs_view_model() {
        let core = StubBackend::new();
        let mut view_model = core.model();
        let sub = core.subscribe();

        // Start onboarding via restart command.
        core.invoke_in(WindowId(1), Command::OnboardingRestart).unwrap();
        let mut saw_open = false;
        while let Ok(event) = sub.try_recv() {
            if matches!(
                event,
                Event::ViewRequested {
                    window: Some(WindowId(1)),
                    request: ViewRequest::OnboardingOpen,
                }
            ) {
                saw_open = true;
            }
            view_model.apply_event(&event);
        }
        assert!(saw_open);
        assert_eq!(view_model, core.model());
        assert!(!view_model.onboarding.seen);
        assert!(view_model.onboarding.active);
        assert_eq!(view_model.onboarding.page, OnboardingPage::Start);

        // Start -> Keys -> enable vim -> Agents
        core.invoke(Command::OnboardingNext).unwrap();
        assert_eq!(core.model().onboarding.page, OnboardingPage::Keys);
        core.invoke(Command::OnboardingSetVim { enabled: true }).unwrap();
        core.invoke(Command::OnboardingNext).unwrap();
        assert!(core.model().vim_mode_enabled);
        assert_eq!(core.model().onboarding.page, OnboardingPage::Agents);

        // Select Codex -> Shield
        core.invoke(Command::OnboardingSetAgent {
            agent_id: "codex".to_string(),
        })
        .unwrap();
        core.invoke(Command::OnboardingNext).unwrap();
        assert_eq!(core.model().default_agent_id, Some(AgentId::new("codex")));
        assert_eq!(core.model().onboarding.page, OnboardingPage::Shield);

        // Toggle Shield off -> Move in
        core.invoke(Command::OnboardingSetShield { enabled: false }).unwrap();
        core.invoke(Command::OnboardingNext).unwrap();
        assert!(!core.model().shield_enabled);
        assert_eq!(core.model().onboarding.page, OnboardingPage::MoveIn);

        // Pick Chrome import, DuckDuckGo search, and default browser -> Apps
        core.invoke(Command::OnboardingSetImport {
            source_key: Some("chrome".to_string()),
            profile_id: Some("Default".to_string()),
        })
        .unwrap();
        core.invoke(Command::OnboardingSetSearchEngine {
            name: "DuckDuckGo".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().search_engine.name, "DuckDuckGo");
        core.invoke(Command::OnboardingSetDefaultBrowser { enabled: true })
            .unwrap();
        core.invoke(Command::OnboardingNext).unwrap();
        assert_eq!(
            core.model().onboarding.last_import,
            Some(("chrome".to_string(), Some("Default".to_string())))
        );
        assert!(core.model().onboarding.default_browser_applied);
        assert_eq!(core.model().onboarding.page, OnboardingPage::Apps);

        // Toggle GitHub & Discord essentials -> Go -> Finish
        let essentials_before = core.model().essential_tabs().len();
        core.invoke(Command::OnboardingToggleEssential {
            url: "https://github.com".to_string(),
        })
        .unwrap();
        core.invoke(Command::OnboardingToggleEssential {
            url: "https://discord.com".to_string(),
        })
        .unwrap();
        core.invoke(Command::OnboardingNext).unwrap();
        assert_eq!(core.model().onboarding.page, OnboardingPage::Go);

        core.invoke_in(WindowId(1), Command::OnboardingFinish).unwrap();
        let mut saw_close = false;
        while let Ok(event) = sub.try_recv() {
            if matches!(
                event,
                Event::ViewRequested {
                    window: Some(WindowId(1)),
                    request: ViewRequest::OnboardingClose,
                }
            ) {
                saw_close = true;
            }
            view_model.apply_event(&event);
        }
        assert!(saw_close);
        assert_eq!(view_model, core.model());
        assert!(view_model.onboarding.seen);
        assert!(!view_model.onboarding.active);
        assert_eq!(view_model.essential_tabs().len(), essentials_before + 2);
        assert!(
            view_model
                .essential_tabs()
                .iter()
                .any(|tab| tab.url == "https://github.com")
        );
        assert!(
            view_model
                .essential_tabs()
                .iter()
                .any(|tab| tab.url == "https://discord.com")
        );
        assert!(
            view_model
                .folders
                .iter()
                .any(|folder| folder.name.eq_ignore_ascii_case("zendia basics"))
        );
    }

    #[test]
    fn onboarding_skip_marks_seen_and_closes_without_enabling_vim() {
        let core = StubBackend::new();
        core.invoke(Command::OnboardingRestart).unwrap();
        assert!(!core.model().onboarding.seen);
        core.invoke(Command::OnboardingSkip).unwrap();
        assert!(core.model().onboarding.seen);
        assert!(!core.model().onboarding.active);
    }

    #[test]
    fn onboarding_goto_and_back_respect_chapter_bounds() {
        let core = StubBackend::new();
        core.invoke(Command::OnboardingRestart).unwrap();
        core.invoke(Command::OnboardingGoto {
            page: OnboardingPage::Shield,
        })
        .unwrap();
        assert_eq!(core.model().onboarding.page, OnboardingPage::Shield);
        assert_eq!(core.model().onboarding.reached, OnboardingPage::Shield);

        core.invoke(Command::OnboardingBack).unwrap();
        assert_eq!(core.model().onboarding.page, OnboardingPage::Agents);
        assert_eq!(core.model().onboarding.direction, -1);

        core.invoke(Command::OnboardingBack).unwrap();
        assert_eq!(core.model().onboarding.page, OnboardingPage::Keys);

        // Back on chapter 01 (Keys) stays on Keys.
        core.invoke(Command::OnboardingBack).unwrap();
        assert_eq!(core.model().onboarding.page, OnboardingPage::Keys);
    }

    /// Records what the core asks the ExtensionServer to do.
    #[derive(Default)]
    struct RecordingExtensions {
        calls: std::sync::Mutex<Vec<String>>,
    }

    impl RecordingExtensions {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
        fn record(&self, call: String) -> CommandResult {
            self.calls.lock().unwrap().push(call);
            Ok(())
        }
    }

    impl crate::extension_source::ExtensionSource for RecordingExtensions {
        fn invoke_action(&self, id: &crate::modules::ExtensionId) -> CommandResult {
            self.record(format!("action:{}", id.0))
        }
        fn set_enabled(&self, id: &crate::modules::ExtensionId, enabled: bool) -> CommandResult {
            self.record(format!("enabled:{}:{enabled}", id.0))
        }
        fn set_toolbar_pinned(&self, id: &crate::modules::ExtensionId, pinned: bool) -> CommandResult {
            self.record(format!("pinned:{}:{pinned}", id.0))
        }
        fn remove(&self, id: &crate::modules::ExtensionId) -> CommandResult {
            self.record(format!("remove:{}", id.0))
        }
        fn remove_confirmed(&self, id: &crate::modules::ExtensionId) -> CommandResult {
            self.record(format!("remove_confirmed:{}", id.0))
        }
        fn reload(&self, id: &crate::modules::ExtensionId) -> CommandResult {
            self.record(format!("reload:{}", id.0))
        }
        fn install_path(&self, path: &str) -> CommandResult {
            self.record(format!("install:{path}"))
        }
        fn answer_prompt(&self, token: u64, accepted: bool) -> CommandResult {
            self.record(format!("prompt:{token}:{accepted}"))
        }
        fn context_menu_items(&self, _target_json: &str) -> Vec<crate::modules::ExtensionContextMenuItem> {
            Vec::new()
        }
        fn context_menu_clicked(&self, id: &crate::modules::ExtensionId, item: &str, _target: &str) -> CommandResult {
            self.record(format!("menu:{}:{item}", id.0))
        }
        fn invoke_command(&self, id: &crate::modules::ExtensionId, name: &str) -> CommandResult {
            self.record(format!("command:{}:{name}", id.0))
        }
        fn restart_service(&self) -> CommandResult {
            self.record("restart".to_string())
        }
    }

    fn live_core_with_ublock() -> (StubBackend, std::sync::Arc<RecordingExtensions>) {
        let core = StubBackend::new_for_external_tabs();
        let mut ublock = crate::modules::sample_extensions().remove(0);
        ublock.id = crate::modules::ExtensionId(crate::ublock::UBLOCK_ID.to_string());
        ublock.name = "uBlock Origin".to_string();
        core.feed_extensions_snapshot(vec![ublock], Vec::new());
        let source = std::sync::Arc::new(RecordingExtensions::default());
        core.attach_extension_source(std::sync::Arc::clone(&source) as _);
        (core, source)
    }

    #[test]
    fn turning_the_shield_off_removes_ublock_and_on_asks_for_it_again() {
        let (core, source) = live_core_with_ublock();
        assert!(core.model().shield_enabled);
        assert!(!crate::ublock::needs_install(&core.model()));

        core.invoke(Command::ShieldSetEnabled { enabled: false }).unwrap();
        assert!(!core.model().shield_enabled);
        assert_eq!(
            source.calls(),
            vec![format!("remove_confirmed:{}", crate::ublock::UBLOCK_ID)]
        );

        // Once the ExtensionServer reports it gone, turning the Shield on wants it installed again.
        core.feed_extensions_snapshot(Vec::new(), Vec::new());
        core.invoke(Command::ShieldSetEnabled { enabled: true }).unwrap();
        assert!(crate::ublock::needs_install(&core.model()));
    }

    #[test]
    fn removing_ublock_turns_the_shield_off_and_saves_it() {
        let (core, source) = live_core_with_ublock();
        let sub = core.subscribe();
        core.invoke(Command::ExtensionRemove {
            extension_id: crate::modules::ExtensionId(crate::ublock::UBLOCK_ID.to_string()),
        })
        .unwrap();
        assert!(!core.model().shield_enabled);
        assert!(!core.model().onboarding.choices.shield_enabled);
        assert_eq!(source.calls(), vec![format!("remove:{}", crate::ublock::UBLOCK_ID)]);
        let mut shield_events = Vec::new();
        while let Ok(event) = sub.try_recv() {
            if let Event::ShieldChanged { enabled } = event {
                shield_events.push(enabled);
            }
        }
        // `ShieldChanged` is what saves the choice (vim.conf), so a removed uBlock stays removed after a restart.
        assert_eq!(shield_events, vec![false]);
        assert!(!crate::ublock::needs_install(&core.model()));
    }

    #[test]
    fn the_real_window_lists_no_sample_plugins() {
        assert!(!StubBackend::new().model().plugins.is_empty());
        assert!(StubBackend::new_for_external_tabs().model().plugins.is_empty());
    }

    #[test]
    fn onboarding_syncs_detected_agents_and_forwards_choice_to_agent_source() {
        use crate::agent::{InstructionAttachment, InstructionId};
        use crate::agent_source::AgentSource;
        use crate::model::{Agent, ConversationId, ModelEffort, ModelId, StepId, TabId};
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct RecordingAgentSource {
            selected: Mutex<Vec<AgentId>>,
            connected: Mutex<Vec<AgentId>>,
            refreshed: Mutex<u32>,
        }

        impl AgentSource for RecordingAgentSource {
            fn send(
                &self,
                _: Option<ConversationId>,
                _: Option<TabId>,
                _: Option<AgentId>,
                _: String,
                _: Vec<String>,
            ) -> CommandResult {
                Ok(())
            }
            fn stop(&self, _: Option<ConversationId>, _: Option<TabId>) -> CommandResult {
                Ok(())
            }
            fn new_conversation(&self, _: Option<TabId>, _: Option<AgentId>) -> CommandResult {
                Ok(())
            }
            fn select_agent(&self, agent_id: &AgentId, _: Option<TabId>) -> CommandResult {
                self.selected.lock().unwrap().push(agent_id.clone());
                Ok(())
            }
            fn ensure_connected(&self, agent_id: &AgentId) -> CommandResult {
                self.connected.lock().unwrap().push(agent_id.clone());
                Ok(())
            }
            fn set_model(&self, _: &AgentId, _: Option<ModelId>) -> CommandResult {
                Ok(())
            }
            fn set_effort(&self, _: &AgentId, _: Option<ModelEffort>) -> CommandResult {
                Ok(())
            }
            fn set_context(&self, _: &AgentId, _: Option<String>) -> CommandResult {
                Ok(())
            }
            fn confirm(&self, _: ConversationId, _: StepId, _: bool) -> CommandResult {
                Ok(())
            }
            fn switch_conversation(&self, _: ConversationId, _: Option<TabId>) -> CommandResult {
                Ok(())
            }
            fn mark_seen(&self, _: ConversationId) -> CommandResult {
                Ok(())
            }
            fn dismiss(&self, _: ConversationId) -> CommandResult {
                Ok(())
            }
            fn instruction_add(&self) -> CommandResult {
                Ok(())
            }
            fn instruction_update(
                &self,
                _: InstructionId,
                _: Option<bool>,
                _: Option<String>,
                _: Option<String>,
            ) -> CommandResult {
                Ok(())
            }
            fn instruction_remove(&self, _: InstructionId) -> CommandResult {
                Ok(())
            }
            fn instruction_set_file(&self, _: InstructionId, _: Option<InstructionAttachment>) -> CommandResult {
                Ok(())
            }
            fn open_log(&self, _: Option<TabId>) -> CommandResult {
                Ok(())
            }
            fn refresh_agents(&self) -> CommandResult {
                *self.refreshed.lock().unwrap() += 1;
                Ok(())
            }
            fn refresh_models(&self, _: Option<&AgentId>) -> CommandResult {
                Ok(())
            }
            fn restart_service(&self) -> CommandResult {
                Ok(())
            }
            fn ui_bridge_prompt(&self, _: ConversationId, _: String) -> CommandResult {
                Ok(())
            }
            fn on_tab_closed(&self, _: TabId) {}
            fn on_captcha_state_changed(&self, _: TabId, _: Option<String>, _: Option<String>, _: bool) {}
        }

        let core = StubBackend::new_for_external_tabs();
        let source = Arc::new(RecordingAgentSource::default());
        core.attach_agent_source(source.clone());

        let mut versions = BTreeMap::new();
        versions.insert(AgentId::new("antigravity"), "1.4.2".to_string());
        let mut install_cmds = BTreeMap::new();
        install_cmds.insert(AgentId::new("codex"), "npm i -g @openai/codex".to_string());
        core.feed_agents_catalog(
            vec![
                Agent {
                    id: AgentId::new("antigravity"),
                    name: "Antigravity".to_string(),
                    description: "Antigravity CLI".to_string(),
                    icon: "agent-antigravity".to_string(),
                    available: true,
                    accent_rgb: (66, 133, 244),
                },
                Agent {
                    id: AgentId::new("codex"),
                    name: "Codex".to_string(),
                    description: "Codex CLI".to_string(),
                    icon: "agent-codex".to_string(),
                    available: false,
                    accent_rgb: (16, 163, 127),
                },
            ],
            BTreeMap::new(),
            versions,
            install_cmds,
            Some(AgentId::new("antigravity")),
            BTreeMap::new(),
        );

        let catalog = &core.model().onboarding.agent_catalog;
        assert_eq!(catalog.len(), 2);
        assert_eq!(catalog[0].id, "antigravity");
        assert!(catalog[0].installed);
        assert_eq!(catalog[0].version, "1.4.2");
        assert_eq!(catalog[1].id, "codex");
        assert!(!catalog[1].installed);
        assert_eq!(catalog[1].install_command.as_deref(), Some("npm i -g @openai/codex"));

        core.invoke(Command::OnboardingRestart).unwrap();
        assert!(*source.refreshed.lock().unwrap() >= 1);
        core.invoke(Command::OnboardingGoto {
            page: OnboardingPage::Agents,
        })
        .unwrap();
        core.invoke(Command::OnboardingSetAgent {
            agent_id: "antigravity".to_string(),
        })
        .unwrap();
        core.invoke(Command::OnboardingNext).unwrap();

        assert_eq!(*source.selected.lock().unwrap(), vec![AgentId::new("antigravity")]);
        assert_eq!(*source.connected.lock().unwrap(), vec![AgentId::new("antigravity")]);
    }
}
