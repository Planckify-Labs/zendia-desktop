/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Background Tabs domain model, ownership metadata, scope filtering, and urgency-sorted grouping.
//!
//! Background tabs are full browser tabs kept strictly off the main sidebar tab list. They fall into two
//! distinct lanes:
//! - Agent tabs, grouped under their owning AI agent and conversation/run.
//! - User background tabs (`My Background Tabs`), created or demoted by the user and separated from agent tabs.

use crate::agent::{RosterGroup, derive_roster_state_with_work};
use crate::model::{AgentId, BrowserModel, ConversationId, ConversationStatus, FaviconImage, TabId, TabKind};
use std::collections::BTreeMap;

/// Who created and owns a background tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackgroundTabOwner {
    /// Created by the user or moved out of the main tab list into `My Background Tabs`.
    User,
    /// Opened by an AI agent during a conversation/run.
    Agent {
        agent_id: AgentId,
        conversation_id: ConversationId,
        /// Snapshot of the run title retained even if the conversation is later dismissed.
        run_title: String,
    },
}

impl BackgroundTabOwner {
    pub fn user() -> Self {
        Self::User
    }

    pub fn agent(agent_id: AgentId, conversation_id: ConversationId, run_title: impl Into<String>) -> Self {
        Self::Agent {
            agent_id,
            conversation_id,
            run_title: run_title.into(),
        }
    }

    pub fn is_user(&self) -> bool {
        matches!(self, Self::User)
    }

    pub fn is_agent(&self) -> bool {
        matches!(self, Self::Agent { .. })
    }

    pub fn conversation_id(&self) -> Option<ConversationId> {
        match self {
            Self::Agent { conversation_id, .. } => Some(*conversation_id),
            Self::User => None,
        }
    }

    pub fn agent_id(&self) -> Option<&AgentId> {
        match self {
            Self::Agent { agent_id, .. } => Some(agent_id),
            Self::User => None,
        }
    }
}

/// Active lane filter in the floating Background Tabs UI.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackgroundTabsScope {
    #[default]
    All,
    Agents,
    User,
}

impl BackgroundTabsScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Agents => "agents",
            Self::User => "user",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "all" => Some(Self::All),
            "agent" | "agents" => Some(Self::Agents),
            "user" | "mine" | "my" => Some(Self::User),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Agents => "Agents",
            Self::User => "Mine",
        }
    }
}

/// Urgency-ordered lifecycle status for one agent background-tab group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BackgroundAgentGroupStatus {
    NeedsYou,
    Working,
    Finished,
    Idle,
    Stopped,
}

impl BackgroundAgentGroupStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "Needs you",
            Self::Working => "Working",
            Self::Finished => "Done",
            Self::Idle => "Idle",
            Self::Stopped => "Ended",
        }
    }

    pub fn is_finished_or_stopped(self) -> bool {
        matches!(self, Self::Finished | Self::Idle | Self::Stopped)
    }
}

/// View-ready metadata for one background tab row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundTabRow {
    pub tab_id: TabId,
    pub title: String,
    pub url: String,
    pub host: String,
    pub favicon: Option<String>,
    pub favicon_image: Option<FaviconImage>,
    pub is_loading: bool,
    pub is_audible: bool,
    pub is_muted: bool,
    pub is_unloaded: bool,
    pub is_driving: bool,
    pub needs_attention: bool,
    pub is_pinned: bool,
    pub owner: BackgroundTabOwner,
}

/// One agent conversation's group of background tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundAgentGroup {
    pub agent_id: AgentId,
    pub agent_name: String,
    pub agent_icon: String,
    pub agent_accent_rgb: (u8, u8, u8),
    pub conversation_id: ConversationId,
    pub run_title: String,
    pub conversation_exists: bool,
    pub status: BackgroundAgentGroupStatus,
    pub elapsed_secs: u64,
    pub tabs: Vec<BackgroundTabRow>,
}

/// Complete grouped, filtered, and counted view state for the Background Tabs UI.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackgroundTabsViewModel {
    pub agent_groups: Vec<BackgroundAgentGroup>,
    pub user_tabs: Vec<BackgroundTabRow>,
    pub total_count: usize,
    pub agent_tab_count: usize,
    pub user_tab_count: usize,
    pub pinned_count: usize,
    pub finished_agent_tab_count: usize,
    pub working_agent_count: usize,
    pub needs_attention_count: usize,
}

