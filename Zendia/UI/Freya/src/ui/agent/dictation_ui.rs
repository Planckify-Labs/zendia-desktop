/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Freya reactive context and overlays for Agent Chat speech-to-text dictation (`ZendiaWebChatDictation`) and native
//! Hub permission prompts (`ViewRequestPermission`).

use crate::dictation::{
    DictationController, DictationPhase, DictationStatusSnapshot, DictationUiEvent, hold_key_label,
    splice_dictated_text,
};
use crate::hub_adapter::{HubTabAdapter, PendingPermissionPrompt};
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconButton, IconSize, mix_color, use_interactive_feedback, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::page::PageSurface;
use crate::ui::panels::{DictationState, DockHostState};
use crate::ui::theme::{CONSENT_OVERLAY_LEVEL, POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use hub_protocol::{Web_Permissions_PermissionName, Web_Permissions_PromptOutcome, WebView_PermissionPromptKind};
use std::sync::Arc;
use zendia_browser_core::agent::AGENT_PANEL_ID;
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::SidePanelId;

/// Active hold-key session tracked across window-wide `keydown` / `keyup` / blur events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictationHold {
    pub code: Code,
    pub modifiers: Modifiers,
    pub started: bool,
    pub seq: u64,
}

/// Window-scoped reactive dictation and permission-prompt state shared between `browser.rs`, `AgentPanel`,
/// [`PermissionPromptOverlay`], and [`DictationDebugOverlay`].
#[derive(Clone, Copy)]
pub struct DictationUiContext {
    controller: State<Option<Arc<DictationController>>>,
    adapter: State<Option<Arc<HubTabAdapter>>>,
    pub status: State<DictationStatusSnapshot>,
    pub pending_prompts: State<Vec<PendingPermissionPrompt>>,
    /// Active hold-to-dictate key session (`#hold` in `ZendiaAgentDock.sys.mjs`).
    pub hold: State<Option<DictationHold>>,
    pub hold_seq: State<u64>,
    /// The hold key is still down after its modifier was let go of: what it repeats is not typed anywhere.
    let_go_key: State<Option<Code>>,
    /// Key was released while the microphone prompt was up: cancel once allowed and tell the user to hold again.
    pub end_when_listening: State<bool>,
    /// Enter / Send was pressed while listening or finishing: auto-send once dictation writes down what was heard.
    pub send_after_dictation: State<bool>,
    /// Whether the active dictation run produced any non-empty transcribed text.
    pub dictation_heard: State<bool>,
    /// `(before, after)` text slices around the cursor/selection when dictation began.
    pub dictated_anchor: State<Option<(String, String)>>,
    /// Live `(start, end)` byte selection in the agent composer, updated by `TextField`.
    pub composer_selection: State<(usize, usize)>,
    /// Transient notice shown in the composer hint (`(message, is_warning)`), cleared on the next key.
    pub notice: State<Option<(String, bool)>>,
    /// Sequence bumped whenever dictation completes with `send_after_dictation && dictation_heard`, observed by `AgentPanel`.
    pub auto_send_seq: State<u64>,
}

impl PartialEq for DictationUiContext {
    fn eq(&self, other: &Self) -> bool {
        self.status == other.status && self.pending_prompts == other.pending_prompts
    }
}

impl DictationUiContext {
    /// Returns whether a real Hub-backed [`DictationController`] is attached (false in gallery fixtures).
    pub fn has_live_controller(&self) -> bool {
        self.controller.peek().is_some()
    }

    pub fn phase(&self) -> DictationPhase {
        self.status.read().phase
    }

    pub fn phase_peek(&self) -> DictationPhase {
        self.status.peek().phase
    }

    pub fn is_active(&self) -> bool {
        self.phase().is_active()
    }

    pub fn is_active_peek(&self) -> bool {
        self.phase_peek().is_active()
    }

