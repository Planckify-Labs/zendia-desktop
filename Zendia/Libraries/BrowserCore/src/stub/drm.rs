/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handlers and state feeds for Digital Rights Management (DRM / Widevine CDM).

use super::StubBackend;
use crate::BrowserCore;
use crate::commands::{Command, CommandResult};
use crate::drm::{DrmBarKind, WIDEVINE_LEARN_MORE_URL, WidevineActivation, WidevineState, save_widevine_state};
use crate::events::Event;
use crate::model::TabId;

impl StubBackend {
    /// Returns a snapshot of the current Widevine CDM state.
    pub fn widevine_state(&self) -> WidevineState {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .model
            .drm
            .widevine
            .clone()
    }

    /// Returns whether DRM playback is currently enabled (`media.eme.enabled`).
    pub fn drm_enabled(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .model
            .settings
            .drm_enabled
    }

    /// Updates Widevine CDM state in the model, persists `widevine.json`, and publishes [`Event::DrmStateChanged`].
    pub fn feed_widevine_state(&self, widevine: WidevineState) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.model.drm.widevine = widevine.clone();
        }
        if let Some(profile_dir) = crate::profiles::active_profile_dir()
            && let Err(err) = save_widevine_state(&profile_dir, &widevine)
        {
            eprintln!("zendia: failed to persist widevine.json: {err}");
        }
        self.bus.publish(Event::DrmStateChanged { widevine });
    }

    /// Sets or clears a tab's DRM notification bar (`Installing`, `EnableDrm`, or `Crashed`).
    pub fn feed_drm_bar(&self, tab_id: TabId, bar: Option<DrmBarKind>) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let prev = state.model.drm.tab_bars.get(&tab_id).cloned();
            if prev == bar {
                false
            } else {
                match &bar {
                    Some(kind) => {
                        state.model.drm.tab_bars.insert(tab_id, kind.clone());
                    }
                    None => {
                        state.model.drm.tab_bars.remove(&tab_id);
                    }
                }
                true
            }
        };
        if changed {
            self.bus.publish(Event::DrmBarChanged { tab_id, bar });
        }
    }

    /// Clears transient per-document DRM bars (`EnableDrm` / `Crashed`) when a tab navigates to a new document.
    pub(super) fn clear_drm_bar_on_navigation(&self, tab_id: TabId) {
        let should_clear = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            matches!(
                state.model.drm.tab_bars.get(&tab_id),
                Some(DrmBarKind::EnableDrm | DrmBarKind::Crashed { .. })
            )
        };
        if should_clear {
            self.feed_drm_bar(tab_id, None);
        }
    }

    pub(super) fn handle_drm_command(&self, command: Command) -> CommandResult {
        match command {
            Command::DrmSetEnabled { enabled } => {
                let (settings, cleared_tabs) = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.settings.drm_enabled = enabled;
                    let mut cleared = Vec::new();
                    if enabled {
                        let to_clear: Vec<TabId> = state
                            .model
                            .drm
                            .tab_bars
                            .iter()
                            .filter_map(|(&tid, kind)| matches!(kind, DrmBarKind::EnableDrm).then_some(tid))
                            .collect();
                        for tid in to_clear {
                            state.model.drm.tab_bars.remove(&tid);
                            cleared.push(tid);
                        }
                    }
                    (state.model.settings.clone(), cleared)
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                for tab_id in cleared_tabs {
                    self.bus.publish(Event::DrmBarChanged { tab_id, bar: None });
                }
                Ok(())
            }
            Command::DrmSetActivation { activation } => {
                let widevine = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.drm.widevine.activation = activation;
                    state.model.drm.widevine.clone()
                };
                self.feed_widevine_state(widevine);
                Ok(())
            }
            Command::DrmSetAutoUpdate { enabled } => {
                let widevine = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.drm.widevine.auto_update = enabled;
                    state.model.drm.widevine.clone()
                };
                self.feed_widevine_state(widevine);
                Ok(())
            }
            Command::DrmCheckUpdates => {
                self.bus.publish(Event::DrmCheckUpdatesRequested);
                Ok(())
            }
            Command::DrmEnableFromBar { tab_id } => {
                let (settings, widevine) = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.model.settings.drm_enabled = true;
                    state.model.drm.widevine.activation = WidevineActivation::AlwaysActivate;
                    state.model.drm.tab_bars.remove(&tab_id);
                    (state.model.settings.clone(), state.model.drm.widevine.clone())
                };
                self.bus.publish(Event::BrowserSettingsChanged { settings });
                self.feed_widevine_state(widevine);
                self.bus.publish(Event::DrmBarChanged { tab_id, bar: None });
                self.bus.publish(Event::DrmEnableFromBarRequested { tab_id });
                Ok(())
            }
            Command::DrmDismissBar { tab_id } => {
                self.feed_drm_bar(tab_id, None);
                Ok(())
            }
            Command::DrmReloadAfterCrash { tab_id } => {
                self.feed_drm_bar(tab_id, None);
                self.invoke(Command::NavigationReload {
                    tab_id: Some(tab_id),
                    bypass_cache: false,
                })
            }
            Command::DrmOpenLearnMore => self.invoke(Command::TabNew {
                url: Some(WIDEVINE_LEARN_MORE_URL.to_string()),
                after: None,
                activate: true,
            }),
            _ => unreachable!("non-DRM command routed to handle_drm_command"),
        }
    }
}