impl BackgroundTabsViewModel {
    /// Flat tab order matching the visible UI (agent groups top-to-bottom, then user tabs).
    pub fn ordered_tab_ids(&self, collapsed_conversations: &std::collections::HashSet<u64>) -> Vec<TabId> {
        let mut ids = Vec::with_capacity(self.agent_tab_count + self.user_tab_count);
        for group in &self.agent_groups {
            if collapsed_conversations.contains(&group.conversation_id.0) {
                continue;
            }
            for row in &group.tabs {
                ids.push(row.tab_id);
            }
        }
        for row in &self.user_tabs {
            ids.push(row.tab_id);
        }
        ids
    }
}

/// Extracts a concise host label for a tab row (`https://music.youtube.com/watch?...` -> `music.youtube.com`).
pub fn display_host(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed == "about:blank" || trimmed == "about:newtab" {
        return "New background tab".to_string();
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if let Some(host) = parsed.host_str() {
            let clean = host.strip_prefix("www.").unwrap_or(host);
            if let Some(port) = parsed.port() {
                return format!("{clean}:{port}");
            }
            return clean.to_string();
        }
        return parsed.scheme().to_string();
    }
    trimmed.to_string()
}

/// Returns whether the owning agent conversation of `conversation_id` is finished, idle, stopped, or already removed.
pub fn is_agent_run_finished(model: &BrowserModel, conversation_id: ConversationId) -> bool {
    match model.conversations.iter().find(|c| c.id == conversation_id) {
        Some(conv) => !matches!(
            conv.status,
            ConversationStatus::Working | ConversationStatus::WaitingForUser
        ),
        None => true,
    }
}

