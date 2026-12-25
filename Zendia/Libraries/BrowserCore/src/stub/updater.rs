/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers for the cross-platform application updater (`app.check_updates`, `app.download_update`,
//! `app.restart_to_update`, `app.dismiss_update_prompt`) and post-update notifications (`ZenUpdates.mjs`).

use super::StubBackend;
use crate::commands::{CommandError, CommandResult};
use crate::events::Event;
use crate::menus::AboutUpdateStatus;
use crate::updater::{
    AvailableRelease, PreparedInstall, ProfileUpdateState, RelaunchSpec, UpdateBackend, UpdateError, UpdatePromptKind,
    UpdaterState, evaluate_post_update_notification, format_transfer_total, is_newer_version, remove_old_downloads,
    resolve_release_from_feed,
};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Hook invoked once the updater has applied a prepared update and needs the UI process to flush state and relaunch.
pub type UpdateRestartHook = Arc<dyn Fn(RelaunchSpec) + Send + Sync>;

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl StubBackend {
    /// Attaches the platform [`UpdateBackend`] (e.g. [`LinuxUpdateBackend`](crate::updater::LinuxUpdateBackend)).
    pub fn attach_update_backend(&self, backend: Arc<dyn UpdateBackend>) {
        let kind = backend.install_kind();
        let current_version = backend.current_version();
        let policy_disabled = backend.is_disabled_by_policy();
        let managed_by_os = kind.is_managed_by_os();

        *self.update_backend.lock().unwrap_or_else(|e| e.into_inner()) = backend;

        let (updater_state, initial_status) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.updater.install_kind_label = kind.label().to_string();
            state.model.updater.managed_by_os = managed_by_os;
            state.model.updater.current_version = current_version;
            if let Some(dir) = crate::profiles::active_profile_dir() {
                state.model.updater.last_checked_unix = ProfileUpdateState::load(&dir).last_check_unix;
            }
            let status = if policy_disabled {
                AboutUpdateStatus::Blocked {
                    message: "Updates are disabled by your organization".to_string(),
                    learn_more_url: None,
                }
            } else if managed_by_os {
                AboutUpdateStatus::Blocked {
                    message: "Updates are managed by your operating system".to_string(),
                    learn_more_url: None,
                }
            } else {
                AboutUpdateStatus::NeverChecked
            };
            state.model.about_update_status = status.clone();
            (state.model.updater.clone(), status)
        };
        self.bus.publish(Event::UpdaterStateChanged { state: updater_state });
        self.bus
            .publish(Event::AboutUpdateStatusChanged { status: initial_status });
    }

    /// Returns the currently attached [`UpdateBackend`].
    pub fn update_backend(&self) -> Arc<dyn UpdateBackend> {
        self.update_backend.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Registers the restart hook used by `UI/Freya` to save sessions, exit cleanly, and relaunch the updated binary.
    pub fn attach_update_restart_hook(&self, hook: UpdateRestartHook) {
        *self.update_restart_hook.lock().unwrap_or_else(|e| e.into_inner()) = Some(hook);
    }

    /// Checks whether this profile just launched on a newer version and, if so, pushes Zen's `"Update Complete!"`
    /// sidebar notification (`ZenUpdates.mjs`).
    pub fn check_post_update_notification_for_profile(&self, profile_dir: &Path, simulated_previous: Option<&str>) {
        let (show, version) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.model.settings.updates_show_notification,
                state.model.updater.current_version.clone(),
            )
        };
        remove_old_downloads(profile_dir);
        if let Some(notification) = evaluate_post_update_notification(profile_dir, &version, show, simulated_previous) {
            self.show_notification(notification);
        }
    }

    fn set_update_status_and_state(&self, status: AboutUpdateStatus, updater_edit: impl FnOnce(&mut UpdaterState)) {
        let updater_state = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.about_update_status = status.clone();
            updater_edit(&mut state.model.updater);
            state.model.updater.clone()
        };
        self.bus.publish(Event::AboutUpdateStatusChanged { status });
        self.bus.publish(Event::UpdaterStateChanged { state: updater_state });
    }

    /// Runs a blocking update check against the attached [`UpdateBackend`] (intended to be called from a background
    /// thread in live runs, or synchronously in unit tests).
    ///
    /// Returns `true` when an update is available and `updates_auto_install` is on so the caller can immediately
    /// trigger [`run_update_download_sync`](Self::run_update_download_sync).
    pub fn run_update_check_sync(&self, user_initiated: bool) -> bool {
        self.run_update_check_sync_with_floor(user_initiated, None)
    }

    /// Same as [`run_update_check_sync`](Self::run_update_check_sync), with an optional minimum checking duration
    /// enforced before settling to `UpToDate` (matching `zen-about.js` `kCheckingMinDisplayMs = 1500 ms`).
    pub fn run_update_check_sync_with_floor(
        &self,
        user_initiated: bool,
        min_checking_floor: Option<std::time::Duration>,
    ) -> bool {
        let started_at = std::time::Instant::now();
        let wait_floor = |floor: Option<std::time::Duration>| {
            if let Some(min_dur) = floor {
                let elapsed = started_at.elapsed();
                if elapsed < min_dur {
                    std::thread::sleep(min_dur - elapsed);
                }
            }
        };
        let backend = self.update_backend();
        if backend.is_disabled_by_policy() {
            self.set_update_status_and_state(UpdateError::PolicyDisabled.to_about_status(), |u| {
                u.prompt = None;
            });
            return false;
        }
        if backend.install_kind().is_managed_by_os() {
            self.set_update_status_and_state(UpdateError::ManagedByOs.to_about_status(), |u| {
                u.managed_by_os = true;
                u.prompt = None;
            });
            return false;
        }
        if backend.is_other_instance_updating() {
            self.set_update_status_and_state(UpdateError::OtherInstanceUpdating.to_about_status(), |_| {});
            return false;
        }

        let Some(feed_url) = backend.feed_url() else {
            if user_initiated {
                wait_floor(min_checking_floor);
                self.set_update_status_and_state(AboutUpdateStatus::UpToDate, |u| {
                    u.available_version = None;
                    u.prompt = None;
                    u.last_checked_unix = Some(now_unix_secs());
                });
            }
            return false;
        };

        let now = now_unix_secs();
        if let Some(dir) = crate::profiles::active_profile_dir() {
            let mut persisted = ProfileUpdateState::load(&dir);
            persisted.last_check_unix = Some(now);
            let _ = persisted.save(&dir);
        }

        let feed = match backend.fetch_feed(&feed_url) {
            Ok(feed) => feed,
            Err(err) => {
                if user_initiated {
                    self.set_update_status_and_state(err.to_about_status(), |u| {
                        u.last_checked_unix = Some(now);
                    });
                }
                return false;
            }
        };

        let install_kind = backend.install_kind();
        let release = resolve_release_from_feed(&feed, &install_kind);
        let current = backend.current_version();

        if !release.supported {
            let details_url = release.details_url.clone();
            self.set_update_status_and_state(
                UpdateError::UnsupportedSystem {
                    details_url: details_url.clone(),
                }
                .to_about_status(),
                |u| {
                    u.last_checked_unix = Some(now);
                    u.prompt = Some(UpdatePromptKind::Unsupported { details_url });
                },
            );
            return false;
        }

        if !is_newer_version(&release.version, &current) {
            if user_initiated {
                wait_floor(min_checking_floor);
            }
            self.set_update_status_and_state(AboutUpdateStatus::UpToDate, |u| {
                u.available_version = None;
                u.prompt = None;
                u.last_checked_unix = Some(now_unix_secs());
            });
            return false;
        }

        let display_ver = release.display_version();
        let auto_install = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.available_release = Some(release.clone());
            state.prepared_update = None;
            state.model.settings.updates_auto_install
        };

        if release.artifact.is_none() || !install_kind.supports_self_update() {
            let manual_url = release.manual_download_url.clone();
            self.set_update_status_and_state(
                AboutUpdateStatus::Failed {
                    message: "A new version is available on the download page".to_string(),
                    retryable: false,
                },
                |u| {
                    u.available_version = Some(display_ver.clone());
                    u.release_notes_url = Some(release.release_notes_url.clone());
                    u.manual_download_url = manual_url.clone();
                    u.last_checked_unix = Some(now);
                    u.prompt = Some(UpdatePromptKind::Manual {
                        version: display_ver,
                        url: manual_url,
                    });
                },
            );
            return false;
        }

        self.set_update_status_and_state(
            AboutUpdateStatus::Available {
                version: display_ver.clone(),
            },
            |u| {
                u.available_version = Some(display_ver.clone());
                u.release_notes_url = Some(release.release_notes_url.clone());
                u.manual_download_url = release.manual_download_url.clone();
                u.last_checked_unix = Some(now);
                u.prompt = if auto_install {
                    None
                } else {
                    Some(UpdatePromptKind::Available { version: display_ver })
                };
            },
        );
        auto_install
    }

    /// Downloads, verifies (SHA-256), and stages the available release on a background thread.
    pub fn run_update_download_sync(&self) -> Result<(), UpdateError> {
        let backend = self.update_backend();
        let release: AvailableRelease = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .available_release
                .clone()
                .ok_or_else(|| UpdateError::DownloadFailed("no available update".to_string()))?
        };
        let staging_dir = crate::profiles::active_profile_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("updates");

        let total_hint = release.artifact.as_ref().and_then(|a| a.size);
        self.set_update_status_and_state(
            AboutUpdateStatus::Downloading {
                transfer: format_transfer_total(0, total_hint),
            },
            |_| {},
        );

        let staged = match backend.download_update(&release, &staging_dir, &|done, total| {
            let status = AboutUpdateStatus::Downloading {
                transfer: format_transfer_total(done, total.or(total_hint)),
            };
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.model.about_update_status != status {
                state.model.about_update_status = status.clone();
                drop(state);
                self.bus.publish(Event::AboutUpdateStatusChanged { status });
            }
        }) {
            Ok(staged) => staged,
            Err(err) => {
                self.set_update_status_and_state(err.to_about_status(), |_| {});
                return Err(err);
            }
        };

        self.set_update_status_and_state(AboutUpdateStatus::Applying, |_| {});

        let prepared: PreparedInstall = match backend.stage_update(&staged) {
            Ok(prepared) => prepared,
            Err(err) => {
                self.set_update_status_and_state(err.to_about_status(), |_| {});
                return Err(err);
            }
        };

        // Persist release notes URL so the next launch shows it in the "Update Complete!" sidebar notification.
        if let Some(dir) = crate::profiles::active_profile_dir() {
            let mut persisted = ProfileUpdateState::load(&dir);
            persisted.pending_release_notes_url = Some(prepared.release_notes_url.clone());
            let _ = persisted.save(&dir);
        }

        let version = prepared.version.clone();
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.prepared_update = Some(prepared);
        }

        self.set_update_status_and_state(AboutUpdateStatus::ReadyForRestart, |u| {
            u.available_version = Some(version.clone());
            u.prompt = Some(UpdatePromptKind::ReadyForRestart { version });
        });
        Ok(())
    }

    /// Applies the prepared update atomically and invokes the restart hook (or publishes `QuitRequested`).
    pub fn apply_prepared_update_and_restart(&self, relaunch_args: &[String]) -> Result<RelaunchSpec, UpdateError> {
        let prepared = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state
                .prepared_update
                .clone()
                .ok_or_else(|| UpdateError::ApplyFailed("no staged update ready".to_string()))?
        };
        let backend = self.update_backend();
        self.set_update_status_and_state(AboutUpdateStatus::Restarting, |u| {
            u.prompt = None;
        });

        match backend.apply_prepared(&prepared, relaunch_args) {
            Ok(relaunch) => {
                let hook = self
                    .update_restart_hook
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                if let Some(hook) = hook {
                    hook(relaunch.clone());
                }
                self.bus.publish(Event::QuitRequested);
                Ok(relaunch)
            }
            Err(err) => {
                // Revert cleanly to ReadyForRestart if apply could not proceed, or report error.
                self.set_update_status_and_state(err.to_about_status(), |_| {});
                Err(err)
            }
        }
    }

    pub(super) fn handle_app_check_updates(&self) -> CommandResult {
        let backend = self.update_backend();
        if backend.is_disabled_by_policy() {
            self.set_update_status_and_state(UpdateError::PolicyDisabled.to_about_status(), |_| {});
            return Ok(());
        }
        if backend.install_kind().is_managed_by_os() {
            self.set_update_status_and_state(UpdateError::ManagedByOs.to_about_status(), |_| {});
            return Ok(());
        }
        let status = AboutUpdateStatus::Checking;
        self.state
            .lock()
            .expect("stub state poisoned")
            .model
            .about_update_status = status.clone();
        self.bus.publish(Event::AboutUpdateStatusChanged { status });
        self.bus.publish(Event::UpdateCheckRequested);
        Ok(())
    }

    pub(super) fn handle_app_download_update(&self) -> CommandResult {
        let has_release = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .available_release
            .is_some();
        if !has_release {
            // Gallery / manual preview fallback.
            let status = AboutUpdateStatus::Downloading {
                transfer: "18.4 of 64.0 MB".to_string(),
            };
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .model
                .about_update_status = status.clone();
            self.bus.publish(Event::AboutUpdateStatusChanged { status });
            return Ok(());
        }
        self.bus.publish(Event::UpdateDownloadRequested);
        Ok(())
    }

    pub(super) fn handle_app_restart_to_update(&self) -> CommandResult {
        let is_ready = matches!(
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .model
                .about_update_status,
            AboutUpdateStatus::ReadyForRestart
        );
        if !is_ready {
            return Err(CommandError::InvalidArgument {
                command: "app.restart_to_update".to_string(),
                message: "no update is ready to install".to_string(),
            });
        }
        let has_prepared = self
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prepared_update
            .is_some();
        self.set_update_status_and_state(AboutUpdateStatus::Restarting, |u| {
            u.prompt = None;
        });
        if has_prepared {
            self.bus.publish(Event::UpdateRestartRequested);
        }
        Ok(())
    }

    pub(super) fn handle_app_dismiss_update_prompt(&self) -> CommandResult {
        let updater_state = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.updater.prompt = None;
            state.model.updater.clone()
        };
        self.bus.publish(Event::UpdaterStateChanged { state: updater_state });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::updater::{InstallKind, LinuxUpdateBackend, UpdateFeed, UpdatePackageArtifact, current_arch_name};
    use sha2::{Digest, Sha256};
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::Mutex;

    #[test]
    fn full_updater_state_machine_check_download_stage_and_restart() {
        let dir = std::env::temp_dir().join(format!(
            "zendia-stub-updater-{}-{}",
            std::process::id(),
            crate::profiles::generate_salt()
        ));
        fs::create_dir_all(&dir).unwrap();

        let appimage = dir.join("Zendia.AppImage");
        fs::write(&appimage, b"#!/bin/sh\necho 0.1.0\n").unwrap();

        let new_bytes = b"#!/bin/sh\necho 0.2.0\n".to_vec();
        let sha: String = Sha256::digest(&new_bytes).iter().map(|b| format!("{b:02x}")).collect();
        let pkg_file = dir.join("Zendia-0.2.0.AppImage");
        fs::write(&pkg_file, &new_bytes).unwrap();

        let feed = UpdateFeed {
            version: "0.2.0".to_string(),
            build_id: None,
            published: None,
            release_notes_url: Some("http://127.0.0.1/notes/0.2.0".to_string()),
            details_url: None,
            manual_download_url: Some("http://127.0.0.1/download".to_string()),
            supported: true,
            packages: BTreeMap::from([(
                format!("linux-{}-appimage", current_arch_name()),
                UpdatePackageArtifact {
                    url: format!("file://{}", pkg_file.display()),
                    sha256: sha,
                    size: Some(new_bytes.len() as u64),
                },
            )]),
        };
        let feed_file = dir.join("update.json");
        fs::write(&feed_file, serde_json::to_string(&feed).unwrap()).unwrap();

        let core = StubBackend::new();
        core.invoke(Command::SettingsSet {
            key: "updates.auto_install".to_string(),
            value: "false".to_string(),
        })
        .unwrap();

        let relaunched = Arc::new(Mutex::new(None::<RelaunchSpec>));
        let relaunched_cb = Arc::clone(&relaunched);
        core.attach_update_restart_hook(Arc::new(move |spec| {
            *relaunched_cb.lock().unwrap() = Some(spec);
        }));
        core.attach_update_backend(Arc::new(LinuxUpdateBackend::for_testing(
            InstallKind::LinuxAppImage {
                appimage_path: appimage.clone(),
            },
            "0.1.0",
            Some(format!("file://{}", feed_file.display())),
            None,
            dir.clone(),
        )));

        assert_eq!(core.model().about_update_status, AboutUpdateStatus::NeverChecked);
        let auto = core.run_update_check_sync(true);
        assert!(
            !auto,
            "updates.auto_install=false should prompt instead of auto-downloading"
        );
        assert_eq!(
            core.model().about_update_status,
            AboutUpdateStatus::Available {
                version: "0.2.0".to_string()
            }
        );
        assert_eq!(
            core.model().updater.prompt,
            Some(UpdatePromptKind::Available {
                version: "0.2.0".to_string()
            })
        );

        core.run_update_download_sync().unwrap();
        assert_eq!(core.model().about_update_status, AboutUpdateStatus::ReadyForRestart);
        assert_eq!(
            core.model().updater.prompt,
            Some(UpdatePromptKind::ReadyForRestart {
                version: "0.2.0".to_string()
            })
        );

        let spec = core
            .apply_prepared_update_and_restart(&["--profile-path".to_string(), "/tmp/p".to_string()])
            .unwrap();
        assert_eq!(spec.executable, appimage);
        assert_eq!(fs::read(&appimage).unwrap(), new_bytes);
        assert_eq!(relaunched.lock().unwrap().as_ref().unwrap().updated_to_version, "0.2.0");

        let _ = fs::remove_dir_all(&dir);
    }
}