    pub fn is_prompting_peek(&self) -> bool {
        if let Some(ctrl) = self.controller.peek().as_ref() {
            ctrl.is_prompting()
        } else {
            self.status.peek().prompting
        }
    }

    pub fn warm_up(&mut self) {
        if let Some(ctrl) = self.controller.peek().as_ref() {
            ctrl.warm_up();
        }
    }

    /// Snapshots `(before, after)` around the composer's current selection/cursor and prepares per-run flags.
    fn snapshot_anchor(&mut self, composer_text: &str) {
        self.anchor_at_cursor(composer_text);
        self.notice.set_if_modified(None);
        self.send_after_dictation.set_if_modified(false);
        self.dictation_heard.set_if_modified(false);
    }

    fn anchor_at_cursor(&mut self, composer_text: &str) {
        let (raw_start, raw_end) = *self.composer_selection.peek();
        let len = composer_text.len();
        let start = clamp_char_boundary(composer_text, raw_start.min(len));
        let end = clamp_char_boundary(composer_text, raw_end.min(len).max(start));
        let (before, after) = if raw_start == 0 && raw_end == 0 && len > 0 {
            // If selection was never reported yet, append at end of existing text rather than prepending.
            (composer_text.to_string(), String::new())
        } else {
            (composer_text[..start].to_string(), composer_text[end..].to_string())
        };
        self.dictated_anchor.set(Some((before, after)));
    }

    /// Toggles dictation from the composer's microphone button (`#toggleDictation`).
    pub fn toggle_from_mic(&mut self, has_conversation: bool, composer_text: &str) {
        let Some(ctrl) = self.controller.peek().clone() else {
            return;
        };
        if !ctrl.is_active() {
            if !has_conversation {
                self.notice.set(Some(("No agent to dictate to.".to_string(), true)));
                return;
            }
            self.snapshot_anchor(composer_text);
        }
        ctrl.toggle();
    }

    /// Finishes dictation, keeping what was said so far (used when closing the agent panel).
    pub fn stop(&mut self) {
        if let Some(ctrl) = self.controller.peek().clone() {
            ctrl.stop();
        }
    }

    /// Cancels dictation without keeping what was said.
    pub fn cancel(&mut self) {
        self.send_after_dictation.set_if_modified(false);
        self.end_when_listening.set_if_modified(false);
        self.dictated_anchor.set(None);
        if let Some(ctrl) = self.controller.peek().clone() {
            ctrl.cancel();
        }
    }

    /// Handles Enter / Send pressed while dictation may be active (`#send` in `ZendiaAgentDock.sys.mjs`).
    ///
    /// Returns `true` when sending is deferred until dictation finishes writing down what was heard; returns `false`
    /// when the caller should proceed with sending immediately.
    pub fn intercept_send(&mut self) -> bool {
        let Some(ctrl) = self.controller.peek().clone() else {
            return false;
        };
        match ctrl.phase() {
            DictationPhase::Idle => false,
            DictationPhase::Connecting if ctrl.hears() => {
                self.send_after_dictation.set(true);
                ctrl.stop();
                true
            }
            DictationPhase::Connecting => {
                // Nothing said yet: cancel connecting and send whatever is already in the box.
                ctrl.cancel();
                false
            }
            DictationPhase::Listening => {
                self.send_after_dictation.set(true);
                ctrl.stop();
                true
            }
            DictationPhase::Finishing => {
                self.send_after_dictation.set(true);
                true
            }
        }
    }

    /// Clears transient status/warning notices on the next keypress when dictation is idle.
    pub fn clear_idle_status(&mut self) {
        if !self.is_active_peek() {
            self.notice.set_if_modified(None);
            let mut snap = self.status.peek().clone();
            if !snap.message.is_empty() {
                snap.message.clear();
                snap.warning = false;
                self.status.set(snap);
            }
        }
    }