/// Builds the grouped, filtered, urgency-ordered view model for the floating Background Tabs UI.
pub fn build_background_tabs_view(
    model: &BrowserModel,
    scope: BackgroundTabsScope,
    query: &str,
) -> BackgroundTabsViewModel {
    let needle = query.trim().to_ascii_lowercase();
    let mut all_agent_groups: BTreeMap<(u64, String), BackgroundAgentGroup> = BTreeMap::new();
    let mut all_user_tabs: Vec<BackgroundTabRow> = Vec::new();

    let mut total_count = 0usize;
    let mut agent_tab_count = 0usize;
    let mut user_tab_count = 0usize;
    let mut pinned_count = 0usize;
    let mut needs_attention_count = 0usize;

    for tab in &model.tabs {
        if tab.kind != TabKind::Background {
            continue;
        }
        total_count += 1;
        let owner = model
            .background_tabs
            .get(&tab.id)
            .cloned()
            .unwrap_or(BackgroundTabOwner::User);
        let is_unloaded = model.is_tab_unloaded(tab.id);
        let is_driving = model.driving_tabs.contains_key(&tab.id);
        let show_subagent_ui = crate::captcha::captcha_subagent_ui_visible();
        let needs_attention = show_subagent_ui && model.tab_captcha_findings.contains_key(&tab.id);
        let is_pinned = model.is_background_tab_pinned(tab.id);
        if needs_attention {
            needs_attention_count += 1;
        }
        if is_pinned {
            pinned_count += 1;
        }

        let row = BackgroundTabRow {
            tab_id: tab.id,
            title: tab.display_title(),
            url: tab.url.clone(),
            host: display_host(&tab.url),
            favicon: tab.favicon.clone(),
            favicon_image: tab.favicon_image.clone(),
            is_loading: tab.is_loading,
            is_audible: tab.is_audible,
            is_muted: tab.is_muted,
            is_unloaded,
            is_driving,
            needs_attention,
            is_pinned,
            owner: owner.clone(),
        };

        match owner {
            BackgroundTabOwner::User => {
                user_tab_count += 1;
                all_user_tabs.push(row);
            }
            BackgroundTabOwner::Agent {
                agent_id,
                conversation_id,
                run_title,
            } => {
                agent_tab_count += 1;
                let key = (conversation_id.0, agent_id.0.clone());
                let group = all_agent_groups.entry(key).or_insert_with(|| {
                    let agent_rec = model.agent(&agent_id);
                    let agent_name = agent_rec.map(|a| a.name.clone()).unwrap_or_else(|| agent_id.0.clone());
                    let agent_icon = agent_rec
                        .map(|a| a.icon.clone())
                        .unwrap_or_else(|| format!("agent-{}", agent_id.0));
                    let agent_accent_rgb = agent_rec.map(|a| a.accent_rgb).unwrap_or((130, 170, 255));
                    let conv = model.conversations.iter().find(|c| c.id == conversation_id);
                    let (resolved_title, conversation_exists, status, elapsed_secs) = match conv {
                        Some(c) => {
                            let captcha_holds = show_subagent_ui
                                && (c
                                    .tab_id
                                    .is_some_and(|tid| model.tab_captcha_findings.contains_key(&tid))
                                    || model.conversation_tabs.get(&c.id).is_some_and(|tabs| {
                                        tabs.iter().any(|tid| model.tab_captcha_findings.contains_key(tid))
                                    }));
                            let roster =
                                derive_roster_state_with_work(c, captcha_holds, model.conversation_work.get(&c.id));
                            let group_status = match roster.group {
                                RosterGroup::NeedsYou => BackgroundAgentGroupStatus::NeedsYou,
                                RosterGroup::Working => BackgroundAgentGroupStatus::Working,
                                RosterGroup::Finished => BackgroundAgentGroupStatus::Finished,
                                RosterGroup::Idle => match c.status {
                                    ConversationStatus::Stopped => BackgroundAgentGroupStatus::Stopped,
                                    ConversationStatus::Finished => BackgroundAgentGroupStatus::Finished,
                                    _ => BackgroundAgentGroupStatus::Idle,
                                },
                            };
                            let title = if !c.title.trim().is_empty() {
                                c.title.clone()
                            } else if !run_title.trim().is_empty() {
                                run_title.clone()
                            } else {
                                "Agent run".to_string()
                            };
                            (title, true, group_status, c.elapsed_secs)
                        }
                        None => {
                            let title = if !run_title.trim().is_empty() {
                                run_title.clone()
                            } else {
                                "Ended run".to_string()
                            };
                            (title, false, BackgroundAgentGroupStatus::Stopped, 0)
                        }
                    };
                    BackgroundAgentGroup {
                        agent_id: agent_id.clone(),
                        agent_name,
                        agent_icon,
                        agent_accent_rgb,
                        conversation_id,
                        run_title: resolved_title,
                        conversation_exists,
                        status,
                        elapsed_secs,
                        tabs: Vec::new(),
                    }
                });
                if row.needs_attention {
                    group.status = BackgroundAgentGroupStatus::NeedsYou;
                } else if row.is_driving && group.status > BackgroundAgentGroupStatus::Working {
                    group.status = BackgroundAgentGroupStatus::Working;
                }
                group.tabs.push(row);
            }
        }
    }

    let mut working_agent_count = 0usize;
    let mut finished_agent_tab_count = 0usize;
    for group in all_agent_groups.values() {
        if matches!(
            group.status,
            BackgroundAgentGroupStatus::Working | BackgroundAgentGroupStatus::NeedsYou
        ) {
            working_agent_count += 1;
        }
        if group.status.is_finished_or_stopped() {
            finished_agent_tab_count += group.tabs.len();
        }
    }

    let matches_row = |row: &BackgroundTabRow, extra: Option<(&str, &str)>| -> bool {
        if needle.is_empty() {
            return true;
        }
        if row.title.to_ascii_lowercase().contains(&needle)
            || row.url.to_ascii_lowercase().contains(&needle)
            || row.host.to_ascii_lowercase().contains(&needle)
        {
            return true;
        }
        if let Some((agent_name, run_title)) = extra
            && (agent_name.to_ascii_lowercase().contains(&needle) || run_title.to_ascii_lowercase().contains(&needle))
        {
            return true;
        }
        false
    };

    let mut agent_groups = Vec::new();
    if matches!(scope, BackgroundTabsScope::All | BackgroundTabsScope::Agents) {
        for mut group in all_agent_groups.into_values() {
            let group_meta = (group.agent_name.as_str(), group.run_title.as_str());
            group.tabs.retain(|row| matches_row(row, Some(group_meta)));
            if !group.tabs.is_empty() {
                agent_groups.push(group);
            }
        }
        agent_groups.sort_by(|a, b| {
            a.status
                .cmp(&b.status)
                .then_with(|| b.conversation_id.0.cmp(&a.conversation_id.0))
        });
    }

    all_user_tabs.sort_by_key(|row| !row.is_pinned);

    let mut user_tabs = Vec::new();
    if matches!(scope, BackgroundTabsScope::All | BackgroundTabsScope::User) {
        user_tabs = all_user_tabs.into_iter().filter(|row| matches_row(row, None)).collect();
    }

    BackgroundTabsViewModel {
        agent_groups,
        user_tabs,
        total_count,
        agent_tab_count,
        user_tab_count,
        pinned_count,
        finished_agent_tab_count,
        working_agent_count,
        needs_attention_count,
    }
}

