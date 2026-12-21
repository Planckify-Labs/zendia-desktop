/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core handling for permission prompts (`permissions.rs`), global permission defaults, persisted engine decisions,
//! and per-tab camera/microphone/screen/location "in use" sharing state.

use super::StubBackend;
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::Event;
use crate::model::TabId;
use crate::permissions::{
    NOTIFICATION_USER_ACTIVATION_WINDOW, PermissionAnswerOutcome, PermissionDefaults, PermissionPrompt,
    PermissionPromptKind, PermissionPromptStyle, TabSharingState, resolve_permission_outcome,
    should_open_prompt_immediately,
};
use crate::site_info::{PermissionState, SiteInfo, SitePermissionKind, origin_for_url};
use std::time::Instant;

impl StubBackend {
    /// Records a user interaction (click or key press) on `tab_id` so notification permission prompts requested within
    /// [`NOTIFICATION_USER_ACTIVATION_WINDOW`] open immediately instead of folding to the quiet address bar icon.
    pub fn feed_tab_user_interaction(&self, tab_id: TabId) {
        self.feed_tab_user_interaction_at(tab_id, Instant::now());
    }

    pub(crate) fn feed_tab_user_interaction_at(&self, tab_id: TabId, at: Instant) {
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        state.tab_last_interaction.insert(tab_id, at);
    }