    /// Window-wide hold-to-dictate `keydown` handler (`#onHoldKeyDown` + `#startHold` in `ZendiaAgentDock.sys.mjs`).
    ///
    /// Returns `true` if the event was consumed as the dictation hold key (including key repeats while held).
    pub fn on_hold_key_down(
        &mut self,
        e: &KeyboardEventData,
        hold_key_spec: &str,
        core: &CoreView,
        dock_state: &DockHostState,
    ) -> bool {
        if let Some(active_hold) = self.hold.peek().clone()
            && e.code == active_hold.code
        {
            // Swallow key repeats while held so nothing is typed into the page or panel.
            return true;
        }
        if !crate::ui::agent::panel::matches_dictation_hold_key(e, hold_key_spec) {
            return *self.let_go_key.peek() == Some(e.code);
        }
        self.let_go_key.set_if_modified(None);
        let seq = self.hold_seq.peek().wrapping_add(1);
        self.hold_seq.set(seq);
        let hold_mods = hold_modifiers_from_spec(hold_key_spec);
        let hold = DictationHold {
            code: e.code,
            modifiers: hold_mods,
            started: false,
            seq,
        };
        self.hold.set(Some(hold));

        let running = self.controller.peek().clone().filter(|ctrl| ctrl.is_active());
        if let Some(ctrl) = running {
            // The user speaks on while what they said before is written down. The text goes after that.
            if ctrl.phase() == DictationPhase::Finishing {
                self.mark_hold_started(seq);
                ctrl.start(true);
            }
            // Already dictating from the mic button: letting go of the hold key does not end it.
            return true;
        }

        let agent_panel_id = SidePanelId::new(AGENT_PANEL_ID);
        if !dock_state.is_agent_open() {
            core.invoke_or_log(Command::PanelOpen {
                panel_id: agent_panel_id,
                focus: true,
            });
        }

        let has_agent = {
            let model = core.model().peek();
            // NB: Which agents there are is only known a while after the start. Until then nobody is refused.
            model.agents.is_empty()
                || model.agents.iter().any(|a| a.available)
                || model
                    .active_tab
                    .and_then(|tid| model.active_conversation_for_tab(tid))
                    .is_some()
        };
        if !has_agent {
            self.notice.set(Some(("No agent to dictate to.".to_string(), true)));
            return true;
        }

        let Some(ctrl) = self.controller.peek().clone() else {
            return true;
        };
        self.mark_hold_started(seq);
        self.end_when_listening.set_if_modified(false);
        let current_text = dock_state.composer_text.peek().clone();
        self.snapshot_anchor(&current_text);
        ctrl.start(true);
        true
    }

    fn mark_hold_started(&mut self, seq: u64) {
        let current_hold = self.hold.peek().clone();
        if let Some(mut hold) = current_hold
            && hold.seq == seq
        {
            hold.started = true;
            self.hold.set(Some(hold));
        }
    }

    /// Window-wide hold-to-dictate `keyup` handler (`#onHoldKeyUp`).
    pub fn on_hold_key_up(&mut self, e: &KeyboardEventData, hold_key_spec: &str) -> bool {
        if *self.let_go_key.peek() == Some(e.code) {
            self.let_go_key.set(None);
            return true;
        }
        let Some(hold) = self.hold.peek().clone() else {
            return false;
        };
        let is_hold_code = e.code == hold.code;
        let is_hold_modifier = match e.key {
            Key::Named(NamedKey::Control) => hold.modifiers.contains(Modifiers::CONTROL),
            Key::Named(NamedKey::Alt) => hold.modifiers.contains(Modifiers::ALT),
            Key::Named(NamedKey::Shift) => hold.modifiers.contains(Modifiers::SHIFT),
            Key::Named(NamedKey::Meta) => hold.modifiers.contains(Modifiers::META),
            _ => false,
        };
        if !is_hold_code && !is_hold_modifier {
            return false;
        }
        self.release_hold(hold_key_spec);
        if !is_hold_code {
            self.let_go_key.set(Some(hold.code));
        }
        is_hold_code
    }