/// Light summary used by the sidebar ambient chip without allocating full row lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackgroundTabsSummary {
    pub total: usize,
    pub agent_tabs: usize,
    pub user_tabs: usize,
    pub working_agents: usize,
    pub needs_attention: usize,
}

/// Computes ambient badge counts for the sidebar utility chip.
pub fn background_tabs_summary(model: &BrowserModel) -> BackgroundTabsSummary {
    let mut summary = BackgroundTabsSummary::default();
    let mut working_convs = std::collections::BTreeSet::new();
    for tab in &model.tabs {
        if tab.kind != TabKind::Background {
            continue;
        }
        summary.total += 1;
        if crate::captcha::captcha_subagent_ui_visible() && model.tab_captcha_findings.contains_key(&tab.id) {
            summary.needs_attention += 1;
        }
        match model.background_tabs.get(&tab.id) {
            Some(BackgroundTabOwner::Agent { conversation_id, .. }) => {
                summary.agent_tabs += 1;
                let running = model.driving_tabs.contains_key(&tab.id)
                    || model.conversations.iter().any(|c| {
                        c.id == *conversation_id
                            && matches!(
                                c.status,
                                ConversationStatus::Working | ConversationStatus::WaitingForUser
                            )
                    });
                if running {
                    working_convs.insert(*conversation_id);
                }
            }
            _ => {
                summary.user_tabs += 1;
            }
        }
    }
    summary.working_agents = working_convs.len();
    summary
}

/// Parses `background_tabs.*` commands from dotted name + key/value arguments.
pub fn parse_command(
    name: &str,
    args: &[(String, String)],
) -> Result<Option<crate::commands::Command>, crate::commands::CommandError> {
    use crate::commands::{Command, CommandError};
    let find = |k: &str| args.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
    let parse_opt_u64 = |k: &str| -> Result<Option<u64>, CommandError> {
        match find(k) {
            None => Ok(None),
            Some(v) => v.parse::<u64>().map(Some).map_err(|_| CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("argument `{k}` expected integer id, got `{v}`"),
            }),
        }
    };
    let parse_req_u64 = |k: &str| -> Result<u64, CommandError> {
        parse_opt_u64(k)?.ok_or_else(|| CommandError::InvalidArgument {
            command: name.to_string(),
            message: format!("missing required argument `{k}`"),
        })
    };
    let parse_bool = |k: &str, default: bool| -> Result<bool, CommandError> {
        match find(k) {
            None => Ok(default),
            Some("true") => Ok(true),
            Some("false") => Ok(false),
            Some(v) => Err(CommandError::InvalidArgument {
                command: name.to_string(),
                message: format!("argument `{k}` expected bool, got `{v}`"),
            }),
        }
    };

    let cmd = match name {
        "background_tabs.toggle" => Command::BackgroundTabsToggle,
        "background_tabs.open" => {
            let scope = match find("scope") {
                None => None,
                Some(raw) => Some(
                    BackgroundTabsScope::parse(raw).ok_or_else(|| CommandError::InvalidArgument {
                        command: name.to_string(),
                        message: format!("unknown background tabs scope `{raw}`"),
                    })?,
                ),
            };
            Command::BackgroundTabsOpen {
                select_tab: parse_opt_u64("tab_id")?.map(TabId),
                scope,
                collapse_rail: parse_bool("collapse_rail", false)?,
            }
        }
        "background_tabs.close" => Command::BackgroundTabsClose,
        "background_tabs.new" => Command::BackgroundTabNew {
            url: find("url").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            open_ui: parse_bool("open_ui", false)?,
        },
        "background_tabs.promote" => Command::BackgroundTabPromote {
            tab_id: TabId(parse_req_u64("tab_id")?),
        },
        "background_tabs.demote" => Command::BackgroundTabDemote {
            tab_id: parse_opt_u64("tab_id")?.map(TabId),
        },
        "background_tabs.toggle_pin" => Command::BackgroundTabTogglePin {
            tab_id: TabId(parse_req_u64("tab_id")?),
        },
        "background_tabs.sleep" => Command::BackgroundTabSleep {
            tab_id: TabId(parse_req_u64("tab_id")?),
        },
        "background_tabs.wake" => Command::BackgroundTabWake {
            tab_id: TabId(parse_req_u64("tab_id")?),
        },
        "background_tabs.close_tab" => Command::BackgroundTabClose {
            tab_id: TabId(parse_req_u64("tab_id")?),
        },
        "background_tabs.close_agent_run" => Command::BackgroundTabsCloseAgentRun {
            conversation_id: ConversationId(parse_req_u64("conversation_id")?),
        },
        "background_tabs.close_finished" => Command::BackgroundTabsCloseFinishedAgents,
        _ => return Ok(None),
    };
    Ok(Some(cmd))
}

