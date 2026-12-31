/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Handles the commands of onboarding, the Shield and browser import.

use super::import::unloaded_tab;
use super::{MAX_ESSENTIALS, StubBackend};
use crate::BrowserCore;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::model::{Essential, TabKind};
use crate::onboarding::{
    OnboardingMoment, OnboardingProfileRecord, OnboardingState, find_essential_preset, mark_of_site,
};

/// Two addresses of one site differ by at most these.
fn same_site(a: &str, b: &str) -> bool {
    let bare = |url: &str| url.trim().trim_end_matches('/').to_ascii_lowercase();
    bare(a) == bare(b)
}

impl StubBackend {
    /// Loads what's saved of onboarding, before any window opens. Without a record, the profile is new.
    pub fn apply_onboarding_profile(&self, record: Option<OnboardingProfileRecord>) {
        self.change_onboarding(|onboarding| match record {
            Some(record) => onboarding.apply_profile_record(&record),
            None => *onboarding = OnboardingState::first_run(),
        });
    }

    pub(super) fn handle_onboarding_command(&self, command: Command) -> CommandResult {
        match command {
            Command::OnboardingOpen => self.open_onboarding(|onboarding| {
                onboarding.active = true;
                if onboarding.moment == OnboardingMoment::End {
                    onboarding.moment = OnboardingMoment::Hello;
                }
            }),
            // Who has been through it before and leaves half way isn't met by it the next time.
            Command::OnboardingRestart => self.open_onboarding(|onboarding| {
                *onboarding = OnboardingState {
                    seen: onboarding.seen,
                    ..OnboardingState::first_run()
                };
            }),
            Command::OnboardingGoto { moment } => {
                self.change_onboarding(|onboarding| onboarding.moment = moment);
                Ok(())
            }
            Command::OnboardingSetSites { urls } => {
                let sites = urls
                    .iter()
                    .map(|url| {
                        find_essential_preset(url)
                            .map_or(url.trim(), |preset| preset.url)
                            .to_string()
                    })
                    .filter(|url| !url.is_empty())
                    .collect();
                self.change_onboarding(|onboarding| onboarding.sites = sites);
                Ok(())
            }
            Command::OnboardingSetAgent { agent_id } => self.handle_onboarding_set_agent(&agent_id),
            Command::OnboardingFinish => {
                self.pin_onboarding_sites();
                self.change_onboarding(|onboarding| {
                    onboarding.seen = true;
                    onboarding.moment = OnboardingMoment::End;
                });
                Ok(())
            }
            Command::OnboardingClose => {
                self.pin_onboarding_sites();
                self.change_onboarding(|onboarding| {
                    onboarding.seen = true;
                    onboarding.active = false;
                });
                self.request_view(ViewRequest::OnboardingClose);
                Ok(())
            }
            Command::ShieldSetEnabled { enabled } => self.handle_shield_set_enabled(enabled),
            Command::ImportStart { source_key, profile_id } => self.handle_import_start_real(source_key, profile_id),
            Command::ImportSetDefaultBrowser { enabled } => self.handle_import_set_default_browser(enabled),
            _ => unreachable!("non-onboarding command routed to handle_onboarding_command"),
        }
    }