    /// The window has lost the keyboard, so it will not hear of the key any more: dictation must not stay stuck.
    pub fn on_window_blur(&mut self, hold_key_spec: &str) {
        self.let_go_key.set_if_modified(None);
        self.release_hold(hold_key_spec);
    }

    /// Releases an active hold-to-dictate session.
    fn release_hold(&mut self, hold_key_spec: &str) {
        let Some(hold) = self.hold.peek().clone() else {
            return;
        };
        self.hold.set(None);
        let Some(ctrl) = self.controller.peek().clone() else {
            return;
        };
        if !hold.started || !ctrl.is_active() {
            return;
        }
        if ctrl.is_prompting() && !ctrl.hears() {
            // Keep the permission prompt up for the user to answer; once allowed, cancel and notify.
            self.end_when_listening.set(true);
            return;
        }
        // Whatever was said so far is written down, also when the site is not there yet.
        if !ctrl.stop() {
            let key_label = hold_key_label(hold_key_spec);
            self.notice.set(Some((
                format!("Hold {key_label} until it says \u{201c}Speak now\u{201d}."),
                true,
            )));
        }
    }

    /// Returns the Hub `view_id` currently allowed to show a microphone prompt while dictation is active.
    pub fn active_prompt_view_id_peek(&self) -> Option<u64> {
        self.controller
            .peek()
            .as_ref()
            .and_then(|ctrl| ctrl.active_prompt_view_id())
            .or_else(|| self.status.peek().active_view_id)
    }

    /// Returns whether `view_id` is a non-dictation auxiliary view (such as a WebChat sidebar panel).
    pub fn is_non_dictation_auxiliary_view(&self, view_id: u64) -> bool {
        self.adapter
            .peek()
            .as_ref()
            .is_some_and(|adapter| adapter.is_auxiliary_view(view_id) && !adapter.is_dictation_view(view_id))
    }

    /// Selects the highest-priority pending permission prompt that should currently be visible in the window:
    /// (1) the active dictation view while dictating, (2) the active tab, (3) any sibling split-view pane or Glance
    /// preview tab currently on screen, or (4) an open non-dictation auxiliary view (e.g. a WebChat panel).
    pub fn select_visible_prompt(
        &self,
        prompts: &[PendingPermissionPrompt],
        dictation_view_id: Option<u64>,
        model: &zendia_browser_core::model::BrowserModel,
    ) -> Option<PendingPermissionPrompt> {
        let active_tab_view_id = model.active_tab().and_then(|t| t.view_id);
        let mut extra_visible_views: Vec<u64> = Vec::new();
        if let Some(group_id) = model.active_tab().and_then(|t| t.split_group_id)
            && let Some(group) = model.split_groups.iter().find(|g| g.id == group_id)
        {
            for &tid in &group.tab_ids {
                if let Some(vid) = model.tab(tid).and_then(|t| t.view_id)
                    && Some(vid) != active_tab_view_id
                {
                    extra_visible_views.push(vid);
                }
            }
        }
        if let Some(glance_vid) = model
            .glance
            .as_ref()
            .and_then(|g| model.tab(g.tab_id))
            .and_then(|t| t.view_id)
            && Some(glance_vid) != active_tab_view_id
        {
            extra_visible_views.push(glance_vid);
        }

        prompts
            .iter()
            .find(|p| dictation_view_id.is_some_and(|dv| dv == p.view_id))
            .or_else(|| {
                prompts
                    .iter()
                    .find(|p| active_tab_view_id.is_some_and(|tv| tv == p.view_id))
            })
            .or_else(|| prompts.iter().find(|p| extra_visible_views.contains(&p.view_id)))
            .or_else(|| prompts.iter().find(|p| self.is_non_dictation_auxiliary_view(p.view_id)))
            .cloned()
    }