/// Built-in command descriptors for Background Tabs (surfaced in the command palette and shortcuts settings).
pub fn command_descriptors() -> Vec<crate::commands::CommandDescriptor> {
    use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
    vec![
        CommandDescriptor {
            name: "background_tabs.toggle".to_string(),
            title: "Background Tabs".to_string(),
            description: "Toggle the floating Background Tabs manager for agent and user background tabs".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "background_tabs.open".to_string(),
            title: "Open Background Tabs".to_string(),
            description: "Open the floating Background Tabs view, optionally selecting a tab or lane".to_string(),
            arguments: vec![
                ArgumentSchema::new("tab_id", ArgumentType::TabId, false, "Background tab to select"),
                ArgumentSchema::new("scope", ArgumentType::String, false, "all, agents, or user"),
                ArgumentSchema::new(
                    "collapse_rail",
                    ArgumentType::Bool,
                    false,
                    "Start with the sidebar rail collapsed",
                ),
            ],
        },
        CommandDescriptor {
            name: "background_tabs.close".to_string(),
            title: "Close Background Tabs View".to_string(),
            description: "Dismiss the floating Background Tabs overlay".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "background_tabs.new".to_string(),
            title: "New Background Tab".to_string(),
            description: "Open a new user background tab outside the main tab list".to_string(),
            arguments: vec![
                ArgumentSchema::new("url", ArgumentType::String, false, "Initial URL or search query"),
                ArgumentSchema::new("open_ui", ArgumentType::Bool, false, "Open the floating view to it"),
            ],
        },
        CommandDescriptor {
            name: "background_tabs.promote".to_string(),
            title: "Move Background Tab to Main Tabs".to_string(),
            description: "Move a background tab into the current space's main tab list and activate it".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Background tab to promote",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.demote".to_string(),
            title: "Move Tab to Background Tabs".to_string(),
            description: "Move the current (or given) main tab into My Background Tabs off the sidebar".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                false,
                "Main tab to move to Background Tabs",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.toggle_pin".to_string(),
            title: "Pin or Unpin Background Tab".to_string(),
            description: "Pin a background tab so it persists across window closes and restarts, or unpin it"
                .to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Background tab to pin or unpin",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.sleep".to_string(),
            title: "Sleep Background Tab".to_string(),
            description: "Unload a background tab to free memory while keeping it parked".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Background tab to sleep",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.wake".to_string(),
            title: "Wake Background Tab".to_string(),
            description: "Reload a sleeping background tab in place".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Background tab to wake",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.close_tab".to_string(),
            title: "Close Background Tab".to_string(),
            description: "Close one background tab without affecting the main tab strip".to_string(),
            arguments: vec![ArgumentSchema::new(
                "tab_id",
                ArgumentType::TabId,
                true,
                "Background tab to close",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.close_agent_run".to_string(),
            title: "Close Agent Run's Background Tabs".to_string(),
            description: "Close all background tabs opened by one agent conversation".to_string(),
            arguments: vec![ArgumentSchema::new(
                "conversation_id",
                ArgumentType::ConversationId,
                true,
                "Agent conversation whose background tabs to close",
            )],
        },
        CommandDescriptor {
            name: "background_tabs.close_finished".to_string(),
            title: "Close Finished Agent Background Tabs".to_string(),
            description: "Close background tabs belonging to finished or ended agent runs".to_string(),
            arguments: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Agent, Conversation, ModelId, Tab};

    fn make_tab(id: u64, kind: TabKind, title: &str, url: &str) -> Tab {
        Tab {
            id: TabId(id),
            view_id: Some(id),
            space_id: None,
            folder_id: None,
            split_group_id: None,
            kind,
            title: title.to_string(),
            custom_title: None,
            url: url.to_string(),
            favicon: None,
            favicon_image: None,
            is_loading: false,
            can_navigate_back: false,
            can_navigate_forward: false,
            can_undo: false,
            can_redo: false,
            is_node_picker_active: false,
            is_audible: false,
            is_muted: false,
            closing: false,
        }
    }

    #[test]
    fn separates_agent_and_user_background_tabs_and_sorts_by_urgency() {
        use crate::BrowserCore;
        let mut model = crate::stub::StubBackend::new().model();
        model.agents.clear();
        model.conversations.clear();
        model.tabs.clear();
        model.background_tabs.clear();
        model.driving_tabs.clear();
        model.agents.push(Agent {
            id: AgentId::new("claude-code"),
            name: "Claude Code".to_string(),
            description: String::new(),
            icon: "agent-claude".to_string(),
            accent_rgb: (217, 119, 87),
            available: true,
        });
        model.agents.push(Agent {
            id: AgentId::new("codex"),
            name: "Codex".to_string(),
            description: String::new(),
            icon: "agent-codex".to_string(),
            accent_rgb: (122, 157, 255),
            available: true,
        });
        model.conversations.push(Conversation {
            id: ConversationId(1),
            agent_id: AgentId::new("claude-code"),
            tab_id: Some(TabId(10)),
            title: "Compare GPU prices".to_string(),
            model_id: ModelId::new("sonnet"),
            status: ConversationStatus::Finished,
            steps: Vec::new(),
            unseen: false,
            elapsed_secs: 12,
        });
        model.conversations.push(Conversation {
            id: ConversationId(2),
            agent_id: AgentId::new("codex"),
            tab_id: Some(TabId(20)),
            title: "Check CI failures".to_string(),
            model_id: ModelId::new("o3"),
            status: ConversationStatus::Working,
            steps: Vec::new(),
            unseen: false,
            elapsed_secs: 5,
        });

        model
            .tabs
            .push(make_tab(1, TabKind::Normal, "Main tab", "https://example.org"));
        model.tabs.push(make_tab(
            10,
            TabKind::Background,
            "PCPartPicker",
            "https://pcpartpicker.com/list",
        ));
        model.tabs.push(make_tab(
            20,
            TabKind::Background,
            "GitHub Actions",
            "https://github.com/actions",
        ));
        model.tabs.push(make_tab(
            30,
            TabKind::Background,
            "YouTube Music",
            "https://music.youtube.com",
        ));

        model.background_tabs.insert(
            TabId(10),
            BackgroundTabOwner::agent(AgentId::new("claude-code"), ConversationId(1), "Compare GPU prices"),
        );
        model.background_tabs.insert(
            TabId(20),
            BackgroundTabOwner::agent(AgentId::new("codex"), ConversationId(2), "Check CI failures"),
        );
        model.background_tabs.insert(TabId(30), BackgroundTabOwner::User);
        model.driving_tabs.insert(TabId(20), AgentId::new("codex"));

        let view = build_background_tabs_view(&model, BackgroundTabsScope::All, "");
        assert_eq!(view.total_count, 3);
        assert_eq!(view.agent_tab_count, 2);
        assert_eq!(view.user_tab_count, 1);
        assert_eq!(view.working_agent_count, 1);
        assert_eq!(view.finished_agent_tab_count, 1);
        assert_eq!(view.agent_groups.len(), 2);
        // Working Codex run sorts before Finished Claude Code run.
        assert_eq!(view.agent_groups[0].agent_id, AgentId::new("codex"));
        assert_eq!(view.agent_groups[0].status, BackgroundAgentGroupStatus::Working);
        assert!(view.agent_groups[0].tabs[0].is_driving);
        assert_eq!(view.agent_groups[1].agent_id, AgentId::new("claude-code"));
        assert_eq!(view.agent_groups[1].status, BackgroundAgentGroupStatus::Finished);
        assert_eq!(view.user_tabs.len(), 1);
        assert_eq!(view.user_tabs[0].tab_id, TabId(30));

        // Scope filtering separates lanes strictly.
        let agents_only = build_background_tabs_view(&model, BackgroundTabsScope::Agents, "");
        assert_eq!(agents_only.agent_groups.len(), 2);
        assert!(agents_only.user_tabs.is_empty());

        let user_only = build_background_tabs_view(&model, BackgroundTabsScope::User, "");
        assert!(user_only.agent_groups.is_empty());
        assert_eq!(user_only.user_tabs.len(), 1);

        // Query filtering matches agent name as well as tab title/host.
        let by_agent = build_background_tabs_view(&model, BackgroundTabsScope::All, "claude");
        assert_eq!(by_agent.agent_groups.len(), 1);
        assert_eq!(by_agent.agent_groups[0].tabs[0].tab_id, TabId(10));
        assert!(by_agent.user_tabs.is_empty());
    }

    #[test]
    fn pinned_user_background_tabs_sort_before_unpinned_and_count_accurately() {
        use crate::BrowserCore;
        let mut model = crate::stub::StubBackend::new().model();
        model.tabs.clear();
        model.background_tabs.clear();
        model.pinned_background_tabs.clear();

        model.tabs.push(make_tab(
            40,
            TabKind::Background,
            "Ephemeral A",
            "https://ephemeral-a.example",
        ));
        model.tabs.push(make_tab(
            41,
            TabKind::Background,
            "Pinned B",
            "https://pinned-b.example",
        ));
        model.tabs.push(make_tab(
            42,
            TabKind::Background,
            "Ephemeral C",
            "https://ephemeral-c.example",
        ));
        model.tabs.push(make_tab(
            43,
            TabKind::Background,
            "Pinned D",
            "https://pinned-d.example",
        ));
        for id in [40, 41, 42, 43] {
            model.background_tabs.insert(TabId(id), BackgroundTabOwner::User);
        }
        model.pinned_background_tabs.insert(TabId(41));
        model.pinned_background_tabs.insert(TabId(43));

        let view = build_background_tabs_view(&model, BackgroundTabsScope::All, "");
        assert_eq!(view.pinned_count, 2);
        assert_eq!(view.user_tab_count, 4);
        let ordered_ids: Vec<TabId> = view.user_tabs.iter().map(|r| r.tab_id).collect();
        // Pinned tabs come first (in stable relative order), followed by unpinned tabs (in stable relative order).
        assert_eq!(ordered_ids, vec![TabId(41), TabId(43), TabId(40), TabId(42)]);
        assert!(view.user_tabs[0].is_pinned);
        assert!(view.user_tabs[1].is_pinned);
        assert!(!view.user_tabs[2].is_pinned);
        assert!(!view.user_tabs[3].is_pinned);

        let parsed = crate::commands::Command::from_name_and_args(
            "background_tabs.toggle_pin",
            &[("tab_id".to_string(), "41".to_string())],
        )
        .unwrap();
        assert_eq!(
            parsed,
            crate::commands::Command::BackgroundTabTogglePin { tab_id: TabId(41) }
        );
        assert_eq!(parsed.name(), "background_tabs.toggle_pin");
    }

    #[test]
    fn display_host_strips_www_and_preserves_port() {
        assert_eq!(display_host("https://www.github.com/org/repo"), "github.com");
        assert_eq!(display_host("http://localhost:3000/app"), "localhost:3000");
        assert_eq!(display_host("about:blank"), "New background tab");
    }
}