    /// Feeds an incoming permission prompt from the engine or dictation flow into the core model.
    pub fn feed_permission_prompt(&self, mut prompt: PermissionPrompt) {
        let prompts = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if let Some(tab_id) = prompt.tab_id
                && state.model.private_tabs.contains(&tab_id)
            {
                prompt.is_private = true;
            }
            let now = Instant::now();
            let had_recent_interaction = prompt.tab_id.is_some_and(|tab_id| {
                state
                    .tab_last_interaction
                    .get(&tab_id)
                    .is_some_and(|ts| now.saturating_duration_since(*ts) <= NOTIFICATION_USER_ACTIVATION_WINDOW)
            });
            let open = should_open_prompt_immediately(
                prompt.kind,
                state.model.settings.notifications_require_user_interaction,
                had_recent_interaction,
                prompt.is_dictation,
            );
            prompt.open = open;
            prompt.quiet_post_prompt = !open && prompt.kind == PermissionPromptKind::Notifications;
            if !prompt.shows_remember_checkbox() {
                prompt.remember = false;
            }
            if let Some(existing) = state
                .model
                .permission_prompts
                .iter_mut()
                .find(|p| p.view_id == prompt.view_id && p.answer_id == prompt.answer_id)
            {
                *existing = prompt;
            } else {
                state.model.permission_prompts.push(prompt);
            }
            state.model.permission_prompts.clone()
        };
        self.bus.publish(Event::PermissionPromptsChanged { prompts });
    }

    /// Removes pending permission prompts cancelled by the engine (navigation, close, or timeout).
    pub fn feed_permission_prompt_cancelled(
        &self,
        view_id: u64,
        kind: Option<PermissionPromptKind>,
        origin: Option<&str>,
    ) {
        let prompts = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let before = state.model.permission_prompts.len();
            state.model.permission_prompts.retain(|prompt| {
                if prompt.view_id != view_id {
                    return true;
                }
                if let Some(k) = kind
                    && prompt.kind != k
                {
                    return true;
                }
                if let Some(o) = origin
                    && prompt.origin != o
                {
                    return true;
                }
                false
            });
            if state.model.permission_prompts.len() == before {
                return;
            }
            state.model.permission_prompts.clone()
        };
        self.bus.publish(Event::PermissionPromptsChanged { prompts });
    }

    /// Marks the prompt `(view_id, answer_id)` as displayed to the user and reports `did_show_permission_prompt` once
    /// to the attached [`TabSource`].
    pub fn mark_permission_prompt_shown(&self, view_id: u64, answer_id: u64) {
        let should_notify = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let Some(prompt) = state
                .model
                .permission_prompts
                .iter_mut()
                .find(|p| p.view_id == view_id && p.answer_id == answer_id)
            else {
                return;
            };
            if prompt.shown_reported {
                false
            } else {
                prompt.shown_reported = true;
                true
            }
        };
        if should_notify && let Some(source) = self.current_tab_source() {
            source.did_show_permission_prompt(view_id, answer_id);
        }
    }

    /// Mirrors global permission defaults ("block new requests") from Ladybird's settings JSON.
    pub fn feed_engine_permission_defaults(&self, defaults: PermissionDefaults) {
        let changed = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state.model.permission_defaults == defaults {
                false
            } else {
                state.model.permission_defaults = defaults;
                true
            }
        };
        if changed {
            self.bus.publish(Event::PermissionDefaultsChanged { defaults });
        }
    }

    /// Loads persisted per-site decisions read from Ladybird's `Permissions.json` at startup so Settings → Privacy &
    /// Permissions and the Site Data Panel agree from the first frame.
    pub fn feed_engine_persisted_permissions(&self, rows: &[(String, SitePermissionKind, PermissionState)]) {
        if rows.is_empty() {
            return;
        }
        let updated: Vec<SiteInfo> = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let mut changed_origins = std::collections::BTreeSet::new();
            for (raw_origin, kind, decision) in rows {
                let origin = origin_for_url(raw_origin);
                if origin.is_empty() {
                    continue;
                }
                let entry = state
                    .model
                    .site_info
                    .entry(origin.clone())
                    .or_insert_with(|| SiteInfo::for_url(&origin));
                if entry.permission_state(*kind) != *decision {
                    entry.set_permission(*kind, *decision);
                    changed_origins.insert(origin);
                }
            }
            changed_origins
                .into_iter()
                .filter_map(|origin| state.model.site_info.get(&origin).cloned())
                .collect()
        };
        for info in updated {
            self.bus.publish(Event::SiteInfoUpdated { info });
        }
    }

    /// Updates live camera, microphone, screen-sharing, and location "in use" indicators for `tab_id`.
    ///
    /// Pass `Some(true/false)` for each device whose state is being reported and `None` to leave it unchanged.
    pub fn feed_tab_device_usage(
        &self,
        tab_id: TabId,
        camera: Option<bool>,
        microphone: Option<bool>,
        screen: Option<bool>,
        location: Option<bool>,
    ) {
        let (sharing_changed, mic_changed) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let prev = state.model.tab_sharing.get(&tab_id).cloned();
            let mut entry = prev.clone().unwrap_or_else(|| TabSharingState::new(tab_id));

            if let Some(cam) = camera {
                if !cam || !entry.camera {
                    entry.camera_muted = false;
                }
                entry.camera = cam;
            }
            if let Some(mic) = microphone {
                if !mic || !entry.microphone {
                    entry.microphone_muted = false;
                }
                entry.microphone = mic;
            }
            if let Some(scr) = screen {
                entry.screen = scr;
            }
            if let Some(loc) = location {
                entry.location = loc;
            }

            let next = entry.is_any_in_use().then_some(entry);
            let sharing_changed = if prev != next {
                match &next {
                    Some(val) => {
                        state.model.tab_sharing.insert(tab_id, val.clone());
                    }
                    None => {
                        state.model.tab_sharing.remove(&tab_id);
                    }
                }
                Some(next.clone())
            } else {
                None
            };

            let mic_in_use = next.as_ref().is_some_and(|s| s.microphone);
            let mic_changed = if mic_in_use {
                state.model.tab_microphone_in_use.insert(tab_id)
            } else {
                state.model.tab_microphone_in_use.remove(&tab_id)
            }
            .then_some(mic_in_use);

            (sharing_changed, mic_changed)
        };

        if let Some(sharing) = sharing_changed {
            self.bus.publish(Event::TabSharingChanged { tab_id, sharing });
        }
        if let Some(in_use) = mic_changed {
            self.bus.publish(Event::TabMicrophoneInUseChanged { tab_id, in_use });
        }
    }

    pub(crate) fn handle_permissions_command(&self, command: Command) -> CommandResult {
        match command {
            Command::PermissionPromptShow {
                view_id,
                answer_id,
                open,
            } => {
                let prompts = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(prompt) = state
                        .model
                        .permission_prompts
                        .iter_mut()
                        .find(|p| p.view_id == view_id && p.answer_id == answer_id)
                    else {
                        return Ok(());
                    };
                    if prompt.open == open {
                        return Ok(());
                    }
                    prompt.open = open;
                    state.model.permission_prompts.clone()
                };
                self.bus.publish(Event::PermissionPromptsChanged { prompts });
                Ok(())
            }
            Command::PermissionPromptSetRemember {
                view_id,
                answer_id,
                remember,
            } => {
                let prompts = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(prompt) = state
                        .model
                        .permission_prompts
                        .iter_mut()
                        .find(|p| p.view_id == view_id && p.answer_id == answer_id)
                    else {
                        return Ok(());
                    };
                    let effective = remember && prompt.shows_remember_checkbox();
                    if prompt.remember == effective {
                        return Ok(());
                    }
                    prompt.remember = effective;
                    state.model.permission_prompts.clone()
                };
                self.bus.publish(Event::PermissionPromptsChanged { prompts });
                Ok(())
            }
            Command::PermissionPromptSelectDevice {
                view_id,
                answer_id,
                kind,
                device_id,
            } => {
                let prompts = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(prompt) = state
                        .model
                        .permission_prompts
                        .iter_mut()
                        .find(|p| p.view_id == view_id && p.answer_id == answer_id)
                    else {
                        return Ok(());
                    };
                    match kind.trim().to_ascii_lowercase().as_str() {
                        "audio" | "microphone" | "mic" => prompt.selected_audio_device = Some(device_id),
                        "video" | "camera" => prompt.selected_video_device = Some(device_id),
                        "screen" | "screen_share" | "display" => prompt.selected_screen_source = Some(device_id),
                        other => {
                            return Err(CommandError::InvalidArgument {
                                command: "permission.prompt.select_device".to_string(),
                                message: format!("unknown device kind `{other}`"),
                            });
                        }
                    }
                    state.model.permission_prompts.clone()
                };
                self.bus.publish(Event::PermissionPromptsChanged { prompts });
                Ok(())
            }
            Command::PermissionPromptAnswer {
                view_id,
                answer_id,
                action,
            } => {
                let (_prompt, outcome, prompts, updated_site, store) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(idx) = state
                        .model
                        .permission_prompts
                        .iter()
                        .position(|p| p.view_id == view_id && p.answer_id == answer_id)
                    else {
                        return Ok(());
                    };
                    let prompt = state.model.permission_prompts.remove(idx);
                    let outcome = resolve_permission_outcome(&prompt, action, prompt.remember);
                    // NB: A page's own request (a protocol handler, storage access, a screen to share, push) is
                    //     answered through the page, or the request that waits for it.
                    if matches!(
                        prompt.kind,
                        PermissionPromptKind::ProtocolHandler
                            | PermissionPromptKind::StorageAccess
                            | PermissionPromptKind::PersistentStorage
                    ) || state.page_permissions.is_pending(view_id, answer_id)
                    {
                        let prompts = state.model.permission_prompts.clone();
                        drop(state);
                        self.answer_page_permission_prompt(&prompt, outcome);
                        self.bus.publish(Event::PermissionPromptsChanged { prompts });
                        return Ok(());
                    }

                    let mut updated_site = None;
                    let mut save_core_store = false;
                    if !prompt.is_private
                        && !prompt.is_dictation
                        && prompt.style == PermissionPromptStyle::Question
                        && !prompt.origin.is_empty()
                    {
                        let persisted_state = match outcome {
                            PermissionAnswerOutcome::AllowAlways => Some(PermissionState::Allow),
                            PermissionAnswerOutcome::Block => Some(PermissionState::Block),
                            _ => None,
                        };
                        if let Some(perm_state) = persisted_state {
                            let origin = origin_for_url(&prompt.origin);
                            let entry = state
                                .model
                                .site_info
                                .entry(origin.clone())
                                .or_insert_with(|| SiteInfo::for_url(&origin));
                            for kind in prompt.kind.site_permission_kinds() {
                                entry.set_permission(*kind, perm_state);
                                if crate::site_store::is_core_stored(*kind) {
                                    save_core_store = true;
                                }
                            }
                            updated_site = Some(entry.clone());
                        }
                    }

                    let store = save_core_store.then(|| {
                        (
                            state.site_store_path.clone(),
                            crate::site_store::record_from_sites(
                                state.model.site_info.values(),
                                &state.model.extension_order,
                            ),
                        )
                    });

                    (
                        prompt,
                        outcome,
                        state.model.permission_prompts.clone(),
                        updated_site,
                        store,
                    )
                };

                if let Some((Some(path), record)) = store
                    && let Err(error) = crate::site_store::save_site_store_to(&path, &record)
                {
                    eprintln!("zendia: failed to save site-settings.json: {error}");
                }
                if let Some(source) = self.current_tab_source() {
                    // The camera or microphone the user chose goes to the engine with the answer.
                    if matches!(
                        outcome,
                        PermissionAnswerOutcome::AllowAlways | PermissionAnswerOutcome::AllowOnce
                    ) {
                        let device = match _prompt.kind {
                            PermissionPromptKind::Camera | PermissionPromptKind::CameraAndMicrophone => {
                                _prompt.selected_video_device.clone()
                            }
                            PermissionPromptKind::Microphone => _prompt.selected_audio_device.clone(),
                            _ => None,
                        };
                        if let Some(device) = device {
                            source.choose_permission_prompt_device(view_id, answer_id, &device);
                        }
                    }
                    source.answer_permission_prompt(view_id, answer_id, outcome);
                }
                self.bus.publish(Event::PermissionPromptsChanged { prompts });
                if let Some(info) = updated_site {
                    self.bus.publish(Event::SiteInfoUpdated { info });
                }
                Ok(())
            }
            Command::SitePermissionClearAll { permission } => {
                let (updated, store) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let mut updated = Vec::new();
                    for info in state.model.site_info.values_mut() {
                        let schemes =
                            permission == SitePermissionKind::OpenProtocolHandler && !info.open_schemes.is_empty();
                        if info.permission_state(permission) != PermissionState::Prompt || schemes {
                            info.set_permission(permission, PermissionState::Prompt);
                            updated.push(info.clone());
                        }
                    }
                    if permission == SitePermissionKind::Autoplay {
                        state.autoplay_passthrough.clear();
                    }
                    let store = (crate::site_store::is_core_stored(permission) && !updated.is_empty()).then(|| {
                        (
                            state.site_store_path.clone(),
                            crate::site_store::record_from_sites(
                                state.model.site_info.values(),
                                &state.model.extension_order,
                            ),
                        )
                    });
                    (updated, store)
                };
                if let Some((Some(path), record)) = store
                    && let Err(error) = crate::site_store::save_site_store_to(&path, &record)
                {
                    eprintln!("zendia: failed to save site-settings.json: {error}");
                }
                if permission == SitePermissionKind::Autoplay {
                    if let Some(source) = self.current_tab_source() {
                        let _ = source.set_autoplay_site_filters(&[]);
                    }
                } else if !crate::site_store::is_core_stored(permission)
                    && let Some(source) = self.current_tab_source()
                {
                    for info in &updated {
                        let _ = source.set_site_permission(&info.origin, permission, PermissionState::Prompt);
                    }
                }
                for info in updated {
                    self.bus.publish(Event::SiteInfoUpdated { info });
                }
                Ok(())
            }
            Command::SitePermissionPolicySet { permission, block_new } => {
                let defaults = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    state.model.permission_defaults.set_blocks_new(permission, block_new);
                    state.model.permission_defaults
                };
                if let Some(source) = self.current_tab_source() {
                    let _ = source.set_permission_policy(permission, block_new);
                }
                self.bus.publish(Event::PermissionDefaultsChanged { defaults });
                Ok(())
            }
            Command::SharingToggleMic { tab_id } => {
                let target = self.resolve_target_tab(tab_id, "sharing.toggle_mic")?;
                let (sharing, muted) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(entry) = state.model.tab_sharing.get_mut(&target) else {
                        return Ok(());
                    };
                    if !entry.microphone {
                        return Ok(());
                    }
                    entry.microphone_muted = !entry.microphone_muted;
                    (Some(entry.clone()), entry.microphone_muted)
                };
                if let Some(source) = self.current_tab_source() {
                    source.set_tab_capture_muted(target, false, muted);
                }
                self.bus.publish(Event::TabSharingChanged {
                    tab_id: target,
                    sharing,
                });
                Ok(())
            }
            Command::SharingToggleCamera { tab_id } => {
                let target = self.resolve_target_tab(tab_id, "sharing.toggle_camera")?;
                let (sharing, muted) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let Some(entry) = state.model.tab_sharing.get_mut(&target) else {
                        return Ok(());
                    };
                    if !entry.camera {
                        return Ok(());
                    }
                    entry.camera_muted = !entry.camera_muted;
                    (Some(entry.clone()), entry.camera_muted)
                };
                if let Some(source) = self.current_tab_source() {
                    source.set_tab_capture_muted(target, true, muted);
                }
                self.bus.publish(Event::TabSharingChanged {
                    tab_id: target,
                    sharing,
                });
                Ok(())
            }
            Command::SharingStop { tab_id } => {
                let target = self.resolve_target_tab(tab_id, "sharing.stop")?;
                let (sharing, mic_removed) = {
                    let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
                    let next = if let Some(entry) = state.model.tab_sharing.get_mut(&target) {
                        entry.camera = false;
                        entry.camera_muted = false;
                        entry.microphone = false;
                        entry.microphone_muted = false;
                        entry.screen = false;
                        if entry.is_any_in_use() {
                            Some(entry.clone())
                        } else {
                            state.model.tab_sharing.remove(&target);
                            None
                        }
                    } else {
                        None
                    };
                    let mic_removed = state.model.tab_microphone_in_use.remove(&target);
                    (next, mic_removed)
                };
                if let Some(source) = self.current_tab_source() {
                    source.stop_tab_device_sharing(target);
                }
                self.bus.publish(Event::TabSharingChanged {
                    tab_id: target,
                    sharing,
                });
                if mic_removed {
                    self.bus.publish(Event::TabMicrophoneInUseChanged {
                        tab_id: target,
                        in_use: false,
                    });
                }
                Ok(())
            }
            Command::SharingFocusTab { tab_id } => self.focus_tab_and_space(tab_id),
            _ => unreachable!("non-permission command routed to handle_permissions_command"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::permissions::PermissionDecisionAction;
    use std::time::Duration;

    fn sample_prompt(view_id: u64, answer_id: u64, tab_id: TabId, kind: PermissionPromptKind) -> PermissionPrompt {
        PermissionPrompt {
            answer_id,
            view_id,
            tab_id: Some(tab_id),
            origin: "https://meet.example.org".to_string(),
            host_label: "meet.example.org".to_string(),
            kind,
            style: PermissionPromptStyle::Question,
            is_file: false,
            is_private: false,
            show_os_hint: false,
            is_dictation: false,
            open: true,
            quiet_post_prompt: false,
            remember: false,
            audio_devices: Vec::new(),
            selected_audio_device: None,
            video_devices: Vec::new(),
            selected_video_device: None,
            screen_sources: Vec::new(),
            selected_screen_source: None,
            shown_reported: false,
            detail: None,
        }
    }

    #[test]
    fn notification_prompt_folds_to_waiting_icon_without_recent_interaction() {
        let core = StubBackend::new();
        let tab_id = core.model().active_tab.unwrap();

        // No user interaction yet: notification prompt arrives quietly folded in the address bar.
        core.feed_permission_prompt(sample_prompt(1, 10, tab_id, PermissionPromptKind::Notifications));
        let prompt = core.model().permission_prompts[0].clone();
        assert!(!prompt.open);
        assert!(prompt.quiet_post_prompt);

        // Clicking the waiting icon opens the prompt.
        core.invoke(Command::PermissionPromptShow {
            view_id: 1,
            answer_id: 10,
            open: true,
        })
        .unwrap();
        assert!(core.model().permission_prompts[0].open);

        // Recent interaction causes a new notification prompt to pop open immediately.
        core.feed_tab_user_interaction(tab_id);
        core.feed_permission_prompt(sample_prompt(1, 11, tab_id, PermissionPromptKind::Notifications));
        let model = core.model();
        let immediate = model.permission_prompts.iter().find(|p| p.answer_id == 11).unwrap();
        assert!(immediate.open);
        assert!(!immediate.quiet_post_prompt);

        // Stale interaction (> 5s ago) folds again.
        core.feed_tab_user_interaction_at(tab_id, Instant::now() - Duration::from_secs(10));
        core.feed_permission_prompt(sample_prompt(1, 12, tab_id, PermissionPromptKind::Notifications));
        let model = core.model();
        let stale = model.permission_prompts.iter().find(|p| p.answer_id == 12).unwrap();
        assert!(!stale.open);
        assert!(stale.quiet_post_prompt);
    }

    #[test]
    fn remember_checkbox_and_private_tab_rules_update_site_info_correctly() {
        let core = StubBackend::new();
        let tab_id = core.model().active_tab.unwrap();

        // Normal tab, Geolocation, unchecked "Remember this decision" -> temporary AllowOnce, not persisted in site_info.
        core.feed_permission_prompt(sample_prompt(1, 20, tab_id, PermissionPromptKind::Geolocation));
        core.invoke(Command::PermissionPromptAnswer {
            view_id: 1,
            answer_id: 20,
            action: PermissionDecisionAction::Allow,
        })
        .unwrap();
        assert_eq!(
            core.model()
                .site_info
                .get("https://meet.example.org")
                .map(|s| s.permission_state(SitePermissionKind::Location)),
            None
        );

        // Checked "Remember this decision" -> AllowAlways persists in site_info.
        core.feed_permission_prompt(sample_prompt(1, 21, tab_id, PermissionPromptKind::Geolocation));
        core.invoke(Command::PermissionPromptSetRemember {
            view_id: 1,
            answer_id: 21,
            remember: true,
        })
        .unwrap();
        core.invoke(Command::PermissionPromptAnswer {
            view_id: 1,
            answer_id: 21,
            action: PermissionDecisionAction::Allow,
        })
        .unwrap();
        assert_eq!(
            core.model()
                .site_info
                .get("https://meet.example.org")
                .map(|s| s.permission_state(SitePermissionKind::Location)),
            Some(PermissionState::Allow)
        );

        // Clear all resets Location back to Prompt.
        core.invoke(Command::SitePermissionClearAll {
            permission: SitePermissionKind::Location,
        })
        .unwrap();
        assert_eq!(
            core.model()
                .site_info
                .get("https://meet.example.org")
                .map(|s| s.permission_state(SitePermissionKind::Location)),
            Some(PermissionState::Prompt)
        );
    }

    #[test]
    fn private_tab_never_remembers_or_persists_permission_decision() {
        let core = StubBackend::new();
        let tab_id = core.model().active_tab.unwrap();
        core.state.lock().unwrap().model.private_tabs.insert(tab_id);

        core.feed_permission_prompt(sample_prompt(2, 30, tab_id, PermissionPromptKind::Geolocation));
        let prompt = &core.model().permission_prompts[0];
        assert!(prompt.is_private);
        assert!(!prompt.shows_remember_checkbox());

        // Attempting to check remember in a private tab is ignored.
        core.invoke(Command::PermissionPromptSetRemember {
            view_id: 2,
            answer_id: 30,
            remember: true,
        })
        .unwrap();
        assert!(!core.model().permission_prompts[0].remember);

        core.invoke(Command::PermissionPromptAnswer {
            view_id: 2,
            answer_id: 30,
            action: PermissionDecisionAction::Allow,
        })
        .unwrap();
        assert!(!core.model().site_info.contains_key("https://meet.example.org"));
    }

    #[test]
    fn sharing_card_tracks_devices_mutes_stops_and_focuses_across_spaces() {
        let core = StubBackend::new();
        let target_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| t.space_id != core.model().active_space && t.space_id.is_some())
            .map(|t| (t.id, t.space_id.unwrap()))
            .expect("sample model has a tab in another space");

        core.feed_tab_device_usage(target_tab.0, Some(true), Some(true), None, Some(true));
        let sharing = core.model().tab_sharing.get(&target_tab.0).cloned().unwrap();
        assert!(sharing.camera && sharing.microphone && sharing.location);
        assert!(core.model().tab_microphone_in_use.contains(&target_tab.0));

        core.invoke(Command::SharingToggleMic {
            tab_id: Some(target_tab.0),
        })
        .unwrap();
        core.invoke(Command::SharingToggleCamera {
            tab_id: Some(target_tab.0),
        })
        .unwrap();
        let muted = core.model().tab_sharing.get(&target_tab.0).cloned().unwrap();
        assert!(muted.microphone_muted && muted.camera_muted);

        // Clicking sharing card switches both space and active tab.
        core.invoke(Command::SharingFocusTab { tab_id: target_tab.0 }).unwrap();
        assert_eq!(core.model().active_space, Some(target_tab.1));
        assert_eq!(core.model().active_tab, Some(target_tab.0));

        // Stopping sharing clears camera/mic/screen but leaves location intact if still active.
        core.invoke(Command::SharingStop {
            tab_id: Some(target_tab.0),
        })
        .unwrap();
        let after = core.model().tab_sharing.get(&target_tab.0).cloned().unwrap();
        assert!(!after.camera && !after.microphone && !after.screen);
        assert!(after.location);
        assert!(!core.model().tab_microphone_in_use.contains(&target_tab.0));
    }
}