    /// Answers a pending Hub permission prompt from [`PermissionPromptOverlay`].
    pub fn answer_permission_prompt(&self, view_id: u64, answer_id: u64, outcome: Web_Permissions_PromptOutcome) {
        if let Some(adapter) = self.adapter.peek().as_ref() {
            adapter.answer_permission_prompt(view_id, answer_id, outcome);
        }
    }

    /// Marks a pending Hub permission prompt as shown on screen (`ViewDidShowPermissionPrompt`).
    pub fn mark_permission_prompt_shown(&self, view_id: u64, answer_id: u64) {
        if let Some(adapter) = self.adapter.peek().as_ref() {
            adapter.mark_permission_prompt_shown(view_id, answer_id);
        }
    }

    /// Computes the display hint string for the agent panel composer, honoring hold-key wording and `send_after_dictation`.
    pub fn effective_status_hint(&self, hold_key_spec: &str) -> Option<(String, bool)> {
        if let Some((msg, warn)) = self.notice.read().clone() {
            return Some((msg, warn));
        }
        let snap = self.status.read();
        if snap.message.is_empty() {
            return None;
        }
        let mut msg = snap.message.clone();
        if snap.phase == DictationPhase::Listening && self.hold.read().as_ref().is_some_and(|h| h.started) {
            let key_label = hold_key_label(hold_key_spec);
            msg = msg.replace(
                "mic finishes \u{00b7} Enter sends",
                &format!("let go of {key_label} to finish"),
            );
        }
        if snap.phase.is_active() && *self.send_after_dictation.read() {
            msg = format!("{msg} \u{00b7} sends when done");
        }
        Some((msg, snap.warning))
    }
}

/// Installs [`DictationUiContext`] into Freya context and spawns the event pump syncing [`DictationController`] and
/// [`HubTabAdapter`] permission prompts into reactive state.
pub fn use_provide_dictation_ui(
    controller: Option<Arc<DictationController>>,
    adapter: Option<Arc<HubTabAdapter>>,
    dock_state: DockHostState,
    core: CoreView,
) -> DictationUiContext {
    let ctx = DictationUiContext {
        controller: use_state({
            let c = controller.clone();
            move || c
        }),
        adapter: use_state({
            let a = adapter.clone();
            move || a
        }),
        status: use_state(DictationStatusSnapshot::default),
        pending_prompts: use_state(Vec::<PendingPermissionPrompt>::new),
        hold: use_state(|| None::<DictationHold>),
        hold_seq: use_state(|| 0u64),
        let_go_key: use_state(|| None::<Code>),
        end_when_listening: use_state(|| false),
        send_after_dictation: use_state(|| false),
        dictation_heard: use_state(|| false),
        dictated_anchor: use_state(|| None::<(String, String)>),
        composer_selection: use_state(|| (0usize, 0usize)),
        notice: use_state(|| None::<(String, bool)>),
        auto_send_seq: use_state(|| 0u64),
    };
    use_provide_context(move || ctx);

    // Pump DictationController events onto the Freya UI thread.
    use_hook({
        let controller = controller.clone();
        let mut ctx = ctx;
        let mut dock_state = dock_state;
        let core = core.clone();
        move || {
            let Some(ctrl) = controller else {
                return;
            };
            let rx = ctrl.ui_receiver();
            spawn_in_window(async move {
                while let Ok(event) = rx.recv().await {
                    match event {
                        DictationUiEvent::State(snap) => {
                            let phase = snap.phase;
                            let active = phase.is_active();
                            // Sync legacy DockHostState::dictation + slide_keep_open so dock auto-hide stays paused.
                            let legacy = match phase {
                                DictationPhase::Idle => DictationState::Idle,
                                DictationPhase::Connecting | DictationPhase::Listening => DictationState::Listening,
                                DictationPhase::Finishing => DictationState::Processing,
                            };
                            dock_state.dictation.set_if_modified(legacy);
                            dock_state.slide_keep_open.set_if_modified(active);

                            if phase == DictationPhase::Listening && *ctx.end_when_listening.peek() {
                                // Allowed after the hold key was let go: nothing was said yet.
                                ctx.end_when_listening.set(false);
                                ctrl.cancel();
                                let key_label = hold_key_label(&core.model().peek().settings.dictation_hold_key);
                                ctx.notice.set(Some((
                                    format!("The microphone is allowed. Hold {key_label} and speak."),
                                    false,
                                )));
                                continue;
                            }

                            if !active {
                                ctx.dictated_anchor.set(None);
                                ctx.end_when_listening.set_if_modified(false);
                                let should_send = *ctx.send_after_dictation.peek() && *ctx.dictation_heard.peek();
                                ctx.send_after_dictation.set_if_modified(false);
                                ctx.status.set(snap);
                                if should_send {
                                    ctx.notice.set_if_modified(None);
                                    let next = ctx.auto_send_seq.peek().wrapping_add(1);
                                    ctx.auto_send_seq.set(next);
                                }
                            } else {
                                ctx.status.set(snap);
                            }
                        }
                        DictationUiEvent::GoesOn => {
                            let text = dock_state.composer_text.peek().clone();
                            ctx.anchor_at_cursor(&text);
                        }
                        DictationUiEvent::Text(text) => {
                            let Some((before, after)) = ctx.dictated_anchor.peek().clone() else {
                                continue;
                            };
                            let (next_val, cursor, heard) = splice_dictated_text(&before, &after, &text);
                            if heard {
                                ctx.dictation_heard.set_if_modified(true);
                            }
                            dock_state.composer_text.set(next_val);
                            ctx.composer_selection.set((cursor, cursor));
                        }
                    }
                }
            });
        }
    });

    // Pump Hub permission prompt updates onto the Freya UI thread.
    use_hook({
        let adapter = adapter;
        let mut pending_prompts = ctx.pending_prompts;
        move || {
            let Some(adapter) = adapter else {
                return;
            };
            let (tx, rx) = async_channel::unbounded::<Vec<PendingPermissionPrompt>>();
            adapter.set_permission_prompts_observer(move |prompts| {
                if crate::dictation::env_dictation_debug() {
                    eprintln!("[zendia dictation] pending permission prompts: {}", prompts.len());
                }
                let _ = tx.send_blocking(prompts);
            });
            spawn_in_window(async move {
                while let Ok(prompts) = rx.recv().await {
                    pending_prompts.set(prompts);
                }
            });
        }
    });

    ctx
}

