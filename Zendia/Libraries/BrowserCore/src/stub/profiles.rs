/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers for user profile management (`about:profiles`, Profile Manager dialog, Settings → General).

use super::StubBackend;
use crate::commands::{CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::profiles::{ProfileManagerState, ProfileSummary, ProfilesRegistry, active_profile, default_registry_roots};
use std::path::PathBuf;

impl StubBackend {
    /// Overrides the `(config_root, data_root)` roots used for profile registry operations (for isolated unit tests).
    pub fn set_profile_registry_roots(&self, config_root: PathBuf, data_root: PathBuf) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.profile_registry_roots = Some((config_root, data_root));
    }

    fn profile_roots(&self) -> Option<(PathBuf, PathBuf)> {
        let override_roots = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .profile_registry_roots
            .clone();
        override_roots.or_else(default_registry_roots)
    }

    /// Loads the profile registry from disk and publishes a fresh [`ProfileManagerState`] snapshot to views.
    pub fn refresh_profile_manager_state(&self) {
        let active = active_profile();
        let active_id = active.as_ref().map(|a| a.id.clone());
        let active_name = active
            .as_ref()
            .map(|a| a.name.clone())
            .unwrap_or_else(|| crate::profiles::DEFAULT_FIRST_PROFILE_NAME.to_string());
        let active_dir = active
            .as_ref()
            .map(|a| a.root_dir.to_string_lossy().into_owned())
            .or_else(|| crate::profiles::active_profile_dir().map(|p| p.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let temporary = active.as_ref().is_some_and(|a| a.temporary);

        let (profiles, start_with_last) = if let Some((cfg, data)) = self.profile_roots() {
            let reg = ProfilesRegistry::load_or_init(&cfg, &data);
            let list = reg
                .profiles
                .iter()
                .map(|entry| ProfileSummary::from_entry(entry, active_id.as_deref()))
                .collect();
            (list, reg.start_with_last_profile)
        } else {
            (Vec::new(), true)
        };

        let snapshot = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.profile_manager = ProfileManagerState {
                open: state.model.profile_manager.open,
                active_profile_id: active_id,
                active_profile_name: active_name,
                active_profile_dir: active_dir,
                temporary,
                start_with_last_profile: start_with_last,
                profiles,
                last_error: None,
            };
            state.model.profile_manager.clone()
        };
        self.bus.publish(Event::ProfileManagerChanged { state: snapshot });
    }

    pub(super) fn handle_profile_manager_open(&self) -> CommandResult {
        self.refresh_profile_manager_state();
        let snapshot = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.profile_manager.open = true;
            state.model.profile_manager.last_error = None;
            state.model.profile_manager.clone()
        };
        self.bus.publish(Event::ProfileManagerChanged { state: snapshot });
        self.request_view(ViewRequest::ProfileManagerOpen);
        Ok(())
    }

    pub(super) fn handle_profile_manager_close(&self) -> CommandResult {
        let snapshot = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.profile_manager.open = false;
            state.model.profile_manager.last_error = None;
            state.model.profile_manager.clone()
        };
        self.bus.publish(Event::ProfileManagerChanged { state: snapshot });
        self.request_view(ViewRequest::ProfileManagerClose);
        Ok(())
    }

    pub(super) fn handle_profile_create(&self, name: String, directory: Option<String>) -> CommandResult {
        let Some((cfg, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let custom_dir = directory.filter(|d| !d.trim().is_empty()).map(PathBuf::from);
        match reg.create_profile(&cfg, &data, &name, custom_dir) {
            Ok(_) => {
                self.refresh_profile_manager_state();
                Ok(())
            }
            Err(err) => {
                let snapshot = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.profile_manager.last_error = Some(err.clone());
                    state.model.profile_manager.clone()
                };
                self.bus.publish(Event::ProfileManagerChanged { state: snapshot });
                Err(CommandError::InvalidArgument {
                    command: "profiles.create".to_string(),
                    message: err,
                })
            }
        }
    }

    pub(super) fn handle_profile_rename(&self, profile_id: String, name: String) -> CommandResult {
        let Some((cfg, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        match reg.rename_profile(&cfg, &profile_id, &name) {
            Ok(updated) => {
                if let Some(mut active) = active_profile()
                    && active.id == updated.id
                {
                    active.name = updated.name;
                    crate::profiles::set_active_profile(active);
                }
                self.refresh_profile_manager_state();
                Ok(())
            }
            Err(err) => {
                let snapshot = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.profile_manager.last_error = Some(err.clone());
                    state.model.profile_manager.clone()
                };
                self.bus.publish(Event::ProfileManagerChanged { state: snapshot });
                Err(CommandError::InvalidArgument {
                    command: "profiles.rename".to_string(),
                    message: err,
                })
            }
        }
    }

    pub(super) fn handle_profile_delete(&self, profile_id: String, delete_files: bool) -> CommandResult {
        let Some((cfg, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let active_id = active_profile().map(|a| a.id);
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        match reg.delete_profile(&cfg, &profile_id, delete_files, active_id.as_deref()) {
            Ok(()) => {
                self.refresh_profile_manager_state();
                Ok(())
            }
            Err(err) => {
                let snapshot = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.profile_manager.last_error = Some(err.clone());
                    state.model.profile_manager.clone()
                };
                self.bus.publish(Event::ProfileManagerChanged { state: snapshot });
                Err(CommandError::InvalidArgument {
                    command: "profiles.delete".to_string(),
                    message: err,
                })
            }
        }
    }

    pub(super) fn handle_profile_set_default(&self, profile_id: String) -> CommandResult {
        let Some((cfg, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        reg.set_default(&cfg, &profile_id)
            .map_err(|err| CommandError::InvalidArgument {
                command: "profiles.set_default".to_string(),
                message: err,
            })?;
        self.refresh_profile_manager_state();
        Ok(())
    }

    pub(super) fn handle_profile_set_start_with_last(&self, enabled: bool) -> CommandResult {
        let Some((cfg, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        reg.set_start_with_last_profile(&cfg, enabled)
            .map_err(|err| CommandError::InvalidArgument {
                command: "profiles.set_start_with_last".to_string(),
                message: err,
            })?;
        self.refresh_profile_manager_state();
        Ok(())
    }

    pub(super) fn handle_profile_launch(&self, profile_id: String) -> CommandResult {
        let Some((cfg, data)) = self.profile_roots() else {
            return Err(CommandError::BackendUnavailable(
                "profile directory is unavailable".to_string(),
            ));
        };
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let Some(entry) = reg.find_by_id(&profile_id) else {
            return Err(CommandError::InvalidArgument {
                command: "profiles.launch".to_string(),
                message: format!("Profile `{profile_id}` was not found."),
            });
        };
        self.request_view(ViewRequest::ProfileLaunchRequested {
            profile_id: entry.id.clone(),
            root_dir: entry.path.to_string_lossy().into_owned(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::Command;

    #[test]
    fn core_profile_commands_create_rename_and_delete_profiles() {
        let base = std::env::temp_dir().join(format!(
            "zendia-stub-profiles-{}-{}",
            std::process::id(),
            crate::profiles::generate_salt()
        ));
        let cfg = base.join("cfg");
        let data = base.join("data");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&data).unwrap();

        let core = StubBackend::new();
        core.set_profile_registry_roots(cfg.clone(), data.clone());
        core.invoke(Command::ProfileManagerOpen).unwrap();
        assert!(core.model().profile_manager.open);
        assert_eq!(core.model().profile_manager.profiles.len(), 1);
        assert_eq!(core.model().profile_manager.profiles[0].name, "Default (release)");

        core.invoke(Command::ProfileCreate {
            name: "Work".to_string(),
            directory: None,
        })
        .unwrap();
        assert_eq!(core.model().profile_manager.profiles.len(), 2);
        let work_id = core.model().profile_manager.profiles[1].id.clone();

        core.invoke(Command::ProfileRename {
            profile_id: work_id.clone(),
            name: "Office".to_string(),
        })
        .unwrap();
        assert_eq!(core.model().profile_manager.profiles[1].name, "Office");

        core.invoke(Command::ProfileSetDefault {
            profile_id: work_id.clone(),
        })
        .unwrap();
        assert!(core.model().profile_manager.profiles[1].is_default);

        core.invoke(Command::ProfileSetStartWithLast { enabled: true }).unwrap();
        assert!(core.model().profile_manager.start_with_last_profile);

        core.invoke(Command::ProfileDelete {
            profile_id: work_id,
            delete_files: true,
        })
        .unwrap();
        assert_eq!(core.model().profile_manager.profiles.len(), 1);

        core.invoke(Command::ProfileManagerClose).unwrap();
        assert!(!core.model().profile_manager.open);

        let _ = std::fs::remove_dir_all(&base);
    }
}