    fn change_onboarding(&self, change: impl FnOnce(&mut OnboardingState)) {
        let state = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            change(&mut state.model.onboarding);
            state.model.onboarding.clone()
        };
        self.bus.publish(Event::OnboardingChanged { state });
    }

    fn open_onboarding(&self, change: impl FnOnce(&mut OnboardingState)) -> CommandResult {
        self.change_onboarding(change);
        self.request_view(ViewRequest::OnboardingOpen);
        if let Some(source) = self.current_agent_source() {
            let _ = source.refresh_agents();
        }
        Ok(())
    }

    /// The agent is used from now on, and gets ready before it's asked for anything.
    fn handle_onboarding_set_agent(&self, agent_id: &str) -> CommandResult {
        let found = {
            let state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state
                .model
                .agents
                .iter()
                .find(|agent| agent.available && crate::agent::same_agent_id(&agent.id.0, agent_id))
                .map(|agent| agent.id.clone())
        };
        let Some(agent_id) = found else {
            return Err(CommandError::TargetNotFound {
                command: "onboarding.set_agent".to_string(),
                target: format!("agent {agent_id}"),
            });
        };
        self.invoke(Command::AgentSelect {
            agent_id: Some(agent_id.clone()),
        })?;
        match self.current_agent_source() {
            Some(source) => source.ensure_connected(&agent_id),
            None => Ok(()),
        }
    }

    /// Pins the sites that were caught, which load when they're first opened. They're pinned once.
    fn pin_onboarding_sites(&self) {
        let pinned = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut pinned = false;
            for url in std::mem::take(&mut state.model.onboarding.sites) {
                let model = &state.model;
                let is_there = model
                    .essentials
                    .iter()
                    .filter_map(|essential| model.tab(essential.tab_id))
                    .any(|tab| same_site(&tab.url, &url));
                let order = model.essentials.len();
                if is_there || order >= MAX_ESSENTIALS {
                    continue;
                }
                let title = find_essential_preset(&url).map_or("", |preset| preset.name);
                let tab_id = state.alloc_unloaded_tab_id();
                let mut tab = unloaded_tab(tab_id, None, None, TabKind::Essential, title, &url);
                tab.favicon = mark_of_site(&url);
                state.model.tabs.push(tab);
                state.model.unloaded_tabs.insert(tab_id);
                state.model.pinned_urls.insert(tab_id, url);
                state.model.essentials.push(Essential { tab_id, order });
                pinned = true;
            }
            pinned
        };
        if pinned {
            self.bus.publish(Event::ModelReplaced);
        }
    }

    /// The Shield is uBlock Origin (`ZendiaUblock.setEnabled`): off removes it, on lets the UI install it again
    /// (`crate::ublock`). The choice is saved, so a removed uBlock stays removed.
    fn handle_shield_set_enabled(&self, enabled: bool) -> CommandResult {
        let installed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.model.shield_enabled = enabled;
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

    fn handle_import_set_default_browser(&self, enabled: bool) -> CommandResult {
        if enabled {
            let _ = self.set_as_default_browser_sync();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentId;
    use crate::model::WindowId;

    fn sees(events: &crate::events::Subscription, wanted: &ViewRequest) -> bool {
        let mut seen = false;
        while let Ok(event) = events.try_recv() {
            seen |= matches!(
                event,
                Event::ViewRequested { window: Some(WindowId(1)), request } if request == *wanted
            );
        }
        seen
    }

    #[test]
    fn the_sites_are_pinned_at_the_end_and_wait_to_be_opened() {
        let core = StubBackend::new();
        let events = core.subscribe();
        core.invoke_in(WindowId(1), Command::OnboardingRestart).unwrap();
        assert!(sees(&events, &ViewRequest::OnboardingOpen));
        assert!(core.model().onboarding.active);

        let before = core.model().essential_tabs().len();
        core.invoke(Command::OnboardingSetSites {
            urls: vec!["github".to_string(), "https://discord.com".to_string()],
        })
        .unwrap();
        assert_eq!(core.model().essential_tabs().len(), before);

        core.invoke_in(WindowId(1), Command::OnboardingFinish).unwrap();
        let model = core.model();
        assert!(model.onboarding.seen && model.onboarding.active);
        assert_eq!(model.onboarding.moment, OnboardingMoment::End);
        let essentials = model.essential_tabs();
        assert_eq!(essentials.len(), before + 2);
        let github = essentials.iter().find(|tab| tab.url == "https://github.com").unwrap();
        assert_eq!(
            (github.title.as_str(), github.favicon.as_deref()),
            ("GitHub", Some("site:github"))
        );
        assert!(model.unloaded_tabs.contains(&github.id));

        // Going back and finishing again, or leaving, pins nothing twice.
        core.invoke(Command::OnboardingSetSites {
            urls: vec!["https://github.com/".to_string()],
        })
        .unwrap();
        core.invoke_in(WindowId(1), Command::OnboardingClose).unwrap();
        assert!(sees(&events, &ViewRequest::OnboardingClose));
        assert_eq!(core.model().essential_tabs().len(), before + 2);
        assert!(core.model().onboarding.seen && !core.model().onboarding.active);
    }

    #[test]
    fn opening_it_goes_on_from_where_it_was_left() {
        let core = StubBackend::new();
        core.apply_onboarding_profile(None);
        assert!(core.model().onboarding.active);
        core.invoke(Command::OnboardingGoto {
            moment: OnboardingMoment::Apps,
        })
        .unwrap();
        core.invoke(Command::OnboardingClose).unwrap();
        core.invoke(Command::OnboardingOpen).unwrap();
        assert_eq!(core.model().onboarding.moment, OnboardingMoment::Apps);
        core.invoke(Command::OnboardingRestart).unwrap();
        assert_eq!(core.model().onboarding.moment, OnboardingMoment::Hello);
        assert!(core.model().onboarding.seen, "it was seen before");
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
        fn offer_package(&self, _: &std::path::Path) -> CommandResult {
            Ok(())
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
    fn the_real_window_lists_no_sample_extensions() {
        assert!(!StubBackend::new().model().extensions.is_empty());
        assert!(StubBackend::new_for_external_tabs().model().extensions.is_empty());
    }

    #[test]
    fn the_agent_chosen_is_used_and_gets_ready() {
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
            fn on_captcha_state_changed(&self, _: TabId, _: crate::agent_source::CaptchaStateUpdate) {}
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

        core.invoke(Command::OnboardingRestart).unwrap();
        assert!(*source.refreshed.lock().unwrap() >= 1);
        core.invoke(Command::OnboardingSetAgent {
            agent_id: "antigravity".to_string(),
        })
        .unwrap();
        assert_eq!(*source.selected.lock().unwrap(), vec![AgentId::new("antigravity")]);
        assert_eq!(*source.connected.lock().unwrap(), vec![AgentId::new("antigravity")]);

        // One that isn't installed can't be chosen.
        let codex = Command::OnboardingSetAgent {
            agent_id: "codex".to_string(),
        };
        assert!(core.invoke(codex).is_err());
        assert_eq!(source.selected.lock().unwrap().len(), 1);
    }
}