/// Retrieves [`DictationUiContext`] if installed in the current Freya tree.
pub fn try_use_dictation_ui() -> Option<DictationUiContext> {
    try_consume_context::<DictationUiContext>()
}

/// Native Freya permission prompt card (`ViewRequestPermission`) supporting both active dictation views and regular tabs.
#[derive(Clone, PartialEq)]
pub struct PermissionPromptOverlay {
    key: DiffKey,
}

impl Default for PermissionPromptOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl PermissionPromptOverlay {
    pub fn new() -> Self {
        Self { key: DiffKey::None }
    }
}

impl KeyExt for PermissionPromptOverlay {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PermissionPromptOverlay {
    fn render(&self) -> impl IntoElement {
        let Some(dict_ctx) = try_use_dictation_ui() else {
            return rect().into_element();
        };
        let core = use_core();
        let theme = use_surface_theme();
        let prompts = dict_ctx.pending_prompts.read().clone();
        if prompts.is_empty() {
            return rect().into_element();
        }
        let dictation_view_id = dict_ctx
            .status
            .read()
            .active_view_id
            .or_else(|| dict_ctx.active_prompt_view_id_peek());
        let chosen = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
            dict_ctx.select_visible_prompt(&prompts, dictation_view_id, &model)
        };

        let Some(prompt) = chosen else {
            return rect().into_element();
        };

        // Notify Hub once this prompt is rendered on screen.
        dict_ctx.mark_permission_prompt_shown(prompt.view_id, prompt.answer_id);

