/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Adapter boundary between the browser core and the `AgentServer` process.

use crate::agent::{InstructionAttachment, InstructionId};
use crate::commands::CommandResult;
use crate::model::{AgentId, ConversationId, ModelEffort, ModelId, StepId, TabId};

/// Live CAPTCHA watch snapshot pushed from `BrowserCore` to `AgentServer` for human-in-the-loop coordination.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptchaStateUpdate {
    /// Tab URL reported by the watcher (empty when cleared).
    pub url: String,
    /// One-line human description of the detected CAPTCHA(s) (empty when cleared).
    pub text: String,
    /// Strongest live state across frames (`open`, `unchecked`, `failed`, `shown`, `checking`, `solved`, `none`).
    pub state: Option<String>,
    /// Short explanation of how the live state was inferred.
    pub how: Option<String>,
    /// Tells the sound that the challenge can be heard as from any other, where there is one.
    pub audio: Option<String>,
    /// Whether the page visibly shows an interactive CAPTCHA (`asks_on_page`).
    pub asks_on_page: bool,
    /// Whether any detection signal is currently recorded on the tab.
    pub has_detections: bool,
}

/// Browser-level agent automation & CAPTCHA subagent preferences synchronized to `AgentServer`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentSyncSettings {
    pub loop_enabled: bool,
    pub steal_focus: bool,
    pub captcha_enabled: bool,
    pub captcha_labels: bool,
    pub captcha_agent: String,
    pub captcha_model: String,
}

/// Receives AI agent lifecycle, conversation, settings, and instruction commands from the core and forwards them to
/// `AgentServer`.
pub trait AgentSource: Send + Sync {
    /// Sends a user prompt (and optional file paths) to an existing or new conversation.
    fn send(
        &self,
        conversation_id: Option<ConversationId>,
        tab_id: Option<TabId>,
        agent_id: Option<AgentId>,
        prompt: String,
        files: Vec<String>,
    ) -> CommandResult;

    /// Stops an active agent turn.
    fn stop(&self, conversation_id: Option<ConversationId>, tab_id: Option<TabId>) -> CommandResult;

    /// Starts a fresh idle conversation scoped to `tab_id` (optionally choosing `agent_id` without mutating prior chats).
    fn new_conversation(&self, tab_id: Option<TabId>, agent_id: Option<AgentId>) -> CommandResult;

    /// Sets the default agent (and switches the active idle conversation's agent on `tab_id` when applicable).
    fn select_agent(&self, agent_id: &AgentId, tab_id: Option<TabId>) -> CommandResult;

    /// Ensures the chosen agent's CLI/runtime connector is ready in the background (e.g., Antigravity connection).
    fn ensure_connected(&self, _agent_id: &AgentId) -> CommandResult {
        Ok(())
    }

    /// Sets the selected model for `agent_id` (`None` resets to the agent's default).
    fn set_model(&self, agent_id: &AgentId, model_id: Option<ModelId>) -> CommandResult;

    /// Sets the selected reasoning effort for `agent_id` (`None` resets to the agent's default).
    fn set_effort(&self, agent_id: &AgentId, effort: Option<ModelEffort>) -> CommandResult;

    /// Sets the selected context window choice for `agent_id` (`None` resets to default).
    fn set_context(&self, agent_id: &AgentId, context_id: Option<String>) -> CommandResult;

    /// Answers a pending confirmation step inside `conversation_id`.
    fn confirm(&self, conversation_id: ConversationId, step_id: StepId, allow: bool) -> CommandResult;

    /// Switches the active conversation shown on `tab_id` (or its home tab when `None`).
    fn switch_conversation(&self, conversation_id: ConversationId, tab_id: Option<TabId>) -> CommandResult;

    /// Marks `conversation_id` as seen by the user.
    fn mark_seen(&self, conversation_id: ConversationId) -> CommandResult;

    /// Dismisses a conversation from the cross-window roster.
    fn dismiss(&self, conversation_id: ConversationId) -> CommandResult;

    /// Adds a new saved agent instruction guideline.
    fn instruction_add(&self) -> CommandResult;

    /// Updates an existing saved agent instruction guideline.
    fn instruction_update(
        &self,
        id: InstructionId,
        enabled: Option<bool>,
        title: Option<String>,
        text: Option<String>,
    ) -> CommandResult;

    /// Removes a saved agent instruction guideline.
    fn instruction_remove(&self, id: InstructionId) -> CommandResult;

    /// Attaches or clears the file associated with a saved agent instruction guideline.
    fn instruction_set_file(&self, id: InstructionId, file: Option<InstructionAttachment>) -> CommandResult;

    /// Opens the trace log for the conversation on `tab_id`.
    fn open_log(&self, tab_id: Option<TabId>) -> CommandResult;

    /// Re-runs installed agent CLI detection.
    fn refresh_agents(&self) -> CommandResult;

    /// Refreshes the cached model catalog for `agent_id` (or all installed agents when `None`).
    fn refresh_models(&self, agent_id: Option<&AgentId>) -> CommandResult;

    /// Restarts the `AgentServer` process.
    fn restart_service(&self) -> CommandResult;

    /// Sends a user-initiated prompt from an interactive `ui_show` HTML page back to `conversation_id`.
    fn ui_bridge_prompt(&self, conversation_id: ConversationId, text: String) -> CommandResult;

    /// Notifies `AgentServer` that a browser tab was closed.
    fn on_tab_closed(&self, tab_id: TabId);

    /// Notifies `AgentServer` that a browser tab became active in the foreground (e.g., to deliver a deferred
    /// background-tab CAPTCHA prompt without having stolen focus earlier).
    fn on_tab_activated(&self, _tab_id: TabId) {}

    /// Notifies `AgentServer` that a tab's live CAPTCHA detection state changed (for human-in-the-loop handoff).
    fn on_captcha_state_changed(&self, tab_id: TabId, update: CaptchaStateUpdate);

    /// Asks the CAPTCHA subagent to immediately inspect and summarize the CAPTCHA on `tab_id` for the user.
    fn summarize_captcha(&self, _tab_id: Option<TabId>) -> CommandResult {
        Ok(())
    }

    /// Manually confirms that the user solved the CAPTCHA on `tab_id` and asks the held agent to resume.
    fn resume_captcha(&self, _tab_id: Option<TabId>) -> CommandResult {
        Ok(())
    }

    /// Synchronizes browser-level agent preferences to `AgentServer`.
    fn sync_settings(&self, _settings: AgentSyncSettings) {}
}