        let is_dictation = dictation_view_id == Some(prompt.view_id);
        let origin = prompt.origin_label();
        let perm_label = prompt.permission_label();
        let icon_name = match prompt.request.name {
            Web_Permissions_PermissionName::Microphone => "microphone",
            Web_Permissions_PermissionName::Camera => "camera",
            Web_Permissions_PermissionName::Geolocation => "globe",
            Web_Permissions_PermissionName::Notifications => "bell",
        };
        let is_system_denied = prompt.request.kind == WebView_PermissionPromptKind::SystemDeniedNotice;
        let title = if is_system_denied {
            format!("System microphone access is disabled for {origin}")
        } else {
            format!("Allow {origin} to use your {perm_label}?")
        };
        let mut subtitle = if is_system_denied {
            "Enable microphone permission for Zendia in your operating system settings.".to_string()
        } else if is_dictation {
            "Used for agent chat speech-to-text dictation.".to_string()
        } else {
            format!("This site is requesting access to your {perm_label}.")
        };
        if !is_system_denied && prompt.request.show_os_hint {
            subtitle.push_str(&format!(" Your system may also ask to allow {perm_label} access."));
        }

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = match theme.scheme {
            ResolvedScheme::Light => Color::WHITE,
            ResolvedScheme::Dark => theme.color(ThemeRole::Ink),
        };
        let view_id = prompt.view_id;
        let answer_id = prompt.answer_id;

        let actions: Element = if is_system_denied {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0)
                .child(PromptActionButton {
                    label: "OK".to_string(),
                    primary: true,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        dict_ctx.answer_permission_prompt(view_id, answer_id, Web_Permissions_PromptOutcome::Dismissed);
                    }),
                    key: DiffKey::None,
                })
                .into_element()
        } else {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0)
                .child(PromptActionButton {
                    label: "Block".to_string(),
                    primary: false,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        dict_ctx.answer_permission_prompt(view_id, answer_id, Web_Permissions_PromptOutcome::Block);
                    }),
                    key: DiffKey::None,
                })
                .child(PromptActionButton {
                    label: "Allow this time".to_string(),
                    primary: false,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        dict_ctx.answer_permission_prompt(view_id, answer_id, Web_Permissions_PromptOutcome::AllowOnce);
                    }),
                    key: DiffKey::None,
                })
                .child(PromptActionButton {
                    label: "Allow".to_string(),
                    primary: true,
                    accent,
                    on_accent,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        dict_ctx.answer_permission_prompt(
                            view_id,
                            answer_id,
                            Web_Permissions_PromptOutcome::AllowAlways,
                        );
                    }),
                    key: DiffKey::None,
                })
                .into_element()
        };

        rect()
            .layer(Layer::OverlayLevel(CONSENT_OVERLAY_LEVEL))
            .position(Position::new_global().top(56.0).left(16.0))
            .child(
                surface_glass(14.0).child(
                    rect()
                        .width(Size::px(360.0))
                        .padding(Gaps::new(14.0, 16.0, 14.0, 16.0))
                        .spacing(10.0)
                        .corner_radius(CornerRadius::new_all(12.0))
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::Start)
                                .spacing(10.0)
                                .child(
                                    rect()
                                        .width(Size::px(30.0))
                                        .height(Size::px(30.0))
                                        .corner_radius(CornerRadius::new_all(999.0))
                                        .background(theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color())
                                        .center()
                                        .child(Icon::new(icon_name).size(IconSize::Regular).role(ThemeRole::Accent)),
                                )
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .spacing(3.0)
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(title)
                                                .font_size(13.0)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(theme.color(ThemeRole::Text)),
                                        )
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(subtitle)
                                                .font_size(11.5)
                                                .color(theme.color(ThemeRole::TextMuted)),
                                        ),
                                )
                                .child(
                                    IconButton::new("close", "Dismiss")
                                        .size(22.0)
                                        .icon_size(IconSize::Regular)
                                        .on_press(move |e: Event<PressEventData>| {
                                            e.stop_propagation();
                                            dict_ctx.answer_permission_prompt(
                                                view_id,
                                                answer_id,
                                                Web_Permissions_PromptOutcome::Dismissed,
                                            );
                                        }),
                                ),
                        )
                        .child(actions),
                ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct PromptActionButton {
    label: String,
    primary: bool,
    accent: Color,
    on_accent: Color,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for PromptActionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PromptActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let (bg, fg) = if self.primary {
            let hover = mix_color(self.accent, theme.color(ThemeRole::Text), 0.14);
            let press = mix_color(self.accent, Color::BLACK, 0.12);
            (fb.background(self.accent, hover, press), self.on_accent)
        } else {
            let base = theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color();
            let hover = theme.rgba(ThemeRole::Text).with_alpha(0.15).to_color();
            let press = theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color();
            (fb.background(base, hover, press), theme.color(ThemeRole::Text))
        };
        let on_press = self.on_press.clone();
        fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Fixed(8.0), Gaps::new(6.0, 12.0, 6.0, 12.0)))
                .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| on_press.call(e))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .font_weight(if self.primary {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(fg),
                ),
            Some(fb),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Bottom-left interactive debug preview of the hidden dictation pages (`ZENDIA_DICTATION_DEBUG=1` or
/// `zendia.dictation.debug`), matching `.zendia-dictation-host[debug]` in `zendia.css`.
#[derive(Clone, PartialEq)]
pub struct DictationDebugOverlay {
    key: DiffKey,
}

impl Default for DictationDebugOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl DictationDebugOverlay {
    pub fn new() -> Self {
        Self { key: DiffKey::None }
    }
}

impl KeyExt for DictationDebugOverlay {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DictationDebugOverlay {
    fn render(&self) -> impl IntoElement {
        let Some(dict_ctx) = try_use_dictation_ui() else {
            return rect().into_element();
        };
        let debug_views = dict_ctx.status.read().debug_views.clone();
        if debug_views.is_empty() {
            return rect().into_element();
        }
        let theme = use_theme();
        let accent = theme.color(ThemeRole::Accent);
        let on_accent = match theme.scheme {
            ResolvedScheme::Light => Color::WHITE,
            ResolvedScheme::Dark => theme.color(ThemeRole::Ink),
        };

        let mut row = rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 1))
            .position(Position::new_global().bottom(12.0).left(12.0))
            .direction(Direction::Horizontal)
            .spacing(8.0);

        for view in debug_views {
            let title = format!("{} \u{00b7} {} \u{00b7} {}", view.site_name, view.state, view.url);
            row = row.child(
                surface_glass(12.0).child(
                    rect()
                        .width(Size::px(440.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        // The accent ring says dictation is listening.
                        .border(Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(accent))
                        .overflow(Overflow::Clip)
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                                .background(accent)
                                .child(
                                    label()
                                        .width(Size::fill())
                                        .text(title)
                                        .font_size(11.0)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(on_accent)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        )
                        .child(
                            PageSurface::for_view(view.view_id)
                                .width(Size::px(440.0))
                                .height(Size::px(620.0)),
                        ),
                ),
            );
        }

        row.into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn clamp_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn hold_modifiers_from_spec(spec: &str) -> Modifiers {
    let mut mods = Modifiers::empty();
    let trimmed = spec.trim();
    let Some(inner) = trimmed.strip_prefix('<').and_then(|s| s.strip_suffix('>')) else {
        return mods;
    };
    let parts: Vec<&str> = inner.split('-').filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 {
        return mods;
    }
    for part in &parts[..parts.len() - 1] {
        match *part {
            "C" | "c" => mods |= Modifiers::CONTROL,
            "A" | "a" | "M" | "m" => mods |= Modifiers::ALT,
            "S" | "s" => mods |= Modifiers::SHIFT,
            "D" | "d" => mods |= Modifiers::META,
            _ => {}
        }
    }
    mods
}
