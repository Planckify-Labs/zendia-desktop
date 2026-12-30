/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Full AI agent side panel (`AgentPanel`): header with agent chip, same-tab other-chats stack, ordered action buttons,
//! service-down callout, empty & no-agent install states, conversation log with animated collapsible step groups,
//! Markdown answers, interactive tables & declared UI cards, confirmation cards, follow-scroll jump pill, auto-growing
//! composer with `72×72` media tiles & media compatibility warning/nudge, 4-state dictation UI (`<A-Space>` hold),
//! floating model card, and animated slide-in instructions overlay.

use crate::dictation::{DictationPhase, hold_key_label};
use crate::ui::agent::attachments::{
    AttachmentImagePreview, MAX_ATTACH_FILES, is_previewable_local_image, parse_clipboard_file_paths, pick_files_async,
    read_clipboard_image_to_temp_file, stage_attachment_paths,
};
use crate::ui::agent::confirm_card::AgentConfirmCard;
use crate::ui::agent::dictation_ui::try_use_dictation_ui;
use crate::ui::agent::follow::{ConversationFollow, JumpToLatest, use_conversation_follow};
use crate::ui::agent::home::{AgentHero, Face, HomeStage, PagePrompts, StartAgentTiles, Startable};
use crate::ui::agent::instructions::{AgentInstructionsPage, estimate_autogrow_height};
use crate::ui::agent::markdown::{MarkdownView, SelectableMarkdownParagraph, copy_to_clipboard};
use crate::ui::agent::mentions::{MentionChip, MentionPicker, MentionRow, TabFace, chip_rows};
use crate::ui::agent::model_card::{AgentModelCard, short_model_name};
use crate::ui::agent::motion::{
    AgentAvatarOrbit, OrbPhase, RollingText, StepCardLiveOverlay, StreamingCursorOrb, WorkingComposerAura,
    WorkingHeaderBeam, WorkingOrb, WorkingRow, user_bubble_fill,
};
use crate::ui::agent::ui_view::{AgentDeclaredPageCard, AgentHtmlPageCard, AgentTableCard};
use crate::ui::agent::{
    agent_badge_emblem, agent_input_colors, agent_logo_element, chevron_right_icon, colored_icon,
    dashed_rounded_box_fill, paperclip_icon, try_use_agent_ui_views,
};
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::surface_glass;
use crate::ui::kit::tile::{Plate, plate_color, plate_edge, well_color};
use crate::ui::kit::{
    AnimatedIcon, CapsuleButton, Icon, IconButton, IconSize, KitTooltip, ListNavAction, ListNavConfig, PopupPresence,
    TILE_GAP, TextField, classify_list_key, focus_ring_border, mix_color, use_interactive_feedback, use_surface_theme,
    use_vivid,
};
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, SoftScroll};
use crate::ui::panels::{
    DictationState, DockLayoutControls, PanelHeaderButton, ResolvedDockPanel, active_agent_accent, panel_header_group,
    try_use_dock_state,
};
use crate::ui::theme::{ResolvedScheme, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Paint, PaintStyle, SkColor};
use freya::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use zendia_browser_core::agent::{
    AGENT_PANEL_ID, AttachmentKind, InstructionAttachment, MediaCompatibilityIssue, SteerStatus,
    check_media_compatibility, format_duration_secs, format_file_size, same_agent_id, seed_of, working_word,
};
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::{SidePanelId, SidePanelLayout};
use zendia_browser_core::mention::{
    MentionBook, Segment, display_text, insert_mentions, mention_candidates, query_at, remove_mention, segments,
    token_ending_at,
};
use zendia_browser_core::model::{
    Agent, AgentId, Conversation, ConversationId, ConversationStatus, ConversationStep, ModelEffort, ModelId,
    ModelInfo, ServiceId, ServiceStatus, StepId, StepKind, StepStatus, TabId,
};

const WEBCHAT_PANEL_ID: &str = "zendia.webchat";

/// The agent's capsule at the top of the panel, and the discs beside it.
const HEAD_CAPSULE: f32 = 42.0;
/// Room around and between the head's parts.
const HEAD_PAD: f32 = 10.0;
const HEAD_GAP: f32 = 8.0;
/// Where a popover under the capsule opens.
const HEAD_POPOVER_TOP: f32 = HEAD_PAD + HEAD_CAPSULE + 4.0;

/// Visual 4-state dictation phase matching `ZendiaAgentDock.sys.mjs` (`idle`, `connecting`, `listening`, `finishing`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AgentDictationPhase {
    Idle,
    Connecting,
    Listening,
    Finishing,
}

pub(crate) fn agent_install_command(agent_id: &str) -> &'static str {
    if cfg!(windows) {
        return match agent_id {
            "claude-code" | "claude" => "irm https://claude.ai/install.ps1 | iex",
            "codex" => "npm install -g @openai/codex",
            "cursor" => "irm 'https://cursor.com/install?win32=true' | iex",
            "antigravity" => "irm https://antigravity.google/cli/install.ps1 | iex",
            "opencode" => "npm install -g opencode-ai",
            "kiro" => "irm https://cli.kiro.dev/install.ps1 | iex",
            _ => "irm https://claude.ai/install.ps1 | iex",
        };
    }
    match agent_id {
        "claude-code" | "claude" => "npm i -g @anthropic-ai/claude-code",
        "codex" => "npm i -g @openai/codex",
        "cursor" => "curl https://cursor.com/install -fsS | bash",
        "antigravity" => "npm i -g @google/antigravity",
        "opencode" => "npm i -g opencode-ai",
        "kiro" => "curl -fsSL https://cli.kiro.dev/install | bash",
        _ => "npm i -g @anthropic-ai/claude-code",
    }
}

/// Main AI agent side panel hosted inside [`crate::ui::panels::DockFrame`].
#[derive(Clone, PartialEq)]
pub struct AgentPanel {
    pub resolved: ResolvedDockPanel,
    key: DiffKey,
}

impl KeyExt for AgentPanel {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AgentPanel {
    pub fn new(resolved: ResolvedDockPanel) -> Self {
        Self {
            resolved,
            key: DiffKey::None,
        }
    }
}

impl Component for AgentPanel {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let dock_state = try_use_dock_state();
        let dictation_ui = try_use_dictation_ui();
        let has_live_dictation = dictation_ui.is_some_and(|d| d.has_live_controller());
        let page_ctx = try_consume_context::<crate::ui::page::PageSurfaceContext>();
        let scroll_controller = use_scroll_controller(ScrollConfig::default);
        let composer_a11y_id = use_a11y();
        let composer_focus = use_focus(composer_a11y_id);
        let fallback_composer = use_state(String::new);
        let fallback_selection = use_state(|| (0usize, 0usize));
        let composer_text = dock_state.map(|ds| ds.composer_text).unwrap_or(fallback_composer);
        let composer_selection = dictation_ui.map(|d| d.composer_selection).unwrap_or(fallback_selection);

        // Preload Gemini dictation page when the agent panel first opens so the mic is ready immediately.
        use_hook(move || {
            if let Some(mut d) = dictation_ui
                && d.has_live_controller()
            {
                d.warm_up();
            }
        });
        let live_hub = try_use_agent_ui_views().is_some_and(|r| r.has_live_hub());
        let fallback_agent_picker = use_state(|| false);
        let fallback_others_picker = use_state(|| false);
        let mut agent_picker_open = dock_state
            .map(|ds| ds.agent_picker_open)
            .unwrap_or(fallback_agent_picker);
        let mut others_picker_open = dock_state
            .map(|ds| ds.others_picker_open)
            .unwrap_or(fallback_others_picker);
        let mut composer_width = use_state(|| (self.resolved.width - 44.0).max(200.0));
        let mut drafts = use_state(HashMap::<(Option<TabId>, Option<ConversationId>), String>::new);
        let mut staged_drafts =
            use_state(HashMap::<(Option<TabId>, Option<ConversationId>), Vec<InstructionAttachment>>::new);
        let mut last_draft_conv = use_state(|| None::<(Option<TabId>, Option<ConversationId>)>);
        let mut media_ack = use_state(|| None::<String>);
        let mut media_nudge_seq = use_state(|| 0u64);
        let mut notice_text = use_state(|| None::<String>);
        let mut dictation_connecting = use_state(|| false);
        let mut dictation_seq = use_state(|| 0u64);
        let mut send_after_dictation = use_state(|| false);
        let mut hold_active = use_state(|| false);
        let mut panel_area = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));
        let mut drag_over = use_state(|| false);
        let drop_ctx = crate::ui::dnd::try_use_drag_context();
        // A drag Zendia follows (from a page, a sidebar tab, Zendia's own lists, another application) draws the drop
        // actions card; the plain outline below is for file drags only Freya reports.
        let drag_hovers_panel = drop_ctx
            .as_ref()
            .is_some_and(|ctx| ctx.panel_hover(crate::ui::dnd::ActionPanel::Agent).is_some());
        // Tab mentions (`Documentation/TabMentions.md`).
        let fallback_book = use_state(MentionBook::default);
        let mention_book = dock_state.map(|ds| ds.mention_book).unwrap_or(fallback_book);
        let fallback_caret = use_state(|| None::<usize>);
        let mut mention_caret = dock_state.map(|ds| ds.composer_caret).unwrap_or(fallback_caret);
        let mut mention_cursor = use_state(|| 0usize);
        let mut mention_dismissed = use_state(|| None::<usize>);
        let mut mention_query_seen = use_state(String::new);
        let mut shown_tabs = use_state(|| (None::<TabId>, None::<TabId>));
        let mut composer_card_h = use_state(|| 0.0f32);
        // Tabs dropped on the panel, or mentioned from a menu, go in at the caret.
        use_side_effect({
            let core = core.clone();
            move || {
                let Some(mut ds) = dock_state else { return };
                if ds.pending_mentions.read().is_empty() {
                    return;
                }
                let tabs = std::mem::take(&mut *ds.pending_mentions.write());
                let mut text = composer_text;
                let current = text.peek().clone();
                let mut book = mention_book;
                let labels: Vec<String> = {
                    let model = core.model().peek();
                    let mut book = book.write();
                    let written: Vec<TabId> = book.spans(&current).iter().map(|span| span.tab_id).collect();
                    tabs.iter()
                        .filter(|id| !written.contains(id))
                        .filter_map(|id| model.tab(*id).map(|tab| book.bind(*id, &tab.display_title(), &tab.url)))
                        .collect()
                };
                composer_a11y_id.request_focus();
                if labels.is_empty() {
                    return;
                }
                // A draft swapped in since the last keystroke has no caret yet: the end of it.
                let at = composer_selection.peek().1;
                let at = if at == 0 || !current.is_char_boundary(at) {
                    current.len()
                } else {
                    at
                };
                let (next, caret) = insert_mentions(&current, at..at, &labels);
                text.set(next);
                mention_caret.set(Some(caret));
            }
        });
        let mut follow = use_conversation_follow(scroll_controller);
        let mut last_shown = use_state(|| (None::<ConversationId>, None::<StepId>, None::<StepId>));

        let (
            active_tab_id,
            active_tab_title,
            active_agent_id,
            active_agent_name,
            all_agents,
            available_agents,
            agent_install_cmds,
            active_conv,
            active_unsent,
            same_tab_convs,
            other_convs,
            models,
            selected_model,
            explicit_model_id,
            explicit_effort,
            effective_effort,
            active_context_id,
            instructions,
            enabled_instruction_count,
            captcha_finding,
            agent_server_status,
            agent_accent,
        ) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::TABS | SliceMask::PANELS | SliceMask::PAGE | SliceMask::SETTINGS);
            let active_tab = model.active_tab();
            let active_tab_id = active_tab.map(|t| t.id);
            let active_tab_title = active_tab
                .map(|t| t.display_title().to_string())
                .unwrap_or_else(|| "Current tab".to_string());
            let conv = active_tab_id
                .and_then(|tid| model.active_conversation_for_tab(tid))
                .cloned();
            let active_unsent = conv
                .as_ref()
                .and_then(|c| model.conversation_unsent.get(&c.id).cloned());
            let agent_id = conv
                .as_ref()
                .map(|c| c.agent_id.clone())
                .or_else(|| model.default_agent().map(|a| a.id.clone()))
                .unwrap_or_else(|| AgentId::new("claude-code"));
            let agent_name = model
                .agent(&agent_id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| "Claude Code".to_string());
            let all_agents = model.agents.clone();
            let available_agents: Vec<_> = model.agents.iter().filter(|a| a.available).cloned().collect();
            let agent_install_cmds = model.agent_install_cmds.clone();
            // AP-03: Scope history strictly to the active tab, shown chat first, newest history next, dropping stale
            // non-active empty conversations so "New conversation" ghosts never clutter the list.
            let show_subagent_ui = zendia_browser_core::captcha::captcha_subagent_ui_visible();
            let is_empty_idle = |c: &Conversation| -> bool {
                c.status != ConversationStatus::Working
                    && c.steps
                        .iter()
                        .filter(|s| show_subagent_ui || !s.subagent)
                        .all(|s| s.kind == StepKind::Note)
            };
            let active_cid = conv.as_ref().map(|c| c.id);
            let mut same_tab_convs: Vec<_> = active_tab_id
                .map(|tid| {
                    model
                        .conversations_for_tab(tid)
                        .into_iter()
                        .filter(|c| Some(c.id) == active_cid || !is_empty_idle(c))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            // Shown chat first (matching ZendiaAgents.chatsOn), then most recent conversations first.
            same_tab_convs.sort_by(|a, b| {
                let a_cur = Some(a.id) == active_cid;
                let b_cur = Some(b.id) == active_cid;
                b_cur.cmp(&a_cur).then_with(|| b.id.0.cmp(&a.id.0))
            });
            let other_convs: Vec<_> = same_tab_convs
                .iter()
                .filter(|c| active_cid.is_none_or(|cur| cur != c.id))
                .cloned()
                .collect();
            let models = model.models_for_agent(&agent_id).to_vec();
            let sel = model.selection_for_agent(&agent_id);
            let explicit_model_id = sel.and_then(|s| s.model_id.clone());
            let selected_model_known = explicit_model_id
                .as_ref()
                .is_some_and(|mid| models.iter().any(|m| &m.id == mid))
                || (explicit_model_id.is_none() && !models.is_empty());
            let selected_model = if let Some(ref mid) = explicit_model_id {
                models.iter().find(|m| &m.id == mid).cloned().unwrap_or_else(|| {
                    let (inputs_known, supports_images, supports_video, supports_audio, supports_pdf) =
                        zendia_browser_core::agent::infer_model_capabilities(&mid.0);
                    ModelInfo {
                        inputs_known,
                        supports_images,
                        supports_video,
                        supports_audio,
                        supports_pdf,
                        ..ModelInfo::simple(
                            mid.clone(),
                            mid.0.clone(),
                            agent_name.clone(),
                            200_000,
                            ModelEffort::Medium,
                        )
                    }
                })
            } else {
                model.effective_model_for_agent(&agent_id).cloned().unwrap_or_else(|| {
                    ModelInfo::simple(
                        ModelId::new("default"),
                        "Default",
                        agent_name.clone(),
                        0,
                        ModelEffort::Medium,
                    )
                })
            };
            let explicit_effort = sel.and_then(|s| s.effort).filter(|eff| {
                if selected_model.efforts.len() > 1 {
                    selected_model.efforts.contains(eff)
                } else {
                    !selected_model_known && explicit_model_id.is_some()
                }
            });
            let effective_effort = explicit_effort.unwrap_or_else(|| {
                if selected_model.efforts.is_empty() || selected_model.efforts.contains(&selected_model.effort) {
                    selected_model.effort
                } else {
                    selected_model.efforts.first().copied().unwrap_or(selected_model.effort)
                }
            });
            let active_context_id = sel
                .and_then(|s| s.context_id.clone())
                .filter(|cid| selected_model.context_choices.iter().any(|c| c.id == *cid));
            let instructions = model.agent_instructions.clone();
            let enabled_instruction_count = model.active_instruction_count();
            let captcha_finding = if show_subagent_ui && zendia_browser_core::captcha::captcha_subagent_allowed() {
                active_tab_id.and_then(|tid| model.tab_captcha_findings.get(&tid).cloned())
            } else {
                None
            };
            let agent_server_status = model
                .services
                .iter()
                .find(|s| s.service == ServiceId::AgentServer)
                .map(|s| s.status.clone())
                .unwrap_or(ServiceStatus::Running);
            let agent_accent = active_agent_accent(&model, &theme);

            (
                active_tab_id,
                active_tab_title,
                agent_id,
                agent_name,
                all_agents,
                available_agents,
                agent_install_cmds,
                conv,
                active_unsent,
                same_tab_convs,
                other_convs,
                models,
                selected_model,
                explicit_model_id,
                explicit_effort,
                effective_effort,
                active_context_id,
                instructions,
                enabled_instruction_count,
                captcha_finding,
                agent_server_status,
                agent_accent,
            )
        };

        // AP-14: Save and restore per-conversation composer drafts & staged attachments when switching tabs or chats.
        // Run this BEFORE restoring `active_unsent` so switching chats never overwrites restored unsent text or leaks
        // it into the previous conversation's draft.
        let current_conv_id = active_conv.as_ref().map(|c| c.id);
        let current_draft_key = (active_tab_id, current_conv_id);
        let mut last_menu_context = use_state(|| {
            (
                active_tab_id,
                current_conv_id,
                self.resolved.prefs.side,
                self.resolved.effective_layout,
            )
        });
        let cur_menu_context = (
            active_tab_id,
            current_conv_id,
            self.resolved.prefs.side,
            self.resolved.effective_layout,
        );
        if *last_menu_context.peek() != cur_menu_context {
            last_menu_context.set(cur_menu_context);
            agent_picker_open.set_if_modified(false);
            others_picker_open.set_if_modified(false);
            if let Some(mut ds) = dock_state {
                ds.model_card_open.set_if_modified(false);
                ds.model_card_list_view.set_if_modified(false);
                ds.model_card_submenu_open.set_if_modified(false);
            }
        }
        if *last_draft_conv.peek() != Some(current_draft_key) {
            if let Some(prev_key) = *last_draft_conv.peek() {
                let same_tab_new_conv = prev_key.0.is_some()
                    && prev_key.0 == current_draft_key.0
                    && prev_key.1.is_none()
                    && current_draft_key.1.is_some();
                let mut map = drafts.peek().clone();
                let current_text = composer_text.peek().clone();
                if same_tab_new_conv && !map.contains_key(&current_draft_key) {
                    map.remove(&prev_key);
                } else {
                    if current_text.is_empty() {
                        map.remove(&prev_key);
                    } else {
                        map.insert(prev_key, current_text);
                    }
                    let restored = map.get(&current_draft_key).cloned().unwrap_or_default();
                    let mut ct = composer_text;
                    if *ct.peek() != restored {
                        ct.set(restored);
                    }
                }
                drafts.set(map);

                if let Some(mut ds) = dock_state {
                    let mut att_map = staged_drafts.peek().clone();
                    let cur_atts = ds.staged_attachments.peek().clone();
                    if same_tab_new_conv && !att_map.contains_key(&current_draft_key) {
                        att_map.remove(&prev_key);
                    } else {
                        if cur_atts.is_empty() {
                            att_map.remove(&prev_key);
                        } else {
                            att_map.insert(prev_key, cur_atts);
                        }
                        let restored_atts = att_map.get(&current_draft_key).cloned().unwrap_or_default();
                        if *ds.staged_attachments.peek() != restored_atts {
                            ds.staged_attachments.set(restored_atts);
                        }
                    }
                    staged_drafts.set(att_map);
                }
            }
            last_draft_conv.set(Some(current_draft_key));
        }

        // Restore undelivered steer text into the composer when a run stops with queued messages.
        let mut last_restored_unsent = use_state(|| None::<(ConversationId, String)>);
        let unsent_pair = active_conv
            .as_ref()
            .and_then(|c| active_unsent.as_ref().map(|t| (c.id, t.clone())));
        if let Some((cid, text)) = unsent_pair.clone() {
            if *last_restored_unsent.peek() != Some((cid, text.clone())) {
                last_restored_unsent.set(Some((cid, text.clone())));
                let mut ct = composer_text;
                if ct.peek().trim().is_empty() {
                    let mut book = mention_book;
                    let text = book.write().adopt(&text);
                    ct.set(text);
                }
            }
        } else if last_restored_unsent.peek().is_some() {
            last_restored_unsent.set(None);
        }

        // A reply finished while the panel was closed is seen once the panel shows it.
        let unseen_conversation = active_conv.as_ref().filter(|conv| conv.unseen).map(|conv| conv.id);
        use_side_effect_with_deps(&unseen_conversation, {
            let core = core.clone();
            move |conversation: &Option<ConversationId>| {
                if let Some(conversation_id) = *conversation {
                    core.invoke_or_log(Command::AgentMarkSeen { conversation_id });
                }
            }
        });

        // Another conversation (or replaced fixture) snaps immediately to its end (`AP-15`); a newly sent request in
        // the same conversation smoothly scrolls to reveal the latest message when content overflows the viewport.
        let shown = (
            active_conv.as_ref().map(|conv| conv.id),
            active_conv.as_ref().and_then(|conv| conv.steps.first().map(|s| s.id)),
            active_conv.as_ref().and_then(|conv| {
                conv.steps
                    .iter()
                    .rev()
                    .find(|step| step.kind == StepKind::UserPrompt)
                    .map(|step| step.id)
            }),
        );
        use_side_effect_with_deps(
            &shown,
            move |shown: &(Option<ConversationId>, Option<StepId>, Option<StepId>)| {
                let previous = *last_shown.peek();
                if previous.0 != shown.0 || previous.1 != shown.1 {
                    follow.reset();
                } else if previous.2 != shown.2 && previous.2.is_some() && shown.2.is_some() {
                    follow.request_glide();
                }
                last_shown.set(*shown);
            },
        );

        let model_card_open = dock_state.is_some_and(|ds| *ds.model_card_open.read());
        let instructions_open = dock_state.is_some_and(|ds| *ds.instructions_open.read());
        let static_snapshot = dock_state.is_some_and(|ds| *ds.freeze_motion.read());

        // AP-10: Auto-focus composer when panel gains focus and no sub-overlay owns focus.
        let focus_composer_dep = (
            self.resolved.focused,
            current_conv_id,
            model_card_open,
            instructions_open,
        );
        use_side_effect_with_deps(&focus_composer_dep, move |(focused, _, mc, instr)| {
            if *focused
                && !*mc
                && !*instr
                && !static_snapshot
                && !dock_state.is_some_and(|ds| ds.recently_selected_panel_text())
            {
                composer_a11y_id.request_focus();
            }
        });

        let theme_accent = theme.color(ThemeRole::Accent);

        let is_service_down = !matches!(agent_server_status, ServiceStatus::Running);
        let is_service_stopped = matches!(agent_server_status, ServiceStatus::Stopped { .. });
        let service_reason = match &agent_server_status {
            ServiceStatus::Stopped { reason } => reason
                .clone()
                .unwrap_or_else(|| "AgentServer is not running.".to_string()),
            ServiceStatus::Starting => "Starting AgentServer…".to_string(),
            ServiceStatus::Restarting => "Restarting AgentServer…".to_string(),
            ServiceStatus::Running => String::new(),
        };

        let pending_confirm = active_conv.as_ref().and_then(|c| {
            c.steps.iter().rev().find_map(|s| match &s.kind {
                StepKind::Confirmation { resolved: None, .. } => Some((c.id, s.id)),
                _ => None,
            })
        });
        let is_working = active_conv
            .as_ref()
            .is_some_and(|c| c.status == ConversationStatus::Working);
        let is_stoppable = is_working || pending_confirm.is_some();

        if shown_tabs.peek().0 != active_tab_id {
            let last = shown_tabs.peek().0;
            shown_tabs.set((active_tab_id, last));
        }
        let typed_text = composer_text.read().clone();
        let typed_caret = Some(composer_selection.read().1)
            .filter(|at| typed_text.is_char_boundary(*at))
            .unwrap_or(typed_text.len());
        let typed_query = (!instructions_open)
            .then(|| query_at(&typed_text, typed_caret, &mention_book.read()))
            .flatten();
        if typed_query.is_none() {
            mention_dismissed.set_if_modified(None);
        }
        let typed_query = typed_query.filter(|q| *mention_dismissed.read() != Some(q.start));
        if let Some(q) = &typed_query
            && *mention_query_seen.peek() != q.query
        {
            mention_query_seen.set(q.query.clone());
            mention_cursor.set(0);
        }
        // The chat being written to holding a tab is no conflict with itself.
        let writing_agent = is_working.then(|| active_agent_id.0.clone());
        let mention_rows: Vec<MentionRow> = typed_query
            .as_ref()
            .map(|q| {
                use crate::ui::core_view::SliceMask;
                let model = core.read_slices(SliceMask::TABS | SliceMask::SPACES | SliceMask::PANELS);
                mention_candidates(&model, &q.query, active_tab_id, shown_tabs.peek().1)
                    .into_iter()
                    .take(50)
                    .map(|candidate| {
                        let mut face = TabFace::of(&model, candidate.tab_ids[0], writing_agent.as_deref());
                        if candidate.group {
                            face.holder = None;
                        }
                        MentionRow { candidate, face }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let picker_start = typed_query
            .as_ref()
            .map(|q| q.start)
            .filter(|_| !mention_rows.is_empty());
        let picker_len = mention_rows.len();
        let pick_mention = EventHandler::new({
            let core = core.clone();
            let rows = mention_rows.clone();
            move |index: usize| {
                let (Some(start), Some(row)) = (picker_start, rows.get(index)) else {
                    return;
                };
                let mut book = mention_book;
                let labels: Vec<String> = {
                    let model = core.model().peek();
                    let mut book = book.write();
                    row.candidate
                        .tab_ids
                        .iter()
                        .filter_map(|id| model.tab(*id).map(|tab| book.bind(*id, &tab.display_title(), &tab.url)))
                        .collect()
                };
                let mut text = composer_text;
                let current = text.peek().clone();
                let end = Some(composer_selection.peek().1)
                    .filter(|at| *at >= start && current.is_char_boundary(*at))
                    .unwrap_or(current.len());
                let (next, caret) = insert_mentions(&current, start..end, &labels);
                text.set(next);
                mention_caret.set(Some(caret));
                mention_cursor.set(0);
                composer_a11y_id.request_focus();
            }
        });
        let mention_spans = mention_book.read().spans(&typed_text);
        let marked_ranges: Vec<std::ops::Range<usize>> = mention_spans.iter().map(|span| span.range.clone()).collect();
        let mut mentioned: Vec<(TabId, String)> = Vec::new();
        for span in &mention_spans {
            if !mentioned.iter().any(|(id, _)| *id == span.tab_id) {
                mentioned.push((span.tab_id, span.label.clone()));
            }
        }
        let mention_faces: Vec<(TabId, String, TabFace)> = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::TABS | SliceMask::PANELS);
            mentioned
                .into_iter()
                .map(|(id, label)| {
                    let face = TabFace::of(&model, id, writing_agent.as_deref());
                    (id, label, face)
                })
                .collect()
        };
        // Said before sending: a tab another agent is working in can only be read until that agent is done.
        let held_hint = mention_faces.iter().find_map(|(_, label, face)| {
            face.holder.as_ref().map(|holder| {
                format!(
                    "{} is working in @{label} \u{00b7} read only until it is done",
                    holder.name
                )
            })
        });

        // Compute 4-state dictation phase (`DC-01`).
        let hold_key_spec = core
            .read_slices(crate::ui::core_view::SliceMask::SETTINGS)
            .settings
            .dictation_hold_key
            .clone();
        let hold_key_display = hold_key_label(&hold_key_spec);
        let dock_dictation = dock_state.map(|ds| *ds.dictation.read()).unwrap_or_default();
        let dictation_phase = if let Some(d) = dictation_ui
            && has_live_dictation
        {
            match d.phase() {
                DictationPhase::Idle => AgentDictationPhase::Idle,
                DictationPhase::Connecting => AgentDictationPhase::Connecting,
                DictationPhase::Listening => AgentDictationPhase::Listening,
                DictationPhase::Finishing => AgentDictationPhase::Finishing,
            }
        } else if *dictation_connecting.read() {
            AgentDictationPhase::Connecting
        } else {
            match dock_dictation {
                DictationState::Idle => AgentDictationPhase::Idle,
                DictationState::Listening => AgentDictationPhase::Listening,
                DictationState::Processing => AgentDictationPhase::Finishing,
            }
        };
        let dictation_active = dictation_phase != AgentDictationPhase::Idle;
        let effective_send_after_dictation = if let Some(d) = dictation_ui
            && has_live_dictation
        {
            *d.send_after_dictation.read()
        } else {
            *send_after_dictation.read()
        };

        let all_models_text_only = !models.is_empty()
            && models.iter().all(|m| {
                m.inputs_known && !m.supports_images && !m.supports_video && !m.supports_audio && !m.supports_pdf
            });
        let effective_check_model = if explicit_model_id.is_some() || !live_hub || all_models_text_only {
            selected_model.clone()
        } else {
            ModelInfo {
                inputs_known: false,
                ..selected_model.clone()
            }
        };

        let staged_files = dock_state
            .map(|ds| ds.staged_attachments.read().clone())
            .unwrap_or_default();
        let staged_kinds: Vec<AttachmentKind> = staged_files.iter().map(|f| f.kind).collect();
        let instruction_media_kinds: Vec<AttachmentKind> = instructions
            .iter()
            .filter(|i| i.enabled)
            .filter_map(|i| i.file.as_ref().map(|f| f.kind))
            .filter(|&k| k != AttachmentKind::Document)
            .collect();
        let mut combined_media_kinds = staged_kinds.clone();
        for k in &instruction_media_kinds {
            if !combined_media_kinds.contains(k) {
                combined_media_kinds.push(*k);
            }
        }
        let (media_issue, media_issue_from_instructions) = if let Some(issue) =
            check_media_compatibility(&effective_check_model, &models, &staged_kinds)
        {
            (Some(issue), false)
        } else if let Some(issue) = check_media_compatibility(&effective_check_model, &models, &instruction_media_kinds)
        {
            (Some(issue), true)
        } else {
            (None, false)
        };
        let media_issue_key = media_issue.as_ref().map(|issue| {
            let kinds_str: Vec<&str> = issue
                .unsupported_kinds
                .iter()
                .map(|k| match k {
                    AttachmentKind::Image => "image",
                    AttachmentKind::Video => "video",
                    AttachmentKind::Audio => "audio",
                    AttachmentKind::Pdf => "pdf",
                    AttachmentKind::Document => "doc",
                })
                .collect();
            let scope = if media_issue_from_instructions {
                "instr"
            } else {
                "staged"
            };
            format!("{}|{scope}|{}", effective_check_model.id.0, kinds_str.join(","))
        });

        // Clear stale media ack whenever issue disappears or changes.
        if *media_ack.peek() != media_issue_key && media_issue_key.is_none() {
            media_ack.set(None);
        }

        // --- Header (`AP-01`, `AP-02`, `AP-03`) ---
        let core_all_agents = core.clone();
        let core_new = core.clone();
        let core_captcha = core.clone();
        let core_webchat = core.clone();
        let core_close = core.clone();

        let others_trigger = (!other_convs.is_empty()).then(|| {
            let others_clone = other_convs.clone();
            let agent_names_map: HashMap<String, String> =
                all_agents.iter().map(|a| (a.id.0.clone(), a.name.clone())).collect();
            OtherChatsButton {
                others: others_clone,
                agent_names: agent_names_map,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    let next = !*others_picker_open.peek();
                    others_picker_open.set(next);
                    agent_picker_open.set_if_modified(false);
                    if let Some(mut ds) = dock_state {
                        ds.model_card_open.set_if_modified(false);
                    }
                }),
                key: DiffKey::None,
            }
        });

        let head_state = if available_agents.is_empty() {
            "Not installed".to_string()
        } else if is_service_down {
            match &agent_server_status {
                ServiceStatus::Starting | ServiceStatus::Restarting => "Starting\u{2026}".to_string(),
                _ => "Not running".to_string(),
            }
        } else if pending_confirm.is_some() {
            "Needs your answer".to_string()
        } else if let Some(conv) = active_conv.as_ref().filter(|_| is_working) {
            format!("Working \u{00b7} {}", format_duration_secs(conv.elapsed_secs))
        } else {
            "Ready".to_string()
        };
        let chip_width = self.resolved.width
            - 2.0 * (HEAD_PAD + HEAD_CAPSULE + HEAD_GAP)
            - if other_convs.is_empty() { 0.0 } else { 52.0 };

        // Who is asked, a new chat and the way out; under them, where else to go and how the panel sits.
        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(HEAD_PAD, HEAD_PAD, 8.0, HEAD_PAD))
            .spacing(HEAD_GAP)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(AgentChipButton {
                                agent_id: active_agent_id.0.clone(),
                                agent_name: active_agent_name.clone(),
                                state: head_state,
                                agent_accent,
                                is_working,
                                static_snapshot,
                                width: chip_width.max(140.0),
                                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    let next = !*agent_picker_open.peek();
                                    agent_picker_open.set(next);
                                    others_picker_open.set_if_modified(false);
                                    if let Some(mut ds) = dock_state
                                        && *ds.model_card_open.peek()
                                    {
                                        ds.model_card_open.set(false);
                                    }
                                }),
                                key: DiffKey::None,
                            })
                            .maybe_child(others_trigger),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(HEAD_GAP)
                            .child(
                                PanelHeaderButton::new("add", "New chat", move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    core_new.invoke_or_log(Command::AgentNew {
                                        tab_id: active_tab_id,
                                        agent_id: None,
                                    });
                                })
                                .alone(HEAD_CAPSULE),
                            )
                            .child(
                                PanelHeaderButton::new("close", "Close", move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    core_close.invoke_or_log(Command::PanelClose {
                                        panel_id: SidePanelId::new(AGENT_PANEL_ID),
                                    });
                                })
                                .shortcut("Esc")
                                .alone(HEAD_CAPSULE),
                            ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .child(
                        panel_header_group()
                            .child(PanelHeaderButton::new(
                                "agents",
                                "All agents and chats",
                                move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    core_all_agents.invoke_or_log(Command::AgentList);
                                },
                            ))
                            .child(PanelHeaderButton::new(
                                "webchat",
                                "Web chat",
                                move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    core_webchat.invoke_or_log(Command::PanelToggle {
                                        panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
                                    });
                                },
                            ))
                            .maybe_child(captcha_finding.as_ref().map(|_| {
                                let tab_for_cap = active_tab_id;
                                PanelHeaderButton::new(
                                    "subagent",
                                    "Summarize the challenge found on this tab",
                                    move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        core_captcha
                                            .invoke_or_log(Command::AgentSummarizeCaptcha { tab_id: tab_for_cap });
                                    },
                                )
                                .role(ThemeRole::Warning)
                            })),
                    )
                    .child(DockLayoutControls {
                        panel_id: self.resolved.panel_id.clone(),
                        prefs: self.resolved.prefs,
                        split_fell_back: self.resolved.split_fell_back,
                        accent: theme_accent,
                    }),
            );

        // --- Service-down banner (only when stopped/crashed, never flashing red during normal startup) ---
        let service_banner = is_service_stopped.then(|| {
            let core_restart = core.clone();
            rect()
                .width(Size::fill())
                .margin(Gaps::new(8.0, 12.0, 0.0, 12.0))
                .padding(Gaps::new(9.0, 10.0, 9.0, 10.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .background(theme.rgba(ThemeRole::Danger).with_alpha(0.14).to_color())
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.rgba(ThemeRole::Danger).with_alpha(0.45).to_color()),
                )
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .main_align(Alignment::SpaceBetween)
                .spacing(8.0)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(Icon::new("error").size(IconSize::Regular).role(ThemeRole::Danger))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .overflow(Overflow::Clip)
                                .spacing(2.0)
                                .child(
                                    label()
                                        .width(Size::fill())
                                        .text("AgentServer is not running")
                                        .font_size(12.0)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .child(
                                    label()
                                        .width(Size::fill())
                                        .text(service_reason.clone())
                                        .font_size(11.0)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(2)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                        ),
                )
                .child(SmallActionButton {
                    label: "Restart".to_string(),
                    tooltip: Some("Restart AgentServer".to_string()),
                    primary: false,
                    max_label_width: 120.0,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        core_restart.invoke_or_log(Command::ServiceRestart {
                            service: ServiceId::AgentServer,
                        });
                    }),
                    key: DiffKey::None,
                })
        });

        // --- Active challenge banner (only shown while a challenge is actively asking on this tab) ---
        let captcha_banner = (!is_service_down && !available_agents.is_empty())
            .then(|| {
                captcha_finding.as_ref().map(|finding| {
                    let core_sum = core.clone();
                    let core_resume = core.clone();
                    let tab_for_banner = active_tab_id;
                    let can_resume = active_conv.is_some() && !is_working;
                    let subtitle = if can_resume {
                        "Solve it on the page, or resume manually once done"
                    } else {
                        "Active challenge on this tab"
                    };
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(8.0, 12.0, 0.0, 12.0))
                        .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(theme.rgba(ThemeRole::Warning).with_alpha(0.12).to_color())
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(theme.rgba(ThemeRole::Warning).with_alpha(0.38).to_color()),
                        )
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .main_align(Alignment::SpaceBetween)
                        .spacing(8.0)
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .child(Icon::new("subagent").size(IconSize::Regular).role(ThemeRole::Warning))
                                .child(
                                    rect()
                                        .width(Size::flex(1.0))
                                        .overflow(Overflow::Clip)
                                        .spacing(2.0)
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(finding.clone())
                                                .font_size(12.0)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(theme.color(ThemeRole::Text))
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis),
                                        )
                                        .child(
                                            label()
                                                .width(Size::fill())
                                                .text(subtitle)
                                                .font_size(11.0)
                                                .color(theme.color(ThemeRole::TextMuted))
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis),
                                        ),
                                ),
                        )
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(6.0)
                                .child(SmallActionButton {
                                    label: "Guide".to_string(),
                                    tooltip: Some("Summarize the challenge found on this tab".to_string()),
                                    primary: !can_resume,
                                    max_label_width: 90.0,
                                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        core_sum
                                            .invoke_or_log(Command::AgentSummarizeCaptcha { tab_id: tab_for_banner });
                                    }),
                                    key: DiffKey::None,
                                })
                                .maybe_child(can_resume.then(|| SmallActionButton {
                                    label: "Solved".to_string(),
                                    tooltip: Some(
                                        "I solved the challenge — dismiss labels and resume the agent".to_string(),
                                    ),
                                    primary: true,
                                    max_label_width: 90.0,
                                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        core_resume
                                            .invoke_or_log(Command::AgentResumeCaptcha { tab_id: tab_for_banner });
                                    }),
                                    key: DiffKey::None,
                                })),
                        )
                })
            })
            .flatten();

        let show_subagent_ui = zendia_browser_core::captcha::captcha_subagent_ui_visible();
        let has_visible_steps = active_conv.as_ref().is_some_and(|c| {
            c.status == ConversationStatus::Working || c.steps.iter().any(|s| show_subagent_ui || !s.subagent)
        });
        // --- Main Body (No agents `AP-04` / Empty `AP-05` / Conversation log `AP-06..08`, `AP-15`) ---
        let body: Element = if available_agents.is_empty() {
            let core_rescan = core.clone();
            let install_agents: Vec<(String, String, String)> = if all_agents.is_empty() {
                vec![
                    (
                        "claude-code".into(),
                        "Claude Code".into(),
                        agent_install_command("claude-code").to_string(),
                    ),
                    (
                        "codex".into(),
                        "Codex".into(),
                        agent_install_command("codex").to_string(),
                    ),
                    (
                        "cursor".into(),
                        "Cursor".into(),
                        agent_install_command("cursor").to_string(),
                    ),
                    (
                        "opencode".into(),
                        "OpenCode".into(),
                        agent_install_command("opencode").to_string(),
                    ),
                    ("kiro".into(), "Kiro".into(), agent_install_command("kiro").to_string()),
                ]
            } else {
                all_agents
                    .iter()
                    .map(|a| {
                        let cmd = agent_install_cmds
                            .get(&a.id)
                            .cloned()
                            .unwrap_or_else(|| agent_install_command(&a.id.0).to_string());
                        (a.id.0.clone(), a.name.clone(), cmd)
                    })
                    .collect()
            };

            let agents: Vec<Startable> = install_agents
                .into_iter()
                .map(|(id, name, command)| Startable {
                    face: Face {
                        id: AgentId::new(id),
                        name,
                    },
                    installed: false,
                    state: command,
                })
                .collect();
            HomeStage {
                inside: rect()
                    .width(Size::fill())
                    .spacing(TILE_GAP)
                    .child(AgentHero {
                        title: "No coding agent found".to_string(),
                        text: "Zendia works with the one you already use. Install one of these, then look again."
                            .to_string(),
                        front: None,
                        others: agents.iter().map(|agent| agent.face.clone()).collect(),
                        on_pick: EventHandler::new(|_: AgentId| {}),
                        static_snapshot,
                    })
                    .child(StartAgentTiles {
                        agents,
                        on_start: EventHandler::new(|_: AgentId| {}),
                    })
                    .child(
                        rect().width(Size::fill()).cross_align(Alignment::center()).child(
                            CapsuleButton::new("Look again", move |()| {
                                core_rescan.invoke_or_log(Command::AgentRefresh);
                            })
                            .icon("reload")
                            .primary(true),
                        ),
                    )
                    .into_element(),
            }
            .into_element()
        } else if !has_visible_steps {
            let core_pick = core.clone();
            let core_ask = core.clone();
            let conversation_id = active_conv.as_ref().map(|c| c.id);
            let agent_id = active_agent_id.clone();
            let page_open = {
                let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
                model.active_tab().is_some_and(|tab| {
                    ["http://", "https://", "file://"]
                        .iter()
                        .any(|s| tab.url.starts_with(s))
                })
            };
            let language = {
                let model = core.read_slices(crate::ui::core_view::SliceMask::PANELS);
                zendia_browser_core::webchat::language_name(
                    model.webchat_recent_languages.first().map_or("en", String::as_str),
                )
            };
            HomeStage {
                inside: rect()
                    .width(Size::fill())
                    .spacing(TILE_GAP)
                    .child(AgentHero {
                        title: format!("Ask {active_agent_name} about this tab"),
                        text: "It reads the page, clicks, types and moves between pages for you, and asks before \
                               anything you have to allow. Type @ or drag tabs here to point it at others."
                            .to_string(),
                        front: Some((
                            Face {
                                id: active_agent_id.clone(),
                                name: active_agent_name.clone(),
                            },
                            agent_accent,
                        )),
                        others: available_agents
                            .iter()
                            .filter(|agent| !same_agent_id(&agent.id.0, &active_agent_id.0))
                            .map(|agent| Face {
                                id: agent.id.clone(),
                                name: agent.name.clone(),
                            })
                            .collect(),
                        on_pick: EventHandler::new(move |id: AgentId| {
                            core_pick.invoke_or_log(Command::AgentSelect { agent_id: Some(id) });
                            composer_a11y_id.request_focus();
                        }),
                        static_snapshot,
                    })
                    .maybe_child(page_open.then(|| PagePrompts {
                        language,
                        enabled: !is_service_down,
                        on_ask: EventHandler::new(move |prompt: String| {
                            if let Err(err) = core_ask.invoke(Command::AgentSend {
                                conversation_id,
                                agent_id: Some(agent_id.clone()),
                                prompt,
                            }) {
                                notice_text.set(Some(err.to_string()));
                            }
                            composer_a11y_id.request_focus();
                        }),
                    }))
                    .into_element(),
            }
            .into_element()
        } else {
            let conv = active_conv.as_ref().unwrap();
            let max_bubble_files_w = ((*composer_width.read()) * 0.82 - 24.0).max(140.0);
            let trace_items = render_conversation_steps(
                conv,
                &active_agent_name,
                agent_accent,
                &theme,
                follow,
                static_snapshot,
                max_bubble_files_w,
                show_subagent_ui,
            );
            let room = *follow.room.read();

            let scroll_view = ScrollView::new_controlled(scroll_controller)
                .width(Size::fill())
                .height(Size::fill())
                .show_scrollbar(false)
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(14.0, 16.0, 12.0, 16.0))
                        .spacing(10.0)
                        .on_wheel(move |e: Event<WheelEventData>| {
                            if e.delta_y > 0.0 {
                                follow.release();
                            } else if e.delta_y < 0.0 {
                                follow.restick_if_near_end();
                            }
                        })
                        .on_sized(move |e: Event<SizedEventData>| {
                            follow.content_sized(e.area.min_y(), e.area.height());
                        })
                        .children(trace_items)
                        .maybe_child((conv.status == ConversationStatus::Working).then(|| {
                            let seed = seed_of(&conv.id.0.to_string());
                            let word = if conv.elapsed_secs == 0 {
                                "Starting…".to_string()
                            } else {
                                working_word(seed, conv.elapsed_secs)
                            };
                            WorkingRow::new(word, conv.elapsed_secs, agent_accent)
                        }))
                        .child(rect().width(Size::fill()).height(Size::px(room.max(32.0)))),
                );

            rect()
                .width(Size::fill())
                .height(Size::flex(1.0))
                .child(SoftScroll {
                    controller: scroll_controller,
                    inside: scroll_view.into_element(),
                })
                .child(JumpToLatest::new(follow, conv.status == ConversationStatus::Working))
                .into_element()
        };

        // --- Staged attachments (`AP-11`: 72x72 rounded media tiles + pill chips for docs) ---
        // Explicit deterministic row packing avoids Torin's `Content::Wrap` mixed-height bug where wrapped
        // tall tiles spill vertically onto `composer_input`.
        let composer_avail_w = (*composer_width.read()).max(180.0);
        let attachments_row = (!staged_files.is_empty()).then(|| {
            const TILE_SIZE: f32 = 72.0;
            const CHIP_HEIGHT: f32 = 24.0;
            const ROW_GAP: f32 = 6.0;
            const MAX_ATTACH_AREA_H: f32 = 168.0;

            let mut media_items: Vec<(usize, &InstructionAttachment)> = Vec::new();
            let mut doc_items: Vec<(usize, &InstructionAttachment)> = Vec::new();
            for (idx, file) in staged_files.iter().enumerate() {
                if matches!(file.kind, AttachmentKind::Image | AttachmentKind::Video) {
                    media_items.push((idx, file));
                } else {
                    doc_items.push((idx, file));
                }
            }

            let mut row_elements: Vec<Element> = Vec::new();
            let mut content_h = 0.0f32;

            if !media_items.is_empty() {
                let per_row = (((composer_avail_w + ROW_GAP) / (TILE_SIZE + ROW_GAP)).floor() as usize).max(1);
                for chunk in media_items.chunks(per_row) {
                    if !row_elements.is_empty() {
                        content_h += ROW_GAP;
                    }
                    content_h += TILE_SIZE;
                    let mut tile_row = rect()
                        .width(Size::fill())
                        .height(Size::px(TILE_SIZE))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(ROW_GAP);
                    for &(idx, file) in chunk {
                        tile_row = tile_row.child(StagedMediaTile {
                            file: file.clone(),
                            static_snapshot,
                            on_remove: EventHandler::new(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                if let Some(mut ds) = dock_state {
                                    let mut files = ds.staged_attachments.peek().clone();
                                    if idx < files.len() {
                                        files.remove(idx);
                                        ds.staged_attachments.set(files);
                                    }
                                }
                            }),
                            key: DiffKey::from(&format!("tile-{idx}-{}", file.name)),
                        });
                    }
                    row_elements.push(tile_row.into_element());
                }
            }

            if !doc_items.is_empty() {
                let mut packed_rows: Vec<Vec<(usize, &InstructionAttachment, f32)>> = Vec::new();
                let mut cur_row: Vec<(usize, &InstructionAttachment, f32)> = Vec::new();
                let mut cur_w = 0.0f32;

                for (idx, file) in doc_items {
                    let size_str = format_file_size(file.size_bytes);
                    let fixed_overhead = 14.0 + 12.0 + 18.0 + (size_str.chars().count() as f32 * 6.8 + 4.0);
                    let max_single_name_w = (composer_avail_w - fixed_overhead - 6.0).max(64.0);
                    let est_name_w = (file.name.chars().count() as f32 * 7.6 + 4.0).min(max_single_name_w);
                    let est_chip_w = (fixed_overhead + est_name_w).min(composer_avail_w);
                    if !cur_row.is_empty() && cur_w + ROW_GAP + est_chip_w > composer_avail_w {
                        packed_rows.push(cur_row);
                        cur_row = Vec::new();
                        cur_w = 0.0;
                    }
                    if !cur_row.is_empty() {
                        cur_w += ROW_GAP;
                    }
                    cur_w += est_chip_w;
                    cur_row.push((idx, file, fixed_overhead));
                }
                if !cur_row.is_empty() {
                    packed_rows.push(cur_row);
                }

                for chip_group in packed_rows {
                    if !row_elements.is_empty() {
                        content_h += ROW_GAP;
                    }
                    content_h += CHIP_HEIGHT;
                    let group_len = chip_group.len();
                    let total_overhead: f32 = chip_group.iter().map(|(_, _, ov)| *ov).sum::<f32>()
                        + ROW_GAP * group_len.saturating_sub(1) as f32;
                    let shared_budget = if group_len <= 1 {
                        (composer_avail_w - total_overhead - 6.0).max(64.0)
                    } else {
                        ((composer_avail_w - total_overhead - 4.0) / group_len as f32).max(56.0)
                    };
                    let mut chip_row = rect()
                        .width(Size::fill())
                        .height(Size::px(CHIP_HEIGHT))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(ROW_GAP);
                    for (idx, file, overhead) in chip_group {
                        let chip_max_w = (shared_budget + overhead).min(composer_avail_w);
                        chip_row = chip_row.child(StagedFileChip {
                            file: file.clone(),
                            max_name_width: shared_budget,
                            max_chip_width: chip_max_w,
                            on_remove: EventHandler::new(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                if let Some(mut ds) = dock_state {
                                    let mut files = ds.staged_attachments.peek().clone();
                                    if idx < files.len() {
                                        files.remove(idx);
                                        ds.staged_attachments.set(files);
                                    }
                                }
                            }),
                            key: DiffKey::from(&format!("chip-{idx}-{}", file.name)),
                        });
                    }
                    row_elements.push(chip_row.into_element());
                }
            }

            let stack = rect().width(Size::fill()).spacing(ROW_GAP).children(row_elements);

            if content_h > MAX_ATTACH_AREA_H {
                rect()
                    .width(Size::fill())
                    .height(Size::px(MAX_ATTACH_AREA_H + 2.0))
                    .padding(Gaps::new(0.0, 0.0, 2.0, 0.0))
                    .child(
                        ScrollView::new()
                            .width(Size::fill())
                            .height(Size::px(MAX_ATTACH_AREA_H))
                            .child(stack),
                    )
            } else {
                rect()
                    .width(Size::fill())
                    .height(Size::px(content_h + 2.0))
                    .padding(Gaps::new(0.0, 0.0, 2.0, 0.0))
                    .child(stack)
            }
        });

        // Helper closure to execute a send (with 2-step media warning ack & nudge).
        let dispatch_send = {
            let core_send = core.clone();
            let conv_id_opt = active_conv.as_ref().map(|c| c.id);
            let draft_key_send = (active_tab_id, conv_id_opt);
            let aid_send = active_agent_id.clone();
            let service_down_send = is_service_down;
            let service_reason_send = service_reason.clone();
            let has_available_agents_send = !available_agents.is_empty();
            move || {
                let text = mention_book.peek().encode(composer_text.peek().trim());
                let files = dock_state
                    .map(|ds| ds.staged_attachments.peek().clone())
                    .unwrap_or_default();
                if text.is_empty() && files.is_empty() {
                    return;
                }
                if service_down_send {
                    notice_text.set(Some(service_reason_send.clone()));
                    return;
                }
                if !has_available_agents_send {
                    notice_text.set(Some("No agent available to handle this request.".to_string()));
                    return;
                }
                let result = if files.is_empty() {
                    core_send.invoke(Command::AgentSend {
                        conversation_id: conv_id_opt,
                        agent_id: Some(aid_send.clone()),
                        prompt: text,
                    })
                } else {
                    let file_paths = files
                        .into_iter()
                        .map(|f| if f.path.is_empty() { f.name } else { f.path })
                        .collect();
                    core_send.invoke(Command::AgentSendWithFiles {
                        conversation_id: conv_id_opt,
                        agent_id: Some(aid_send.clone()),
                        prompt: text,
                        files: file_paths,
                    })
                };
                match result {
                    Ok(()) => {
                        let mut ct = composer_text;
                        ct.set(String::new());
                        let mut map = drafts.peek().clone();
                        map.remove(&draft_key_send);
                        drafts.set(map);
                        let mut att_map = staged_drafts.peek().clone();
                        att_map.remove(&draft_key_send);
                        staged_drafts.set(att_map);
                        media_ack.set_if_modified(None);
                        notice_text.set_if_modified(None);
                        if let Some(mut ds) = dock_state {
                            ds.staged_attachments.set(Vec::new());
                        }
                    }
                    Err(err) => {
                        eprintln!("zendia: agent send failed: {err}");
                        notice_text.set(Some(err.to_string()));
                    }
                }
            }
        };

        // Helper closure to finish dictation and insert transcript (auto-sending if requested).
        let finish_dictation = {
            let send_after = dispatch_send.clone();
            move || {
                let Some(mut ds) = dock_state else { return };
                dictation_connecting.set_if_modified(false);
                ds.dictation.set(DictationState::Processing);
                let seq = dictation_seq.peek().wrapping_add(1);
                dictation_seq.set(seq);
                let mut send_now = send_after.clone();
                spawn(async move {
                    timer(Duration::from_millis(450)).await;
                    if *dictation_seq.peek() != seq {
                        return;
                    }
                    let mut ct = ds.composer_text;
                    let prev = ct.peek().clone();
                    let next = if prev.trim().is_empty() {
                        "Summarize the key takeaways on this page".to_string()
                    } else {
                        format!("{prev} and highlight action items")
                    };
                    ct.set(next);
                    ds.dictation.set(DictationState::Idle);
                    if *send_after_dictation.peek() {
                        send_after_dictation.set(false);
                        send_now();
                    }
                });
            }
        };

        let mut start_dictation = move || {
            let Some(mut ds) = dock_state else { return };
            notice_text.set_if_modified(None);
            send_after_dictation.set_if_modified(false);
            dictation_connecting.set(true);
            let seq = dictation_seq.peek().wrapping_add(1);
            dictation_seq.set(seq);
            spawn(async move {
                timer(Duration::from_millis(220)).await;
                if *dictation_seq.peek() == seq && *dictation_connecting.peek() {
                    dictation_connecting.set(false);
                    ds.dictation.set(DictationState::Listening);
                }
            });
        };

        let mut cancel_dictation = move || {
            let next_seq = dictation_seq.peek().wrapping_add(1);
            dictation_seq.set(next_seq);
            dictation_connecting.set_if_modified(false);
            send_after_dictation.set_if_modified(false);
            if let Some(mut ds) = dock_state {
                ds.dictation.set_if_modified(DictationState::Idle);
            }
        };

        // Auto-send once real dictation finishes writing down what was heard after Enter was pressed mid-dictation.
        let auto_send_seq = dictation_ui
            .filter(|_| has_live_dictation)
            .map(|d| *d.auto_send_seq.read())
            .unwrap_or(0);
        let mut last_auto_send_seq = use_state(|| 0u64);
        use_side_effect_with_deps(&auto_send_seq, {
            let mut do_send = dispatch_send.clone();
            move |&seq| {
                if seq > 0 && *last_auto_send_seq.peek() != seq {
                    last_auto_send_seq.set(seq);
                    do_send();
                }
            }
        });

        let send_action = {
            let mut do_send = dispatch_send.clone();
            let mut finish_dict = finish_dictation.clone();
            let issue_key = media_issue_key.clone();
            let issue_model = media_issue.as_ref().map(|i| i.model_name.clone());
            move || {
                // DC-01: Enter while dictating finishes dictation and auto-sends.
                if let Some(mut d) = dictation_ui
                    && has_live_dictation
                {
                    if d.intercept_send() {
                        return;
                    }
                } else if *dictation_connecting.peek() {
                    cancel_dictation();
                } else if dock_state.is_some_and(|ds| *ds.dictation.peek() != DictationState::Idle) {
                    send_after_dictation.set(true);
                    if dock_state.is_some_and(|ds| *ds.dictation.peek() == DictationState::Listening) {
                        finish_dict();
                    }
                    return;
                }
                let text = composer_text.peek().trim().to_string();
                let files = dock_state
                    .map(|ds| ds.staged_attachments.peek().clone())
                    .unwrap_or_default();
                if text.is_empty() && files.is_empty() {
                    return;
                }
                // AP-11: First Enter with incompatible media shows warning & nudges; second sends.
                if let Some(ref key) = issue_key
                    && media_ack.peek().as_deref() != Some(key.as_str())
                {
                    media_ack.set(Some(key.clone()));
                    let next_nudge = media_nudge_seq.peek().wrapping_add(1);
                    media_nudge_seq.set(next_nudge);
                    let m = issue_model.as_deref().unwrap_or("This model");
                    notice_text.set(Some(format!(
                        "{m} can't read these \u{00b7} Enter again to send anyway"
                    )));
                    return;
                }
                do_send();
            }
        };

        // --- Media compatibility warning banner (`AP-11`) ---
        let is_instr_issue_ack =
            media_issue_from_instructions && media_ack.read().as_deref() == media_issue_key.as_deref();
        let media_warning_banner = media_issue.as_ref().filter(|_| !is_instr_issue_ack).map(|issue| {
            let core_switch = core.clone();
            let aid_sw = active_agent_id.clone();
            let mut do_send_anyway = dispatch_send.clone();
            let issue_key_for_anyway = media_issue_key.clone();
            let from_instr = media_issue_from_instructions;
            let nudged = media_ack.read().as_deref() == media_issue_key.as_deref() && media_issue_key.is_some();
            MediaWarningBanner {
                issue: issue.clone(),
                from_instructions: from_instr,
                avail_width: (composer_avail_w - 20.0).max(150.0),
                nudged,
                nudge_seq: *media_nudge_seq.read(),
                on_use_best: EventHandler::new(move |target_id: ModelId| {
                    media_ack.set_if_modified(None);
                    notice_text.set_if_modified(None);
                    core_switch.invoke_or_log(Command::AgentModel {
                        agent_id: Some(aid_sw.clone()),
                        model_id: Some(target_id),
                    });
                    composer_a11y_id.request_focus();
                }),
                on_pick: EventHandler::new(move |_| {
                    if let Some(mut ds) = dock_state {
                        ds.model_card_open.set(true);
                        ds.model_card_list_view.set(true);
                    }
                }),
                on_send_anyway: EventHandler::new(move |_| {
                    media_ack.set(issue_key_for_anyway.clone());
                    let has_text = !composer_text.peek().trim().is_empty();
                    let has_files = dock_state.is_some_and(|ds| !ds.staged_attachments.peek().is_empty());
                    if has_text || has_files || !from_instr {
                        do_send_anyway();
                    }
                }),
                key: DiffKey::None,
            }
        });

        // Stop action that also restores any undelivered steer text into an empty composer (`AP-14`).
        let stop_action = {
            let core_stop = core.clone();
            let conv_id = active_conv.as_ref().map(|c| c.id);
            let unsent_steer = active_conv.as_ref().and_then(|c| {
                let queued: Vec<String> = c
                    .steps
                    .iter()
                    .filter(|s| {
                        s.kind == StepKind::UserPrompt
                            && matches!(s.steer, Some(SteerStatus::Queued | SteerStatus::Steering))
                            && !s.summary.trim().is_empty()
                    })
                    .map(|s| s.summary.clone())
                    .collect();
                (!queued.is_empty()).then(|| queued.join("\n"))
            });
            move || {
                if let Some(ref text) = unsent_steer
                    && composer_text.peek().trim().is_empty()
                {
                    let mut ct = composer_text;
                    ct.set(text.clone());
                }
                core_stop.invoke_or_log(Command::AgentStop {
                    conversation_id: conv_id,
                });
            }
        };

        let mut send_for_key = send_action.clone();
        let mut send_for_btn = send_action;
        let stop_for_global_key = stop_action.clone();
        let stop_for_btn = stop_action;
        let panel_focused = self.resolved.focused;
        let core_key = core.clone();
        let eff_layout = self.resolved.effective_layout;

        let current_composer_val = composer_text.read().clone();
        let placeholder_str = if dictation_phase == AgentDictationPhase::Listening && current_composer_val.is_empty() {
            "Listening… start speaking".to_string()
        } else if is_working {
            format!("{active_agent_name} is working… type to steer it")
        } else {
            format!("Ask {active_agent_name} about this tab, or @ another")
        };

        // AP-09: Dynamic auto-grow height from 24px up to 160px (`14px` font, `20px` line-height).
        let input_height = estimate_autogrow_height(
            &current_composer_val,
            *composer_width.read(),
            7.8,
            20.0,
            4.0,
            24.0,
            160.0,
        );

        let composer_colors = agent_input_colors(&theme, true);
        let pref_color = |pref: Option<Preference<Color>>, fallback: Color| match pref {
            Some(Preference::Specific(c)) => c,
            _ => fallback,
        };
        let pick_key = pick_mention.clone();
        let composer_input = rect()
            .width(Size::fill())
            .height(Size::px(input_height))
            .font_size(14.0)
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.width();
                if w > 40.0 && (*composer_width.peek() - w).abs() > 1.0 {
                    composer_width.set(w);
                }
            })
            .child(
                TextField::new(composer_text)
                    .a11y_id(composer_a11y_id)
                    // A panel opened next to the work leaves the keyboard where it is, for the labels on a challenge.
                    .auto_focus(self.resolved.focused)
                    .read_only(dictation_active)
                    .selection_state(composer_selection)
                    .caret_request(mention_caret)
                    .marked(marked_ranges, theme.color(ThemeRole::Accent))
                    .multiline(true)
                    .placeholder(placeholder_str)
                    .width(Size::fill())
                    .height(Size::px(input_height))
                    .color(pref_color(composer_colors.color, theme.color(ThemeRole::Text)))
                    .placeholder_color(pref_color(
                        composer_colors.placeholder_color,
                        theme.color(ThemeRole::TextMuted),
                    ))
                    .padding(Gaps::new(2.0, 0.0, 2.0, 0.0))
                    .corner_radius(CornerRadius::new_all(4.0))
                    .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                        if let Some(mut d) = dictation_ui
                            && has_live_dictation
                        {
                            d.clear_idle_status();
                        }
                        if notice_text.peek().is_some() {
                            notice_text.set(None);
                        }
                        let shift = e.modifiers.contains(Modifiers::SHIFT);
                        let ctrl = e.modifiers.contains(Modifiers::CONTROL);
                        let alt = e.modifiers.contains(Modifiers::ALT);
                        let meta = e.modifiers.contains(Modifiers::META);
                        let plain = !ctrl && !alt && !meta;
                        let empty = composer_text.peek().trim().is_empty();

                        if let Some(start) = picker_start {
                            let step = match &e.key {
                                Key::Named(NamedKey::ArrowDown) if plain && !shift => Some(1),
                                Key::Named(NamedKey::ArrowUp) if plain && !shift => Some(picker_len - 1),
                                Key::Character(c) if ctrl && !alt && !meta && c == "n" => Some(1),
                                Key::Character(c) if ctrl && !alt && !meta && c == "p" => Some(picker_len - 1),
                                _ => None,
                            };
                            let accepts =
                                matches!(&e.key, Key::Named(NamedKey::Enter | NamedKey::Tab)) && plain && !shift;
                            let closes = matches!(&e.key, Key::Named(NamedKey::Escape));
                            if step.is_some() || accepts || closes {
                                e.stop_propagation();
                                e.prevent_default();
                                let cursor = (*mention_cursor.peek()).min(picker_len - 1);
                                if let Some(step) = step {
                                    mention_cursor.set((cursor + step) % picker_len);
                                } else if accepts {
                                    pick_key.call(cursor);
                                } else {
                                    mention_dismissed.set(Some(start));
                                    if let Some(mut ds) = dock_state {
                                        ds.mark_escape_handled();
                                    }
                                }
                                return false;
                            }
                        } else if matches!(&e.key, Key::Named(NamedKey::Backspace)) && plain && !shift {
                            // A mention goes as a whole, not letter by letter.
                            let (from, to) = *composer_selection.peek();
                            let text = composer_text.peek().clone();
                            let token = (from == to)
                                .then(|| token_ending_at(&text, to, &mention_book.peek()))
                                .flatten();
                            if let Some(token) = token {
                                e.stop_propagation();
                                e.prevent_default();
                                let caret = token.start;
                                let mut next = text;
                                next.replace_range(token, "");
                                let mut ct = composer_text;
                                ct.set(next);
                                mention_caret.set(Some(caret));
                                return false;
                            }
                        }

                        match &e.key {
                            Key::Named(NamedKey::Enter) if !shift => {
                                e.stop_propagation();
                                e.prevent_default();
                                send_for_key();
                                false
                            }
                            Key::Named(NamedKey::Tab) if plain && !is_stoppable => {
                                e.stop_propagation();
                                e.prevent_default();
                                let direction = if shift { -1 } else { 1 };
                                core_key.invoke_or_log(Command::AgentCycle { direction });
                                false
                            }
                            Key::Character(ch) if empty && plain && pending_confirm.is_some() => {
                                let lower = ch.to_ascii_lowercase();
                                if lower == "y" || lower == "n" {
                                    e.stop_propagation();
                                    e.prevent_default();
                                    if let Some((cid, sid)) = pending_confirm {
                                        core_key.invoke_or_log(Command::AgentConfirm {
                                            conversation_id: cid,
                                            step_id: sid,
                                            allow: lower == "y",
                                        });
                                    }
                                    false
                                } else {
                                    true
                                }
                            }
                            _ if ctrl
                                && !alt
                                && !meta
                                && !shift
                                && (e.code == Code::Period || matches!(&e.key, Key::Character(c) if c == "."))
                                && is_stoppable =>
                            {
                                // Handled once by the panel-wide `Ctrl+.` Stop handler below; suppress `.` insertion
                                // in the composer while keeping `Ctrl+C` free for copying selected text.
                                e.stop_propagation();
                                e.prevent_default();
                                false
                            }
                            _ if (ctrl
                                && !alt
                                && !meta
                                && (e.code == Code::KeyV
                                    || matches!(&e.key, Key::Character(c) if c.eq_ignore_ascii_case("v"))))
                                || (shift && !ctrl && !alt && !meta && e.code == Code::Insert) =>
                            {
                                if let Some(mut ds) = dock_state {
                                    let raw_clip = freya::clipboard::Clipboard::get().ok().unwrap_or_default();
                                    let clip_paths = parse_clipboard_file_paths(&raw_clip);
                                    if !clip_paths.is_empty() {
                                        e.stop_propagation();
                                        e.prevent_default();
                                        let existing = ds.staged_attachments.peek().clone();
                                        let (next_files, warn) = stage_attachment_paths(&existing, &clip_paths);
                                        ds.staged_attachments.set(next_files);
                                        if let Some(msg) = warn {
                                            notice_text.set(Some(msg));
                                        }
                                        return false;
                                    }
                                    if raw_clip.is_empty()
                                        && live_hub
                                        && !static_snapshot
                                        && let Some(img_path) = read_clipboard_image_to_temp_file()
                                    {
                                        e.stop_propagation();
                                        e.prevent_default();
                                        let existing = ds.staged_attachments.peek().clone();
                                        let (next_files, warn) = stage_attachment_paths(&existing, &[img_path]);
                                        ds.staged_attachments.set(next_files);
                                        if let Some(msg) = warn {
                                            notice_text.set(Some(msg));
                                        }
                                        return false;
                                    }
                                }
                                e.stop_propagation();
                                true
                            }
                            Key::Named(NamedKey::Escape) => {
                                if dock_state.is_some_and(|ds| ds.escape_recently_handled()) {
                                    return false;
                                }
                                e.stop_propagation();
                                e.prevent_default();
                                if let Some(d) = dictation_ui
                                    && has_live_dictation
                                {
                                    let prompts = d.pending_prompts.peek();
                                    if !prompts.is_empty() {
                                        let dict_vid = d.status.peek().active_view_id;
                                        let active_vid = core_key.model().peek().active_tab().and_then(|t| t.view_id);
                                        if let Some(prompt) = prompts
                                            .iter()
                                            .find(|p| dict_vid == Some(p.view_id))
                                            .or_else(|| prompts.iter().find(|p| active_vid == Some(p.view_id)))
                                            .cloned()
                                        {
                                            drop(prompts);
                                            d.answer_permission_prompt(
                                                prompt.view_id,
                                                prompt.answer_id,
                                                hub_protocol::Web_Permissions_PromptOutcome::Dismissed,
                                            );
                                            if let Some(mut ds) = dock_state {
                                                ds.mark_escape_handled();
                                            }
                                            return false;
                                        }
                                    }
                                }
                                if *agent_picker_open.peek() {
                                    agent_picker_open.set(false);
                                    if let Some(mut ds) = dock_state {
                                        ds.mark_escape_handled();
                                    }
                                    return false;
                                }
                                if *others_picker_open.peek() {
                                    others_picker_open.set(false);
                                    if let Some(mut ds) = dock_state {
                                        ds.mark_escape_handled();
                                    }
                                    return false;
                                }
                                if let Some(mut ds) = dock_state {
                                    if *ds.model_card_open.peek() {
                                        // Handled by AgentModelCard (submenu -> list view -> close card).
                                        return false;
                                    }
                                    if *ds.instructions_open.peek() {
                                        ds.instructions_open.set(false);
                                        ds.mark_escape_handled();
                                        return false;
                                    }
                                    if eff_layout == SidePanelLayout::Split {
                                        ds.set_focus(None);
                                        ds.mark_escape_handled();
                                        if let Some(ctx) = &page_ctx {
                                            ctx.request_focus_active_surface();
                                        }
                                        return false;
                                    }
                                    ds.mark_escape_handled();
                                }
                                core_key.invoke_or_log(Command::PanelClose {
                                    panel_id: SidePanelId::new(AGENT_PANEL_ID),
                                });
                                if let Some(ctx) = &page_ctx {
                                    ctx.request_focus_active_surface();
                                }
                                false
                            }
                            _ => {
                                e.stop_propagation();
                                true
                            }
                        }
                    }),
            );

        let has_sendable = !current_composer_val.trim().is_empty() || !staged_files.is_empty();
        let dictating_sendable = matches!(
            dictation_phase,
            AgentDictationPhase::Listening | AgentDictationPhase::Finishing
        );
        let can_send = !is_service_down && !available_agents.is_empty();
        let is_stop_mode = is_stoppable && !has_sendable;
        let send_enabled = is_stop_mode || (can_send && (has_sendable || dictating_sendable));

        // AP-13 & DC-01: Layout-aware Esc hint + dictation status + warning notice.
        let esc_label = if eff_layout == SidePanelLayout::Split {
            "back to the page"
        } else {
            "close"
        };
        let default_hint = if pending_confirm.is_some() {
            "y allow \u{00b7} n deny \u{00b7} Ctrl+. stop \u{00b7} Esc hide".to_string()
        } else if is_working {
            "Enter steer \u{00b7} Ctrl+. stop \u{00b7} Esc hide, it keeps working".to_string()
        } else {
            format!("Enter send \u{00b7} Shift+Enter new line \u{00b7} Tab switch agent \u{00b7} Esc {esc_label}")
        };
        let live_dictation_hint = if let Some(d) = dictation_ui
            && has_live_dictation
        {
            d.effective_status_hint(&hold_key_spec)
        } else {
            None
        };
        let fallback_dictation_hint = if has_live_dictation {
            None
        } else {
            match dictation_phase {
                AgentDictationPhase::Idle => None,
                AgentDictationPhase::Connecting => Some("Connecting to Gemini dictation\u{2026}".to_string()),
                AgentDictationPhase::Listening => {
                    let base = if *hold_active.read() {
                        format!("Speak now \u{00b7} let go of {hold_key_display} to finish")
                    } else {
                        "Speak now \u{00b7} mic finishes \u{00b7} Enter sends".to_string()
                    };
                    Some(if effective_send_after_dictation {
                        format!("{base} \u{00b7} sends when done")
                    } else {
                        base
                    })
                }
                AgentDictationPhase::Finishing => Some(if effective_send_after_dictation {
                    "Writing it down\u{2026} \u{00b7} sends when done".to_string()
                } else {
                    "Writing it down\u{2026}".to_string()
                }),
            }
        };
        let active_notice = notice_text.read().clone();
        let (hint_text, hint_role) = if let Some(warn) = active_notice {
            (warn, ThemeRole::Warning)
        } else if let Some((dmsg, is_warn)) = live_dictation_hint {
            (dmsg, if is_warn { ThemeRole::Warning } else { ThemeRole::Accent })
        } else if let Some(dmsg) = fallback_dictation_hint {
            (dmsg, ThemeRole::Accent)
        } else if picker_start.is_some() {
            (
                "\u{2191}\u{2193} choose \u{00b7} Enter or Tab add \u{00b7} Esc close".to_string(),
                ThemeRole::TextMuted,
            )
        } else if let Some(held) = held_hint {
            (held, ThemeRole::Warning)
        } else {
            (default_hint, ThemeRole::TextMuted)
        };

        let core_instr = core.clone();
        let instructions_active = enabled_instruction_count > 0;
        let composer_is_focused = composer_focus().is_focused();
        let composer_bg = plate_color(&theme, Plate::Hover);
        let composer_shadow = Shadow::new().y(4.0).blur(16.0).spread(-4.0).color(if is_working {
            Color::from_argb(
                if theme.scheme.is_dark() { 54 } else { 36 },
                agent_accent.r(),
                agent_accent.g(),
                agent_accent.b(),
            )
        } else {
            Color::from_argb(if theme.scheme.is_dark() { 64 } else { 22 }, 0, 0, 0)
        });
        let (composer_border_w, composer_border_col) = if *drag_over.read() {
            (1.5, theme.color(ThemeRole::Accent))
        } else if is_working {
            (
                0.5,
                Color::from_argb(56, agent_accent.r(), agent_accent.g(), agent_accent.b()),
            )
        } else if composer_is_focused {
            (1.0, theme.rgba(ThemeRole::Accent).with_alpha(0.68).to_color())
        } else {
            (1.0, plate_edge(&theme).fill)
        };

        let model_chip_label = if explicit_model_id.is_some() {
            short_model_name(&selected_model.name).to_string()
        } else {
            "Default".to_string()
        };
        let model_chip_effort = explicit_effort.map(|e| e.label().to_string());
        let model_text_only = effective_check_model.inputs_known && !effective_check_model.supports_images;

        let mut finish_for_mic = finish_dictation.clone();
        let mut finish_for_hold = finish_dictation;

        // AP-09 & AP-12: Composer card (`radius: 22px`, `padding: 12 10 8 14`, `margin: 0 10 10`, `32x32` buttons, `gap: 8`).
        // The animated `WorkingComposerAura` sits inside the zero-padding outer card so its sweeping rim aligns
        // pixel-for-pixel with the 22px rounded card border.
        let mention_chips = (!mention_faces.is_empty()).then(|| {
            let chips: Vec<MentionChip> = mention_faces
                .iter()
                .map(|(tab_id, label, face)| {
                    let tab_id = *tab_id;
                    MentionChip {
                        label: label.clone(),
                        face: face.clone(),
                        on_remove: Some(EventHandler::new(move |_: ()| {
                            let mut text = composer_text;
                            let next = remove_mention(&text.peek(), &mention_book.peek(), tab_id);
                            let end = next.len();
                            text.set(next);
                            mention_caret.set(Some(end));
                            composer_a11y_id.request_focus();
                        })),
                        on_press: None,
                        key: DiffKey::None,
                    }
                    .key(tab_id.0)
                })
                .collect();
            chip_rows(chips, (composer_width() - 8.0).max(180.0), false)
        });
        let composer_card = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 10.0, 10.0, 10.0))
            .on_sized(move |e: Event<SizedEventData>| composer_card_h.set_if_modified(e.area.height()))
            .child(
                rect()
                    .width(Size::fill())
                    .corner_radius(CornerRadius::new_all(22.0))
                    .background(composer_bg)
                    .shadow(composer_shadow)
                    .border(
                        Border::new()
                            .width(composer_border_w)
                            .alignment(BorderAlignment::Inner)
                            .fill(composer_border_col),
                    )
                    .child(WorkingComposerAura::new(is_working, agent_accent, 22.0).static_snapshot(static_snapshot))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(11.0, 10.0, 8.0, 14.0))
                            .spacing(6.0)
                            // Everything above the box sits in one child, so a row appearing there never moves the box
                            // among its siblings: Freya would rebuild it, and its caret would go to the start.
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .spacing(6.0)
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .direction(Direction::Horizontal)
                                            .content(Content::Flex)
                                            .cross_align(Alignment::center())
                                            .spacing(5.0)
                                            .padding(Gaps::new(0.0, 6.0, 0.0, 0.0))
                                            .child(rect().opacity(0.65).child(
                                                Icon::new("globe").size(IconSize::Small).role(ThemeRole::TextMuted),
                                            ))
                                            .child(
                                                rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                                                    label()
                                                        .width(Size::fill())
                                                        .text(active_tab_title)
                                                        .font_size(11.0)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .color(theme.color(ThemeRole::TextMuted))
                                                        .max_lines(1)
                                                        .text_overflow(TextOverflow::Ellipsis),
                                                ),
                                            ),
                                    )
                                    .maybe_child(mention_chips)
                                    .maybe_child(attachments_row)
                                    .maybe_child(media_warning_banner),
                            )
                            .child(composer_input)
                            .child(
                                // Bottom controls row: attach left; model + instructions + mic + send/stop grouped right.
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .main_align(Alignment::SpaceBetween)
                                    .spacing(8.0)
                                    .child(
                                        rect()
                                            .direction(Direction::Horizontal)
                                            .cross_align(Alignment::center())
                                            .spacing(4.0)
                                            .child(ComposerAttachButton {
                                                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                                    e.stop_propagation();
                                                    if live_hub && !static_snapshot {
                                                        pick_files_async(
                                                            "Attach files",
                                                            true,
                                                            dock_state,
                                                            move |picked| {
                                                                if let Some(mut ds) = dock_state {
                                                                    let existing = ds.staged_attachments.peek().clone();
                                                                    let (next_files, warn) =
                                                                        stage_attachment_paths(&existing, &picked);
                                                                    ds.staged_attachments.set(next_files);
                                                                    if let Some(msg) = warn {
                                                                        notice_text.set(Some(msg));
                                                                    } else {
                                                                        notice_text.set_if_modified(None);
                                                                    }
                                                                }
                                                                composer_a11y_id.request_focus();
                                                            },
                                                        );
                                                    } else if let Some(mut ds) = dock_state {
                                                        let mut files = ds.staged_attachments.peek().clone();
                                                        if files.len() >= MAX_ATTACH_FILES {
                                                            notice_text.set(Some(format!(
                                                                "Only {MAX_ATTACH_FILES} files go with a request."
                                                            )));
                                                            return;
                                                        }
                                                        let next_idx = files.len() + 1;
                                                        files.push(InstructionAttachment {
                                                            name: format!("capture-{next_idx}.png"),
                                                            path: format!("/tmp/capture-{next_idx}.png"),
                                                            size_bytes: 184_320,
                                                            kind: AttachmentKind::Image,
                                                        });
                                                        ds.staged_attachments.set(files);
                                                    }
                                                }),
                                                key: DiffKey::None,
                                            })
                                            .child({
                                                let core_region = core.clone();
                                                let tab_for_region = active_tab_id;
                                                ComposerCaptureRegionButton {
                                                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                                        e.stop_propagation();
                                                        core_region.invoke_or_log(Command::AgentCaptureRegion {
                                                            tab_id: tab_for_region,
                                                        });
                                                    }),
                                                    key: DiffKey::None,
                                                }
                                            }),
                                    )
                                    .child(
                                        rect()
                                            .direction(Direction::Horizontal)
                                            .cross_align(Alignment::center())
                                            .spacing(8.0)
                                            .child(ComposerModelChip {
                                                agent_id: active_agent_id.0.clone(),
                                                model_name: model_chip_label,
                                                effort_label: model_chip_effort,
                                                text_only: model_text_only,
                                                expanded: model_card_open,
                                                max_width: (composer_avail_w - 212.0).clamp(88.0, 210.0),
                                                on_sized: EventHandler::new(move |bounds: (f32, f32, f32, f32)| {
                                                    if let Some(mut ds) = dock_state {
                                                        let next = Some(bounds);
                                                        if *ds.model_chip_anchor.peek() != next {
                                                            ds.model_chip_anchor.set(next);
                                                        }
                                                    }
                                                }),
                                                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                                    e.stop_propagation();
                                                    agent_picker_open.set_if_modified(false);
                                                    others_picker_open.set_if_modified(false);
                                                    if let Some(mut ds) = dock_state {
                                                        let next = !*ds.model_card_open.peek();
                                                        ds.model_card_open.set(next);
                                                        if next {
                                                            ds.model_card_list_view.set(false);
                                                        }
                                                    }
                                                }),
                                                key: DiffKey::None,
                                            })
                                            .child(ComposerInstructionsButton {
                                                active: instructions_active,
                                                active_count: enabled_instruction_count,
                                                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                                    e.stop_propagation();
                                                    agent_picker_open.set_if_modified(false);
                                                    others_picker_open.set_if_modified(false);
                                                    if let Some(mut ds) = dock_state {
                                                        ds.model_card_open.set(false);
                                                        ds.instructions_open.set(true);
                                                    }
                                                    core_instr.invoke_or_log(Command::AgentOpenInstructions);
                                                }),
                                                key: DiffKey::None,
                                            })
                                            .child(ComposerMicButton {
                                                phase: dictation_phase,
                                                hold_key_label: hold_key_display.clone(),
                                                static_snapshot,
                                                on_press: EventHandler::new({
                                                    let has_agent_for_mic = !available_agents.is_empty()
                                                        || all_agents.is_empty()
                                                        || active_conv.is_some();
                                                    move |e: Event<PressEventData>| {
                                                        e.stop_propagation();
                                                        if let Some(mut d) = dictation_ui
                                                            && has_live_dictation
                                                        {
                                                            let cur = composer_text.peek().clone();
                                                            d.toggle_from_mic(has_agent_for_mic, &cur);
                                                            composer_a11y_id.request_focus();
                                                        } else {
                                                            match dictation_phase {
                                                                AgentDictationPhase::Idle => start_dictation(),
                                                                AgentDictationPhase::Connecting => cancel_dictation(),
                                                                AgentDictationPhase::Listening => finish_for_mic(),
                                                                AgentDictationPhase::Finishing => {}
                                                            }
                                                        }
                                                    }
                                                }),
                                                key: DiffKey::None,
                                            })
                                            .child(ComposerSendButton {
                                                is_stop: is_stop_mode,
                                                is_steering: is_working && has_sendable,
                                                is_dictating: dictating_sendable,
                                                send_after_dictation: effective_send_after_dictation,
                                                enabled: send_enabled,
                                                agent_accent,
                                                static_snapshot,
                                                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                                                    e.stop_propagation();
                                                    if is_stop_mode {
                                                        stop_for_btn();
                                                    } else {
                                                        send_for_btn();
                                                    }
                                                }),
                                                key: DiffKey::None,
                                            }),
                                    ),
                            )
                            .child(
                                rect().width(Size::fill()).padding(Gaps::new(0.0, 8.0, 0.0, 4.0)).child(
                                    label()
                                        .width(Size::fill())
                                        .text(hint_text)
                                        .font_size(11.0)
                                        .color(theme.color(hint_role))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                ),
                            ),
                    ),
            );

        let on_panel_press = move |_: Event<PointerEventData>| {
            drag_over.set_if_modified(false);
            if *agent_picker_open.peek() {
                agent_picker_open.set(false);
            }
            if *others_picker_open.peek() {
                others_picker_open.set(false);
            }
            if let Some(mut ds) = dock_state
                && *ds.model_card_open.peek()
            {
                ds.model_card_open.set(false);
            }
        };

        // AP-02: Enhanced agent switcher popover with all installed + dimmed uninstalled agents, hover, keyboard nav & Esc.
        let agent_picker_overlay = AgentSwitcherPopover {
            open: *agent_picker_open.read(),
            agents: all_agents.clone(),
            install_cmds: agent_install_cmds.clone(),
            active_agent_id: active_agent_id.clone(),
            composer_a11y_id,
            on_select: EventHandler::new({
                let core_sel = core.clone();
                let cur_agent = active_agent_id.clone();
                move |aid: AgentId| {
                    agent_picker_open.set(false);
                    if is_working && !same_agent_id(&aid.0, &cur_agent.0) {
                        core_sel.invoke_or_log(Command::AgentNew {
                            tab_id: active_tab_id,
                            agent_id: Some(aid),
                        });
                    } else {
                        core_sel.invoke_or_log(Command::AgentSelect { agent_id: Some(aid) });
                    }
                    composer_a11y_id.request_focus();
                }
            }),
            on_close: EventHandler::new({
                let core_keep = core.clone();
                move |_| {
                    agent_picker_open.set(false);
                    if let Some(mut ds) = dock_state {
                        ds.mark_escape_handled();
                    }
                    core_keep.invoke_or_log(Command::PanelOpen {
                        panel_id: SidePanelId::new(AGENT_PANEL_ID),
                        focus: true,
                    });
                    composer_a11y_id.request_focus();
                }
            }),
            key: DiffKey::None,
        };

        // Close the tab chat history popover automatically if dismissing/switching leaves no other chats.
        if other_convs.is_empty() && *others_picker_open.peek() {
            others_picker_open.set(false);
        }

        // AP-03: "Chats on this tab" history popover whenever another chat exists on the active tab.
        let others_picker_overlay = OtherChatsPopover {
            open: *others_picker_open.read() && !other_convs.is_empty(),
            convs: same_tab_convs.clone(),
            active_conv_id: current_conv_id,
            agents: all_agents.clone(),
            on_select: EventHandler::new({
                let core_sw = core.clone();
                move |cid: ConversationId| {
                    others_picker_open.set(false);
                    core_sw.invoke_or_log(Command::AgentSwitchConversation { conversation_id: cid });
                    composer_a11y_id.request_focus();
                }
            }),
            on_dismiss: EventHandler::new({
                let core_dim = core.clone();
                move |cid: ConversationId| {
                    core_dim.invoke_or_log(Command::AgentDismiss { conversation_id: cid });
                }
            }),
            on_close: EventHandler::new({
                let core_keep = core.clone();
                move |_| {
                    others_picker_open.set(false);
                    if let Some(mut ds) = dock_state {
                        ds.mark_escape_handled();
                    }
                    core_keep.invoke_or_log(Command::PanelOpen {
                        panel_id: SidePanelId::new(AGENT_PANEL_ID),
                        focus: true,
                    });
                    composer_a11y_id.request_focus();
                }
            }),
            key: DiffKey::None,
        };

        let model_card_overlay = AgentModelCard::new(
            model_card_open,
            active_agent_id.clone(),
            active_agent_name.clone(),
            selected_model.clone(),
            effective_effort,
            models.to_vec(),
            composer_a11y_id,
        )
        .explicit_model_id(explicit_model_id.clone())
        .explicit_effort(explicit_effort)
        .active_context_id(active_context_id.clone())
        .staged_kinds(combined_media_kinds)
        .accent(theme_accent)
        .static_snapshot(static_snapshot);

        // IP-01: Render AgentInstructionsPage as an animated overlay rather than early-returning.
        let instr_check_model = effective_check_model.inputs_known.then_some(effective_check_model);
        let instructions_overlay = AgentInstructionsPage::new(instructions_open, instructions, theme_accent)
            .active_model(instr_check_model)
            .composer_a11y_id(composer_a11y_id)
            .static_snapshot(static_snapshot);

        // AP-11: Dashed "Drop to attach" overlay when dragging files over the panel.
        let drop_overlay = (*drag_over.read() && !drag_hovers_panel).then(|| {
            let accent = theme.color(ThemeRole::Accent);
            let bg = mix_color(theme.color(ThemeRole::Surface), accent, 0.16);
            rect()
                .interactive(false)
                .layer(Layer::Relative(9))
                .position(Position::new_absolute().top(8.0).left(8.0).right(8.0).bottom(8.0))
                .corner_radius(CornerRadius::new_all(14.0))
                .background(dashed_rounded_box_fill(bg, accent, 2.0, 14.0, 6.0, 4.0))
                .center()
                .child(
                    label()
                        .text("Drop to attach")
                        .font_size(15.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(accent),
                )
        });

        let mention_overlay = picker_start.map(|_| {
            let panel_w = Some(panel_area.read().2)
                .filter(|w| *w > 1.0)
                .unwrap_or(self.resolved.width);
            rect()
                .layer(Layer::OverlayLevel(crate::ui::theme::POPUP_OVERLAY_LEVEL))
                .position(Position::new_absolute().bottom(*composer_card_h.read()).left(10.0))
                .child(MentionPicker {
                    rows: mention_rows,
                    cursor: mention_cursor,
                    sectioned: typed_query.as_ref().is_some_and(|q| q.query.is_empty()),
                    width: (panel_w - 20.0).max(240.0),
                    on_pick: pick_mention,
                })
        });

        // DC-01 & AGK-03: Configurable hold-to-dictate keyboard handler (`model.settings.dictation_hold_key`).
        let core_dict_key = core.clone();
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                if *panel_area.peek() != next {
                    panel_area.set(next);
                }
            })
            .on_global_file_hover(move |e: Event<FileEventData>| {
                if instructions_open {
                    drag_over.set_if_modified(false);
                    return;
                }
                let scale = (*Platform::get().current_window().scale_factor.peek()).max(0.25) as f32;
                let (px, py, pw, ph) = *panel_area.peek();
                let cx = (e.cursor.x as f32) / scale;
                let cy = (e.cursor.y as f32) / scale;
                let inside = pw > 1.0 && ph > 1.0 && cx >= px && cx <= px + pw && cy >= py && cy <= py + ph;
                drag_over.set_if_modified(inside);
            })
            .on_global_file_hover_cancelled(move |_| {
                drag_over.set_if_modified(false);
            })
            .on_file_drop({
                let drop_ctx = drop_ctx.clone();
                move |e: Event<FileEventData>| {
                    e.stop_propagation();
                    drag_over.set_if_modified(false);
                    if instructions_open || e.file_paths.is_empty() {
                        return;
                    }
                    // Dropped on an action row: that row's prompt took the files.
                    if drop_ctx.as_ref().is_some_and(|ctx| ctx.agent_file_drop_taken()) {
                        return;
                    }
                    if let Some(mut ds) = dock_state {
                        let existing = ds.staged_attachments.peek().clone();
                        let (next_files, warn) = stage_attachment_paths(&existing, &e.file_paths);
                        ds.staged_attachments.set(next_files);
                        if let Some(msg) = warn {
                            notice_text.set(Some(msg));
                        } else {
                            notice_text.set_if_modified(None);
                        }
                        composer_a11y_id.request_focus();
                    }
                }
            })
            .on_pointer_down(on_panel_press)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                let is_stop_shortcut = e.modifiers.contains(Modifiers::CONTROL)
                    && !e
                        .modifiers
                        .intersects(Modifiers::ALT | Modifiers::META | Modifiers::SHIFT)
                    && (e.code == Code::Period || matches!(&e.key, Key::Character(c) if c == "."));
                if panel_focused && is_stoppable && is_stop_shortcut {
                    e.stop_propagation();
                    e.prevent_default();
                    stop_for_global_key();
                    return;
                }
                if has_live_dictation {
                    return;
                }
                let hold_spec = core_dict_key.model().peek().settings.dictation_hold_key.clone();
                if matches_dictation_hold_key(&e, &hold_spec) {
                    e.stop_propagation();
                    e.prevent_default();
                    if !*hold_active.peek() && dictation_phase == AgentDictationPhase::Idle {
                        hold_active.set(true);
                        start_dictation();
                    }
                }
            })
            .on_global_key_up(move |e: Event<KeyboardEventData>| {
                if has_live_dictation || !*hold_active.peek() {
                    return;
                }
                let released = matches!(
                    e.key,
                    Key::Named(NamedKey::Alt | NamedKey::Control | NamedKey::Meta | NamedKey::Shift)
                ) || crate::input::key_stroke_from_event(&e.key, e.code, Modifiers::empty()).is_some();
                if released {
                    hold_active.set(false);
                    if *dictation_connecting.peek() {
                        cancel_dictation();
                        notice_text.set(Some(
                            "Hold dictation key until it says \u{201c}Speak now\u{201d}.".to_string(),
                        ));
                    } else if dock_state.is_some_and(|ds| *ds.dictation.peek() == DictationState::Listening) {
                        finish_for_hold();
                    }
                }
            })
            .child(header)
            .child(WorkingHeaderBeam::new(is_working, agent_accent).static_snapshot(static_snapshot))
            .maybe_child(service_banner)
            .maybe_child(captcha_banner)
            .child(body)
            .child(composer_card)
            .child(agent_picker_overlay)
            .maybe_child(mention_overlay)
            .child(others_picker_overlay)
            .child(model_card_overlay)
            .child(instructions_overlay)
            .maybe_child(drop_overlay)
            .maybe_child(
                (!instructions_open)
                    .then(|| crate::ui::drop_actions::DropActionsOverlay::new(crate::ui::dnd::ActionPanel::Agent)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Renders the full ordered trace of a conversation, folding consecutive tool/thinking steps into animated
/// `StepGroupView` cards while rendering `StepKind::Note` centered outside groups, accent-tinted `UserMessageBubble`
/// with hover Copy & bottom sent files, `AnswerMessageView` with streaming-aware Copy, tables, declared UI pages,
/// and confirmation cards.
fn render_conversation_steps(
    conv: &Conversation,
    agent_name: &str,
    agent_accent: Color,
    theme: &crate::ui::theme::ResolvedTheme,
    mut follow: ConversationFollow,
    static_snapshot: bool,
    max_bubble_files_w: f32,
    show_subagent_ui: bool,
) -> Vec<Element> {
    let mut elements = Vec::new();
    let steps: Vec<&ConversationStep> = conv
        .steps
        .iter()
        .filter(|step| show_subagent_ui || !step.subagent)
        .collect();
    let latest_prompt = steps
        .iter()
        .rev()
        .find(|step| step.kind == StepKind::UserPrompt)
        .map(|step| step.id);
    let latest_answer = steps
        .iter()
        .rev()
        .find(|step| step.kind == StepKind::Response && !step.summary.trim().is_empty())
        .map(|step| step.id);
    let is_conv_working = conv.status == ConversationStatus::Working;
    let mut i = 0;

    while i < steps.len() {
        let step = steps[i];
        match &step.kind {
            // AP-07: Only ToolCall and Thinking fold into step groups; Note renders centered outside groups.
            StepKind::ToolCall { .. } | StepKind::Thinking => {
                let group_start = i;
                let group_id = step.id.0;
                while i < steps.len() && matches!(steps[i].kind, StepKind::ToolCall { .. } | StepKind::Thinking) {
                    i += 1;
                }
                let group_steps: Vec<ConversationStep> = steps[group_start..i].iter().map(|s| (*s).clone()).collect();
                let is_trailing_live = i == steps.len() && conv.status == ConversationStatus::Working;
                let has_running = is_trailing_live || group_steps.iter().any(|s| s.status == StepStatus::Running);
                elements.push(
                    StepGroupView {
                        steps: group_steps,
                        live: has_running,
                        agent_accent,
                        static_snapshot,
                        max_header_width: (max_bubble_files_w + 36.0).max(160.0),
                        key: DiffKey::from(&format!("step-group-{group_id}")),
                    }
                    .into_element(),
                );
            }
            StepKind::Note => {
                elements.push(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::center())
                        .child(
                            label()
                                .width(Size::fill())
                                .text(step.summary.clone())
                                .font_size(11.0)
                                .text_align(TextAlign::Center)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(2)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .into_element(),
                );
                i += 1;
            }
            StepKind::UserPrompt => {
                let is_latest_prompt = latest_prompt == Some(step.id);
                let top_gap = if i > 0 { 6.0 } else { 0.0 };
                elements.push(
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(top_gap, 0.0, 0.0, 0.0))
                        .on_sized(move |e: Event<SizedEventData>| {
                            if is_latest_prompt {
                                follow.prompt_sized(e.area.min_y());
                            }
                        })
                        .child(UserMessageBubble {
                            text: step.summary.clone(),
                            files: step.files.clone(),
                            steer: step.steer,
                            max_files_width: max_bubble_files_w,
                            animate_in: is_latest_prompt && is_conv_working && !static_snapshot,
                            key: DiffKey::from(&format!("user-{}", step.id.0)),
                        })
                        .into_element(),
                );
                i += 1;
            }
            StepKind::Response => {
                let is_latest_answer = latest_answer == Some(step.id);
                elements.push(
                    AnswerMessageView {
                        text: step.summary.clone(),
                        streaming: step.streaming,
                        is_latest: is_latest_answer,
                        agent_accent,
                        static_snapshot,
                        key: DiffKey::from(&format!("answer-{}", step.id.0)),
                    }
                    .into_element(),
                );
                i += 1;
            }
            StepKind::Confirmation { prompt, resolved } => {
                elements.push(
                    AgentConfirmCard::new(conv.id, step.id, agent_name, prompt.clone(), *resolved)
                        .static_snapshot(static_snapshot)
                        .key(step.id.0)
                        .into_element(),
                );
                i += 1;
            }
            StepKind::AgentTable(table) => {
                elements.push(AgentTableCard::new(table.clone()).key(step.id.0).into_element());
                i += 1;
            }
            StepKind::DeclaredPage(page) => {
                elements.push(AgentDeclaredPageCard::new(page.clone()).key(step.id.0).into_element());
                i += 1;
            }
            StepKind::HtmlPage(page) => {
                elements.push(
                    AgentHtmlPageCard::new(conv.id, step.id, page.clone())
                        .key(step.id.0)
                        .into_element(),
                );
                i += 1;
            }
            StepKind::Error => {
                elements.push(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(9.0, 11.0, 9.0, 11.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(theme.rgba(ThemeRole::Danger).with_alpha(0.14).to_color())
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(theme.rgba(ThemeRole::Danger).with_alpha(0.4).to_color()),
                        )
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Danger))
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                label()
                                    .text(step.summary.clone())
                                    .font_size(12.0)
                                    .line_height(1.4)
                                    .color(theme.color(ThemeRole::Danger)),
                            ),
                        )
                        .into_element(),
                );
                i += 1;
            }
        }
    }

    elements
}

// ============================================================================
// Step Group (`AP-07`)
// ============================================================================

#[derive(Clone, PartialEq)]
struct StepGroupView {
    steps: Vec<ConversationStep>,
    live: bool,
    agent_accent: Color,
    static_snapshot: bool,
    max_header_width: f32,
    key: DiffKey,
}

impl KeyExt for StepGroupView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

/// Tallest the step list opens to before it scrolls, padding included.
const STEP_BODY_MAX_H: f32 = 244.0;
/// The step list's own padding, top plus bottom, inside [`STEP_BODY_MAX_H`].
const STEP_BODY_PAD_H: f32 = 8.0;
const STEP_HEAD_H: f32 = 28.0;
const STEP_GROUP_RADIUS: f32 = 14.0;

/// How far row `index` has appeared while the group is `open` of the way open: later rows start a little later and all
/// finish with the group, so the list cascades in on open and folds away bottom first on close.
pub(crate) fn step_row_reveal(open: f32, index: usize) -> f32 {
    let delay = index.min(5) as f32 * 0.07;
    ((open - delay) / (1.0 - delay)).clamp(0.0, 1.0)
}

impl Component for StepGroupView {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let instant = self.static_snapshot || reduce_motion;
        let mut chosen = use_state(|| None::<bool>);
        let mut was_live = use_state(|| self.live);
        let started_at = use_state(|| self.live.then(Instant::now));
        let mut ended_at = use_state(|| None::<Instant>);
        let mut measured_body_h = use_state(|| (self.steps.len() as f32 * 24.0 + STEP_BODY_PAD_H).min(STEP_BODY_MAX_H));
        let mut cluster_w = use_state(|| 150.0f32);
        let mut avail_w = use_state(|| self.max_header_width);
        let head_fb = use_interactive_feedback(true);
        let head_a11y = use_a11y();
        let head_focus = use_focus(head_a11y);

        // The finished badge pops in on a small spring when the group stops being live.
        let mut badge_pop = use_spring_spec(1.0, glass_motion::MOVE);
        badge_pop.spec(glass_motion::MOVE.motion(reduce_motion));
        if *was_live.peek() && !self.live {
            was_live.set(false);
            if ended_at.peek().is_none() {
                ended_at.set(Some(Instant::now()));
            }
            if !instant {
                badge_pop.set(0.55, true, None);
                badge_pop.set(1.0, false, None);
            }
        } else if !*was_live.peek() && self.live {
            was_live.set(true);
        }

        // AP-07: User click overrides open/closed state EVEN while live (`group.chosen ?? group.live`).
        let is_open = chosen.read().unwrap_or(self.live);

        // One shape from pill to card: width, height, padding, corners and chevron all ride this spring. Geometry
        // opens on MORPH_OPEN's small bounce and closes critically damped (LiquidGlassMotion.md section 7).
        let open_target = if is_open { 1.0 } else { 0.0 };
        let mut open = use_spring_spec(open_target, glass_motion::MORPH_OPEN);
        if open.peek().target != open_target {
            open.spec(
                if is_open {
                    glass_motion::MORPH_OPEN
                } else {
                    glass_motion::MORPH_CLOSE
                }
                .motion(reduce_motion),
            );
            open.set(open_target, instant, None);
        }
        // Steps arriving while open grow the card on the MOVE spring instead of snapping it taller.
        let body_target = *measured_body_h.read();
        let mut body_h = use_spring_spec(body_target, glass_motion::MOVE);
        body_h.spec(glass_motion::MOVE.motion(reduce_motion));
        if body_h.peek().target != body_target {
            body_h.set(body_target, instant, None);
        }

        let live_anim = use_animation_with_dependencies(&self.live, |conf, live| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *live { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(320))
                .ease(Ease::Out)
                .function(motion::css_ease_out_fn())
        });
        let live_t = if instant {
            if self.live { 1.0 } else { 0.0 }
        } else {
            live_anim.get().value().clamp(0.0, 1.0)
        };

        let live_shimmer_active = self.live && !instant;
        let shimmer_anim = use_animation_with_dependencies(&live_shimmer_active, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::reverse());
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(1700))
                .ease(Ease::InOut)
        });

        let open_raw = open.value();
        let open_t = open_raw.clamp(0.0, 1.0);

        let header_text = if self.live {
            self.steps
                .last()
                .map(|s| match &s.kind {
                    // Zendia's own tools tell what they did ("Read the page"); the agent's others give only their name.
                    StepKind::ToolCall { tool } if *tool == s.summary => format!("Used {tool}"),
                    _ => s.summary.clone(),
                })
                .unwrap_or_else(|| format!("{} steps", self.steps.len()))
        } else {
            let count = self.steps.len();
            let failed = self.steps.iter().filter(|s| s.status == StepStatus::Failed).count();
            let mut parts: Vec<String> = Vec::new();
            if let (Some(start), Some(end)) = (*started_at.read(), *ended_at.read()) {
                let secs = end.saturating_duration_since(start).as_secs().max(1);
                parts.push(format!("Worked for {}", format_duration_secs(secs)));
            }
            parts.push(if count == 1 {
                "1 step".to_string()
            } else {
                format!("{count} steps")
            });
            if failed > 0 {
                parts.push(format!("{failed} failed"));
            }
            parts.join(" \u{00b7} ")
        };

        let base_head_col = mix_color(
            theme.color(ThemeRole::TextMuted),
            theme.color(ThemeRole::Text),
            head_fb.hover_progress(),
        );
        let head_col = if live_shimmer_active {
            let s = shimmer_anim.get().value().clamp(0.0, 1.0);
            mix_color(base_head_col, theme.color(ThemeRole::Text), 0.35 + s * 0.55)
        } else {
            base_head_col
        };
        let is_dark = theme.scheme.is_dark();
        let accent = self.agent_accent;
        let failed_count = self.steps.iter().filter(|s| s.status == StepStatus::Failed).count();

        // Surface: the same raised material closed and open, warmed toward the agent's accent while live.
        let neutral_bg = theme
            .rgba(ThemeRole::SurfaceRaised)
            .with_alpha(if is_dark { 0.46 } else { 0.54 })
            .to_color();
        let live_bg = Color::from_argb(if is_dark { 34 } else { 26 }, accent.r(), accent.g(), accent.b());
        let card_bg = mix_color(neutral_bg, live_bg, live_t);
        let neutral_edge = theme.rgba(ThemeRole::Border).with_alpha(0.55).to_color();
        let live_edge = Color::from_argb(if is_dark { 70 } else { 60 }, accent.r(), accent.g(), accent.b());
        let card_edge = mix_color(neutral_edge, live_edge, live_t);
        let hairline_col = mix_color(
            theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color(),
            Color::from_argb(if is_dark { 82 } else { 68 }, accent.r(), accent.g(), accent.b()),
            live_t,
        );

        let avail = (*avail_w.read()).max(120.0);
        let collapsed_w = (*cluster_w.read() + 7.0 + 9.0 + 7.0 + 16.0).min(avail);
        let card_w = collapsed_w + (avail - collapsed_w) * open_t;
        let head_radius = STEP_GROUP_RADIUS - 4.0 * open_t;
        let head_max_w = (avail.min(self.max_header_width.max(200.0)) - 56.0).max(96.0);

        let body_visible = is_open || open_raw > 0.002;
        let fold_section = body_visible.then(|| {
            let needs_scroll = *measured_body_h.read() >= STEP_BODY_MAX_H - 1.0;
            let mut list = rect().width(Size::fill()).spacing(4.0);
            for (index, s) in self.steps.iter().enumerate() {
                list = list.child(StepRowView {
                    step: s.clone(),
                    live: self.live,
                    agent_accent: accent,
                    static_snapshot: self.static_snapshot,
                    reveal: if instant { 1.0 } else { step_row_reveal(open_t, index) },
                    key: DiffKey::from(&format!("step-row-{}", s.id.0)),
                });
            }
            let content_el: Element = if needs_scroll {
                ScrollView::new()
                    .width(Size::fill())
                    .height(Size::px(STEP_BODY_MAX_H - STEP_BODY_PAD_H))
                    .show_scrollbar(false)
                    .child(list)
                    .into_element()
            } else {
                list.into_element()
            };
            rect()
                .width(Size::fill())
                .height(Size::px((body_h.value() * open_raw).max(0.0)))
                .overflow(Overflow::Clip)
                .child(
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(0.0, 0.0, 0.0, 7.0))
                        .padding(Gaps::new(4.0, 2.0, 4.0, 11.0))
                        .on_sized(move |e: Event<SizedEventData>| {
                            let h = e.area.height().min(STEP_BODY_MAX_H);
                            if (*measured_body_h.peek() - h).abs() > 1.0 {
                                measured_body_h.set(h);
                            }
                        })
                        .child(
                            rect()
                                .position(Position::new_absolute().left(0.0).top(4.0).bottom(4.0))
                                .width(Size::px(1.5))
                                .corner_radius(CornerRadius::new_all(999.0))
                                .background(hairline_col),
                        )
                        .child(content_el),
                )
        });

        // Leading status badge: the dot orb dancing the latest step while live, a check (or cross) that pops in once
        // done.
        let leading_badge: Element = if self.live {
            let phase = self
                .steps
                .iter()
                .rev()
                .find(|s| s.status == StepStatus::Running)
                .or(self.steps.last())
                .map_or(OrbPhase::Thinking, |s| OrbPhase::for_step(&s.kind));
            WorkingOrb::new(phase, accent).size(17.0).into_element()
        } else {
            let (role, icon, icon_size) = if failed_count > 0 {
                (ThemeRole::Danger, "close", 9.0)
            } else {
                (ThemeRole::Success, "check", 9.5)
            };
            rect()
                .width(Size::px(15.0))
                .height(Size::px(15.0))
                .scale(badge_pop.value())
                .corner_radius(CornerRadius::new_all(999.0))
                .background(theme.rgba(role).with_alpha(0.16).to_color())
                .center()
                .child(Icon::new(icon).size(IconSize::fit(icon_size)).role(role))
                .into_element()
        };

        let header_btn = crate::ui::kit::PressWrap::new(Corners::Fixed(head_radius))
            .height(Size::px(STEP_HEAD_H))
            .width(Size::fill())
            // Lifts into glass while pressed, sized to the control (LiquidGlassEverywhere.md).
            .child(
                rect()
                    .a11y_id(head_a11y)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Toggle agent steps")
                    .width(Size::fill())
                    .height(Size::fill())
                    .overflow(Overflow::Clip)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .padding(Gaps::new(0.0, 9.0, 0.0, 7.0))
                    .corner_radius(CornerRadius::new_all(head_radius))
                    .background(head_fb.background(
                        Color::TRANSPARENT,
                        theme.rgba(ThemeRole::Text).with_alpha(0.05).to_color(),
                        theme.rgba(ThemeRole::Text).with_alpha(0.09).to_color(),
                    ))
                    .border(focus_ring_border(
                        matches!(head_focus(), Focus::Keyboard),
                        &theme,
                        Border::new(),
                    ))
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(head_fb.on_pointer_over())
                    .on_pointer_out(head_fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        chosen.set(Some(!is_open));
                    })
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(7.0)
                            .on_sized(move |e: Event<SizedEventData>| {
                                let w = e.area.width();
                                if (*cluster_w.peek() - w).abs() > 0.5 {
                                    cluster_w.set(w);
                                }
                            })
                            .child(leading_badge)
                            .child(
                                RollingText::new(header_text)
                                    .font_size(12.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .max_width(head_max_w)
                                    .color(head_col),
                            ),
                    )
                    .child(
                        rect()
                            .opacity(0.60)
                            .rotate(open_t * 90.0)
                            .child(chevron_right_icon(IconSize::Small, head_col)),
                    ),
            );

        rect()
            .width(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.width();
                if w > 40.0 && (*avail_w.peek() - w).abs() > 1.0 {
                    avail_w.set(w);
                }
            })
            .child(
                rect()
                    .width(Size::px(card_w))
                    .corner_radius(CornerRadius::new_all(STEP_GROUP_RADIUS))
                    .overflow(Overflow::Clip)
                    .background(card_bg)
                    .border(
                        Border::new()
                            .width(0.5)
                            .alignment(BorderAlignment::Inner)
                            .fill(card_edge),
                    )
                    .child(
                        StepCardLiveOverlay::new(self.live, accent, STEP_GROUP_RADIUS)
                            .static_snapshot(self.static_snapshot),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(4.0 * open_t, 6.0 * open_t, 5.0 * open_t, 6.0 * open_t))
                            .child(header_btn)
                            .maybe_child(fold_section),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct StepRowView {
    step: ConversationStep,
    live: bool,
    agent_accent: Color,
    static_snapshot: bool,
    /// How far the row has cascaded in as its group opens (`step_row_reveal`).
    reveal: f32,
    key: DiffKey,
}

impl KeyExt for StepRowView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for StepRowView {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let animate_fresh = self.live && !self.static_snapshot;
        let fresh_anim = use_animation_with_dependencies(&animate_fresh, |conf, fresh| {
            if *fresh {
                conf.on_creation(OnCreation::Run);
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.0, 1.0)
                .duration(motion::STEP_FRESH_IN)
                .ease(Ease::Out)
                .function(motion::ease_rise_fn())
        });
        let t = if animate_fresh {
            fresh_anim.get().value().clamp(0.0, 1.0)
        } else {
            1.0
        };

        let is_running = self.step.status == StepStatus::Running;
        let is_dark = theme.scheme.is_dark();

        // A step that finishes in view pops its check (or cross) in on the same spring as its group's badge.
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut was_running = use_state(|| is_running);
        let mut done_pop = use_spring_spec(1.0, glass_motion::MOVE);
        done_pop.spec(glass_motion::MOVE.motion(reduce_motion));
        if *was_running.peek() != is_running {
            was_running.set(is_running);
            if !is_running && !reduce_motion && !self.static_snapshot {
                done_pop.set(0.55, true, None);
                done_pop.set(1.0, false, None);
            }
        }
        let pop = done_pop.value();

        let status_el: Element = match self.step.status {
            StepStatus::Running => WorkingOrb::new(OrbPhase::for_step(&self.step.kind), self.agent_accent)
                .size(16.0)
                .into_element(),
            StepStatus::Completed => rect()
                .width(Size::px(14.0))
                .height(Size::px(14.0))
                .scale(pop)
                .corner_radius(CornerRadius::new_all(999.0))
                .background(theme.rgba(ThemeRole::Success).with_alpha(0.15).to_color())
                .center()
                .child(Icon::new("check").size(IconSize::fit(9.0)).role(ThemeRole::Success))
                .into_element(),
            StepStatus::Failed => rect()
                .width(Size::px(14.0))
                .height(Size::px(14.0))
                .scale(pop)
                .corner_radius(CornerRadius::new_all(999.0))
                .background(theme.rgba(ThemeRole::Danger).with_alpha(0.16).to_color())
                .center()
                .child(Icon::new("close").size(IconSize::fit(9.0)).role(ThemeRole::Danger))
                .into_element(),
            StepStatus::Pending | StepStatus::WaitingForUser => rect()
                .width(Size::px(14.0))
                .height(Size::px(14.0))
                .center()
                .child(
                    rect()
                        .width(Size::px(5.0))
                        .height(Size::px(5.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(theme.faded(ThemeRole::TextMuted, 0.65)),
                )
                .into_element(),
        };

        let mut text_col = rect()
            .width(Size::flex(1.0))
            .overflow(Overflow::Clip)
            .spacing(1.5)
            .child(
                label()
                    .width(Size::fill())
                    .text(self.step.summary.clone())
                    .font_size(12.0)
                    .line_height(1.38)
                    .font_weight(if is_running {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .color(if is_running {
                        theme.color(ThemeRole::Text)
                    } else {
                        theme.color(ThemeRole::TextMuted)
                    })
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis),
            );
        if let Some(detail) = &self.step.detail
            && !detail.trim().is_empty()
        {
            text_col = text_col.child(
                label()
                    .width(Size::fill())
                    .text(detail.clone())
                    .font_size(11.0)
                    .color(theme.faded(ThemeRole::TextMuted, 0.75))
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis),
            );
        }

        let row_bg = if is_running {
            Color::from_argb(
                if is_dark { 30 } else { 20 },
                self.agent_accent.r(),
                self.agent_accent.g(),
                self.agent_accent.b(),
            )
        } else {
            Color::TRANSPARENT
        };

        rect()
            .width(Size::fill())
            .offset_y((1.0 - t) * -6.0 + (1.0 - self.reveal) * -5.0)
            .opacity(t * self.reveal)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::start())
            .spacing(8.0)
            .corner_radius(CornerRadius::new_all(8.0))
            .background(row_bg)
            .padding(if is_running {
                Gaps::new(4.0, 7.0, 4.0, 5.0)
            } else {
                Gaps::new(2.0, 4.0, 2.0, 2.0)
            })
            .child(
                rect()
                    .padding(Gaps::new(if is_running { 0.5 } else { 1.5 }, 0.0, 0.0, 0.0))
                    .child(status_el),
            )
            .child(text_col)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// User Bubble (`AP-06`) & Answer View (`AP-08`)
// ============================================================================

#[derive(Clone, PartialEq)]
struct UserMessageBubble {
    text: String,
    files: Vec<String>,
    steer: Option<SteerStatus>,
    max_files_width: f32,
    animate_in: bool,
    key: DiffKey,
}

impl KeyExt for UserMessageBubble {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for UserMessageBubble {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let core = use_core();
        let mut hovered = use_state(|| false);
        let mut copied = use_state(|| false);
        let copy_fb = use_interactive_feedback(true);

        let enter_anim = use_animation_with_dependencies(&self.animate_in, |conf, live| {
            if *live {
                conf.on_creation(OnCreation::Run);
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.0, 1.0)
                .duration(motion::AGENT_MSG_IN)
                .ease(Ease::Out)
                .function(motion::ease_rise_fn())
        });
        let enter_t = if self.animate_in {
            enter_anim.get().value().clamp(0.0, 1.0)
        } else {
            1.0
        };

        let show_copy = *hovered.read() || *copied.read() || copy_fb.is_hovered();
        let copy_fade = use_animation_with_dependencies(&show_copy, |conf, show| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *show { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::HOVER)
                .ease(Ease::Out)
                .function(motion::css_ease_default_fn())
        });

        let user_rgba = theme.rgba(ThemeRole::AgentUser);
        let is_dark = theme.scheme.is_dark();
        let bubble_radii = (16.0, 16.0, 5.0, 16.0);
        let bubble_fill = user_bubble_fill(user_rgba, theme.scheme, bubble_radii);
        let bubble_border = user_rgba.with_alpha(if is_dark { 0.38 } else { 0.34 }).to_color();
        let bubble_shadow = Shadow::new().y(2.0).blur(10.0).spread(-2.0).color(Color::from_argb(
            if is_dark { 48 } else { 18 },
            0,
            0,
            0,
        ));
        let chip_bg = user_rgba.with_alpha(0.22).to_color();

        // AP-06: Dim ONLY while Queued or Steering (`0.55`), never when Delivered.
        let is_pending_steer = matches!(self.steer, Some(SteerStatus::Queued | SteerStatus::Steering));
        let steer_label = match self.steer {
            Some(SteerStatus::Steering) => Some("Steering…"),
            Some(SteerStatus::Queued) => Some("Queued"),
            Some(SteerStatus::Delivered) | None => None,
        };

        // Sent pictures show as themselves (a file still on disk that is an image, by its name or its bytes); the
        // other files as chips below.
        let (image_files, chip_files): (Vec<&String>, Vec<&String>) = self.files.iter().partition(|raw| {
            let path = std::path::Path::new(raw.as_str());
            path.is_absolute()
                && path.is_file()
                && (AttachmentKind::from_filename(raw) == AttachmentKind::Image
                    || crate::ui::agent::attachments::file_is_image(path))
        });
        let images_el = (!image_files.is_empty()).then(|| {
            const SENT_THUMB: f32 = 96.0;
            let row_budget = self.max_files_width.max(120.0);
            let per_row = (((row_budget + 6.0) / (SENT_THUMB + 6.0)).floor() as usize).max(1);
            let mut stack = rect()
                .spacing(6.0)
                .margin(Gaps::new(6.0, 0.0, 0.0, 0.0))
                .cross_align(Alignment::end());
            for chunk in image_files.chunks(per_row) {
                let mut row = rect()
                    .height(Size::px(SENT_THUMB))
                    .direction(Direction::Horizontal)
                    .spacing(6.0);
                for raw in chunk {
                    let name = std::path::Path::new(raw.as_str())
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(raw.as_str())
                        .to_string();
                    row = row.child(
                        KitTooltip::new(name).child(
                            rect()
                                .width(Size::px(SENT_THUMB))
                                .height(Size::px(SENT_THUMB))
                                .corner_radius(CornerRadius::new_all(12.0))
                                .overflow(Overflow::Clip)
                                .background(chip_bg)
                                .border(
                                    Border::new()
                                        .width(0.5)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(bubble_border),
                                )
                                .child(crate::ui::agent::attachments::AttachmentImagePreview {
                                    path: std::path::PathBuf::from(raw.as_str()),
                                    size: SENT_THUMB,
                                    static_snapshot: false,
                                    key: DiffKey::from(&raw.to_string()),
                                }),
                        ),
                    );
                }
                stack = stack.child(row);
            }
            stack
        });

        // AP-06: Sent files BELOW text (`margin-top: 6px`), packed onto explicit wrapped rows with ellipsized names.
        let files_el = (!chip_files.is_empty()).then(|| {
            let row_budget = self.max_files_width.max(120.0);
            let max_single_name_w = (row_budget - 22.0).max(72.0);
            let mut rows: Vec<Vec<String>> = Vec::new();
            let mut cur_row: Vec<String> = Vec::new();
            let mut cur_w = 0.0f32;
            for raw in chip_files {
                let display = std::path::Path::new(raw)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(raw.as_str())
                    .to_string();
                let est_w = (display.chars().count() as f32 * 7.2 + 22.0).min(row_budget);
                if !cur_row.is_empty() && cur_w + 4.0 + est_w > row_budget {
                    rows.push(cur_row);
                    cur_row = Vec::new();
                    cur_w = 0.0;
                }
                if !cur_row.is_empty() {
                    cur_w += 4.0;
                }
                cur_w += est_w;
                cur_row.push(display);
            }
            if !cur_row.is_empty() {
                rows.push(cur_row);
            }

            let mut stack = rect()
                .spacing(4.0)
                .margin(Gaps::new(6.0, 0.0, 0.0, 0.0))
                .cross_align(Alignment::end());
            for group in rows {
                let group_len = group.len();
                let chip_max_name_w = if group_len <= 1 {
                    max_single_name_w
                } else {
                    ((row_budget - 4.0 * (group_len - 1) as f32 - 18.0 * group_len as f32) / group_len as f32).max(56.0)
                };
                let mut row = rect()
                    .height(Size::px(20.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(4.0);
                for name in group {
                    row = row.child(
                        rect()
                            .height(Size::px(20.0))
                            .padding(Gaps::new(0.0, 9.0, 0.0, 9.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(chip_bg)
                            .child(
                                label()
                                    .text(name)
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1)
                                    .max_width(Size::px(chip_max_name_w))
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    );
                }
                stack = stack.child(row);
            }
            stack
        });

        let copy_opacity = copy_fade.get().value().clamp(0.0, 1.0);
        let is_copied = *copied.read();
        let shown_text = display_text(&self.text);
        let copy_text = shown_text.clone();
        let copy_bg = copy_fb.background(
            theme
                .rgba(ThemeRole::SurfaceRaised)
                .with_alpha(if is_dark { 0.72 } else { 0.85 })
                .to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color(),
        );
        let copy_border = theme.rgba(ThemeRole::Border).with_alpha(0.50).to_color();

        let copy_btn = (copy_opacity > 0.01).then(|| {
            rect().opacity(copy_opacity).child(
                KitTooltip::new(if is_copied { "Copied" } else { "Copy" }).child(
                    crate::ui::kit::PressWrap::new(Corners::Capsule)
                        .width(Size::px(24.0))
                        .height(Size::px(24.0))
                        // Lifts into glass while pressed, sized to the button (LiquidGlassEverywhere.md).
                        .child(
                            rect()
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Copy")
                                .width(Size::fill())
                                .height(Size::fill())
                                .corner_radius(CornerRadius::new_all(999.0))
                                .background(copy_bg)
                                .border(
                                    Border::new()
                                        .width(0.5)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(copy_border),
                                )
                                .center()
                                .cursor(CursorIcon::Pointer)
                                .on_pointer_over(copy_fb.on_pointer_over())
                                .on_pointer_out(copy_fb.on_pointer_out())
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    copy_to_clipboard(&copy_text);
                                    copied.set(true);
                                    spawn(async move {
                                        timer(Duration::from_millis(1400)).await;
                                        copied.set(false);
                                    });
                                })
                                .child(
                                    Icon::new(if is_copied { "check" } else { "copy" })
                                        .size(IconSize::Small)
                                        .role(if is_copied {
                                            ThemeRole::Success
                                        } else if copy_fb.is_hovered() {
                                            ThemeRole::Text
                                        } else {
                                            ThemeRole::TextMuted
                                        }),
                                ),
                        ),
                ),
            )
        });

        // Mentions read as `@name` in the request, with each tab's chip below to go to it.
        let pieces = segments(&self.text);
        let has_mentions = pieces.iter().any(|piece| matches!(piece, Segment::Mention { .. }));
        let (request_el, mention_el) = if has_mentions {
            let accent = theme.color(ThemeRole::Accent);
            let text_col = theme.color(ThemeRole::Text);
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut chips: Vec<MentionChip> = Vec::new();
            let mut seen: Vec<TabId> = Vec::new();
            let model = core.read_slices(crate::ui::core_view::SliceMask::TABS);
            for piece in pieces {
                match piece {
                    Segment::Text(text) => spans.push(Span::new(text.to_string()).font_size(13.0).color(text_col)),
                    Segment::Mention { label, tab_id } => {
                        spans.push(
                            Span::new(format!("@{label}"))
                                .font_size(13.0)
                                .color(accent)
                                .font_weight(FontWeight::SEMI_BOLD),
                        );
                        if seen.contains(&tab_id) {
                            continue;
                        }
                        seen.push(tab_id);
                        let mut face = TabFace::of(&model, tab_id, None);
                        // Who holds a tab now says nothing about a request already sent.
                        face.holder = None;
                        let on_press = (!face.closed).then(|| {
                            let core = core.clone();
                            EventHandler::new(move |_: ()| {
                                core.invoke_or_log(Command::TabActivate { tab_id });
                            })
                        });
                        chips.push(
                            MentionChip {
                                label: label.to_string(),
                                face,
                                on_remove: None,
                                on_press,
                                key: DiffKey::None,
                            }
                            .key(tab_id.0),
                        );
                    }
                }
            }
            let request = SelectableMarkdownParagraph {
                spans,
                line_height: 1.48,
                code_highlights: Vec::new(),
                fill_width: false,
                max_lines: None,
                key: DiffKey::None,
            };
            let chips = rect().margin(Gaps::new(6.0, 0.0, 0.0, 0.0)).child(chip_rows(
                chips,
                self.max_files_width.max(120.0),
                true,
            ));
            (request.into_element(), Some(chips.into_element()))
        } else {
            let request = SelectableMarkdownParagraph::plain(
                self.text.clone(),
                13.0,
                theme.color(ThemeRole::Text),
                1.48,
                None,
                false,
            );
            (request.into_element(), None)
        };

        let base_opacity = if is_pending_steer { 0.55 } else { 1.0 };

        rect()
            .width(Size::fill())
            .offset_y((1.0 - enter_t) * 6.0)
            .opacity(base_opacity * enter_t)
            .direction(Direction::Horizontal)
            .main_align(Alignment::end())
            .cross_align(Alignment::center())
            .spacing(6.0)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .maybe_child(copy_btn)
            .child(
                rect()
                    .max_width(Size::percent(84.0))
                    .spacing(3.0)
                    .cross_align(Alignment::end())
                    .child(
                        rect()
                            .padding(Gaps::new(8.0, 13.0, 8.0, 13.0))
                            .corner_radius(bubble_radii)
                            .background(bubble_fill)
                            .shadow(bubble_shadow)
                            .border(
                                Border::new()
                                    .width(0.75)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(bubble_border),
                            )
                            .child(request_el)
                            .maybe_child(mention_el)
                            .maybe_child(images_el)
                            .maybe_child(files_el),
                    )
                    .maybe_child(
                        steer_label.map(|s| label().text(s).font_size(10.0).color(theme.color(ThemeRole::TextMuted))),
                    ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct AnswerMessageView {
    text: String,
    streaming: bool,
    is_latest: bool,
    agent_accent: Color,
    static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for AnswerMessageView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AnswerMessageView {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut msg_hovered = use_state(|| false);
        let mut copied = use_state(|| false);
        let btn_fb = use_interactive_feedback(true);
        let btn_a11y = use_a11y();
        let btn_focus = use_focus(btn_a11y);

        let emphasized = *msg_hovered.read() || *copied.read() || btn_fb.is_hovered() || btn_focus().is_focused();
        let rest_opacity = if self.is_latest { 0.42 } else { 0.0 };
        let opacity_anim =
            use_animation_with_dependencies(&(emphasized, self.is_latest), move |conf, (active, latest)| {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Rerun);
                let rest = if *latest { 0.42 } else { 0.0 };
                let (from, to) = if *active { (rest, 1.0) } else { (1.0, rest) };
                AnimNum::new(from, to)
                    .duration(motion::HOVER)
                    .ease(Ease::Out)
                    .function(motion::css_ease_default_fn())
            });

        let show_copy = !self.streaming && !self.text.trim().is_empty();
        let is_copied = *copied.read();
        let copy_text = self.text.clone();
        let btn_bg = btn_fb.background(
            Color::TRANSPARENT,
            theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color(),
        );
        let btn_role = if is_copied {
            ThemeRole::Success
        } else if btn_fb.is_hovered() {
            ThemeRole::Text
        } else {
            ThemeRole::TextMuted
        };
        let btn_base_border = if btn_fb.is_hovered() || is_copied {
            Border::new()
                .width(0.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.rgba(ThemeRole::Border).with_alpha(0.50).to_color())
        } else {
            Border::new()
        };
        let btn_border = focus_ring_border(matches!(btn_focus(), Focus::Keyboard), &theme, btn_base_border);
        let copy_opacity = opacity_anim.get().value().clamp(rest_opacity, 1.0);

        rect()
            .width(Size::fill())
            .spacing(4.0)
            .on_pointer_over(move |_| msg_hovered.set_if_modified(true))
            .on_pointer_out(move |_| msg_hovered.set_if_modified(false))
            .child(MarkdownView::new(self.text.clone()).streaming(self.streaming))
            .maybe_child(self.streaming.then(|| {
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                    .child(StreamingCursorOrb::new(self.agent_accent).static_snapshot(self.static_snapshot))
            }))
            .maybe_child(show_copy.then(|| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(22.0))
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::start())
                    .cross_align(Alignment::center())
                    .margin(Gaps::new(0.0, 0.0, 0.0, -5.0))
                    .opacity(copy_opacity)
                    .child(
                        crate::ui::kit::PressWrap::new(Corners::Capsule)
                            .width(Size::auto())
                            // Lifts into glass while pressed, sized to the pill (LiquidGlassEverywhere.md).
                            .child(
                                rect()
                                    .a11y_id(btn_a11y)
                                    .a11y_focusable(true)
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt("Copy answer")
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(4.0)
                                    .padding(Gaps::new(2.0, 8.0, 2.0, 6.0))
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .background(btn_bg)
                                    .border(btn_border)
                                    .cursor(CursorIcon::Pointer)
                                    .on_pointer_over(btn_fb.on_pointer_over())
                                    .on_pointer_out(btn_fb.on_pointer_out())
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        copy_to_clipboard(&copy_text);
                                        copied.set(true);
                                        spawn(async move {
                                            timer(Duration::from_millis(1400)).await;
                                            copied.set(false);
                                        });
                                    })
                                    .child(
                                        Icon::new(if is_copied { "check" } else { "copy" })
                                            .size(IconSize::Small)
                                            .role(btn_role),
                                    )
                                    .child(
                                        label()
                                            .text(if is_copied { "Copied" } else { "Copy" })
                                            .font_size(11.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(btn_role)),
                                    ),
                            ),
                    )
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// Header Chips & Switcher Popovers (`AP-02`, `AP-03`)
// ============================================================================

#[derive(Clone, PartialEq)]
struct AgentChipButton {
    agent_id: String,
    agent_name: String,
    /// What it is doing, in words.
    state: String,
    agent_accent: Color,
    is_working: bool,
    static_snapshot: bool,
    width: f32,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for AgentChipButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AgentChipButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let tint = |alpha: u8| {
            Color::from_argb(
                alpha,
                self.agent_accent.r(),
                self.agent_accent.g(),
                self.agent_accent.b(),
            )
        };
        // At work it takes the agent's colour; at rest it is a plate like the rest of the head.
        let (background, base_border) = if self.is_working {
            (
                fb.background(tint(58), tint(76), tint(96)),
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(tint(140)),
            )
        } else {
            (
                fb.background(
                    plate_color(&theme, Plate::Rest),
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ),
                plate_edge(&theme),
            )
        };
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, base_border);
        let on_press = self.on_press.clone();
        let padding = Gaps::new(0.0, 14.0, 0.0, 5.0);
        let badge = rect()
            .width(Size::px(32.0))
            .height(Size::px(32.0))
            .center()
            .maybe_child(self.is_working.then(|| {
                AgentAvatarOrbit::working(true, self.agent_accent, 32.0).static_snapshot(self.static_snapshot)
            }))
            .child(agent_badge_emblem(
                &self.agent_id,
                if self.is_working { 26.0 } else { 32.0 },
                if self.is_working { 16.0 } else { 20.0 },
                999.0,
                false,
            ));

        KitTooltip::new("Switch agent").child(
            fb_liquid.attach(
                rect()
                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                    .child(fb_liquid.lift_in(Corners::Capsule, padding))
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(format!("Switch agent. {}: {}", self.agent_name, self.state))
                    .width(Size::px(self.width))
                    .height(Size::px(HEAD_CAPSULE))
                    .padding(padding)
                    .corner_radius(CornerRadius::new_all(HEAD_CAPSULE / 2.0))
                    .background(background)
                    .border(border)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(9.0)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| on_press.call(e))
                    .child(badge)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .child(
                                label()
                                    .width(Size::fill())
                                    .text(self.agent_name.clone())
                                    .font_size(13.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            )
                            .child(
                                label()
                                    .width(Size::fill())
                                    .text(self.state.clone())
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    )
                    .child(Icon::new("choose").size(IconSize::Small).role(ThemeRole::TextMuted)),
                Some(fb),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct OtherChatsButton {
    others: Vec<Conversation>,
    agent_names: HashMap<String, String>,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for OtherChatsButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for OtherChatsButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let describe = |conv: &Conversation| -> String {
            let name = self
                .agent_names
                .get(&conv.agent_id.0)
                .or_else(|| {
                    self.agent_names
                        .iter()
                        .find(|(k, _)| same_agent_id(k, &conv.agent_id.0))
                        .map(|(_, v)| v)
                })
                .map(|s| s.as_str())
                .unwrap_or("Agent");
            let working = if conv.status == ConversationStatus::Working {
                " (working)"
            } else {
                ""
            };
            let title = if conv.title.trim().is_empty() {
                "New conversation"
            } else {
                conv.title.as_str()
            };
            format!("{name}{working}: {title}")
        };
        let tip = if self.others.len() == 1 {
            format!("Switch to {}", describe(&self.others[0]))
        } else {
            let lines: Vec<String> = self.others.iter().map(describe).collect();
            format!("Also on this tab:\n{}", lines.join("\n"))
        };

        let bg = fb.background(
            Color::TRANSPARENT,
            theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(),
        );
        let logo_opacity = 0.70 + 0.30 * fb.hover_progress();
        let text_col = mix_color(
            theme.color(ThemeRole::TextMuted),
            theme.color(ThemeRole::Text),
            fb.hover_progress(),
        );
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let on_press = self.on_press.clone();

        let mut stack = fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Capsule, Gaps::new(0.0, 6.0, 0.0, 4.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(tip.clone())
                .height(Size::px(24.0))
                .padding(Gaps::new(0.0, 6.0, 0.0, 4.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(bg)
                .border(border)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| on_press.call(e)),
            Some(fb),
        );

        let cutout_col = theme.color(ThemeRole::Surface);
        for (idx, other) in self.others.iter().take(2).enumerate() {
            let is_work = other.status == ConversationStatus::Working;
            let ring_col = theme.agent_color(&other.agent_id.0);
            let mut badge = rect()
                .width(Size::px(18.0))
                .height(Size::px(18.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(Color::WHITE)
                .opacity(logo_opacity)
                .border(
                    Border::new()
                        .width(1.5)
                        .alignment(BorderAlignment::Outer)
                        .fill(if is_work { ring_col } else { cutout_col }),
                )
                .shadow(
                    Shadow::new()
                        .y(0.0)
                        .blur(1.0)
                        .spread(0.5)
                        .color(Color::from_argb(32, 0, 0, 0)),
                )
                .center()
                .child(agent_logo_element(&other.agent_id.0, 11.5, false));
            if idx > 0 {
                badge = badge.margin(Gaps::new(0.0, 0.0, 0.0, -4.0));
            }
            stack = stack.child(badge);
        }

        if self.others.len() > 2 {
            stack = stack.child(
                rect().margin(Gaps::new(0.0, 0.0, 0.0, 4.0)).child(
                    label()
                        .text(format!("+{}", self.others.len() - 2))
                        .font_size(11.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(text_col),
                ),
            );
        }

        KitTooltip::new(tip).child(stack)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct AgentSwitcherPopover {
    open: bool,
    agents: Vec<Agent>,
    install_cmds: BTreeMap<AgentId, String>,
    active_agent_id: AgentId,
    composer_a11y_id: AccessibilityId,
    on_select: EventHandler<AgentId>,
    on_close: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for AgentSwitcherPopover {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AgentSwitcherPopover {
    fn render(&self) -> impl IntoElement {
        let _theme = use_theme();
        let mut cursor = use_state(|| 0usize);
        let mut was_open = use_state(|| false);

        if self.open && !*was_open.peek() {
            was_open.set(true);
            let active_idx = self
                .agents
                .iter()
                .position(|a| same_agent_id(&a.id.0, &self.active_agent_id.0) && a.available)
                .or_else(|| self.agents.iter().position(|a| a.available))
                .unwrap_or(0);
            cursor.set(active_idx);
        } else if !self.open && *was_open.peek() {
            was_open.set(false);
        }

        let is_open = self.open;
        let agents_for_key = self.agents.clone();
        let on_select_key = self.on_select.clone();
        let on_close_key = self.on_close.clone();

        let active_cursor = *cursor.read();

        let mut rows = rect().width(Size::fill()).spacing(2.0);
        for (idx, ag) in self.agents.iter().enumerate() {
            let is_cur = same_agent_id(&ag.id.0, &self.active_agent_id.0);
            let is_highlighted = idx == active_cursor && ag.available;
            let aid = ag.id.clone();
            let on_sel = self.on_select.clone();
            let install_cmd = self.install_cmds.get(&ag.id).cloned();
            rows = rows.child(AgentSwitcherRow {
                agent: ag.clone(),
                install_cmd,
                is_current: is_cur,
                highlighted: is_highlighted,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_sel.call(aid.clone());
                }),
                key: DiffKey::from(&ag.id.0),
            });
        }

        let on_close_backdrop = self.on_close.clone();
        rect()
            .layer(Layer::OverlayLevel(crate::ui::theme::POPUP_OVERLAY_LEVEL))
            .position(Position::new_absolute().top(HEAD_POPOVER_TOP).left(HEAD_PAD))
            .maybe_child(self.open.then(|| {
                rect()
                    .layer(Layer::Relative(0))
                    .position(Position::new_global().top(0.0).left(0.0))
                    .width(Size::window_percent(100.0))
                    .height(Size::window_percent(100.0))
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        on_close_backdrop.call(());
                    })
            }))
            .child(
                rect().layer(Layer::Relative(4)).child(
                    PopupPresence::inline(self.open).child(
                        surface_glass(14.0).child(
                            rect()
                                .width(Size::px(236.0))
                                .padding(Gaps::new_all(6.0))
                                .corner_radius(CornerRadius::new_all(12.0))
                                .overflow(Overflow::Clip)
                                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                                    if !is_open {
                                        return;
                                    }
                                    let selectable: Vec<usize> = agents_for_key
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, a)| a.available)
                                        .map(|(i, _)| i)
                                        .collect();
                                    match classify_list_key(&e, ListNavConfig::menu()) {
                                        Some(ListNavAction::MoveNext) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            if let Some(pos) = selectable.iter().position(|&i| i == *cursor.peek()) {
                                                cursor.set(selectable[(pos + 1) % selectable.len()]);
                                            } else if let Some(&first) = selectable.first() {
                                                cursor.set(first);
                                            }
                                        }
                                        Some(ListNavAction::MovePrev) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            if let Some(pos) = selectable.iter().position(|&i| i == *cursor.peek()) {
                                                cursor.set(selectable[(pos + selectable.len() - 1) % selectable.len()]);
                                            } else if let Some(&last) = selectable.last() {
                                                cursor.set(last);
                                            }
                                        }
                                        Some(ListNavAction::First) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            if let Some(&first) = selectable.first() {
                                                cursor.set(first);
                                            }
                                        }
                                        Some(ListNavAction::Last) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            if let Some(&last) = selectable.last() {
                                                cursor.set(last);
                                            }
                                        }
                                        Some(ListNavAction::Activate) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            if let Some(ag) = agents_for_key.get(*cursor.peek())
                                                && ag.available
                                            {
                                                on_select_key.call(ag.id.clone());
                                            }
                                        }
                                        Some(ListNavAction::Dismiss) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            on_close_key.call(());
                                        }
                                        _ => {}
                                    }
                                })
                                .child(rows),
                        ),
                    ),
                ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct AgentSwitcherRow {
    agent: Agent,
    install_cmd: Option<String>,
    is_current: bool,
    highlighted: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for AgentSwitcherRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AgentSwitcherRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = self.agent.available;
        let fb = use_interactive_feedback(enabled);
        let fb_liquid = use_liquid_press(enabled);

        let rest_bg = if self.highlighted {
            theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color()
        } else if self.is_current {
            theme.rgba(ThemeRole::Accent).with_alpha(0.10).to_color()
        } else {
            Color::TRANSPARENT
        };
        let hover_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color();
        let press_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.26).to_color();
        let bg = fb.background(rest_bg, hover_bg, press_bg);
        let on_press = self.on_press.clone();

        let row = fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Fixed(8.0), Gaps::new(0.0, 9.0, 0.0, 8.0)))
                .a11y_role(AccessibilityRole::Button)
                .a11y_enabled(enabled)
                .a11y_alt(format!("Switch to {}", self.agent.name))
                .width(Size::fill())
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 9.0, 0.0, 8.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .opacity(if enabled { 1.0 } else { 0.48 })
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .main_align(Alignment::SpaceBetween)
                .spacing(8.0)
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    if enabled {
                        on_press.call(e);
                    }
                })
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .overflow(Overflow::Clip)
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(agent_badge_emblem(&self.agent.id.0, 20.0, 12.5, 999.0, false))
                        .child(
                            rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                                label()
                                    .width(Size::fill())
                                    .text(self.agent.name.clone())
                                    .font_size(12.0)
                                    .font_weight(if self.is_current {
                                        FontWeight::SEMI_BOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                        ),
                )
                .maybe_child(if self.is_current {
                    Some(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(5.0)
                            .child(
                                label()
                                    .text("current")
                                    .font_size(10.5)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            )
                            .child(Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent))
                            .into_element(),
                    )
                } else if !enabled {
                    Some(
                        label()
                            .text("not installed")
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .into_element(),
                    )
                } else {
                    None
                }),
            Some(fb),
        );

        if !enabled {
            let cmd = self
                .install_cmd
                .as_deref()
                .unwrap_or_else(|| agent_install_command(&self.agent.id.0));
            KitTooltip::new(format!("Install: {cmd}")).child(row).into_element()
        } else {
            row.into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct OtherChatsPopover {
    open: bool,
    convs: Vec<Conversation>,
    active_conv_id: Option<ConversationId>,
    agents: Vec<Agent>,
    on_select: EventHandler<ConversationId>,
    on_dismiss: EventHandler<ConversationId>,
    on_close: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for OtherChatsPopover {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for OtherChatsPopover {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let mut cursor = use_state(|| 0usize);
        let mut was_open = use_state(|| false);

        if self.open && !*was_open.peek() {
            was_open.set(true);
            let idx = self
                .convs
                .iter()
                .position(|c| Some(c.id) != self.active_conv_id)
                .unwrap_or(0);
            cursor.set(idx);
        } else if !self.open && *was_open.peek() {
            was_open.set(false);
        }

        let is_open = self.open;
        let convs_for_key = self.convs.clone();
        let on_sel_key = self.on_select.clone();
        let on_close_key = self.on_close.clone();

        let mut rows = rect().width(Size::fill()).spacing(2.0).child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(2.0, 8.0, 4.0, 8.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text("Chats on this tab")
                        .font_size(10.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(
                    label()
                        .text(format!("{}", self.convs.len()))
                        .font_size(10.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                ),
        );
        let active_cursor = (*cursor.read()).min(self.convs.len().saturating_sub(1));
        for (idx, conv) in self.convs.iter().enumerate() {
            let agent_name = self
                .agents
                .iter()
                .find(|a| same_agent_id(&a.id.0, &conv.agent_id.0))
                .map(|a| a.name.clone())
                .unwrap_or_else(|| conv.agent_id.0.clone());
            let turns = conv.steps.iter().filter(|s| s.kind == StepKind::UserPrompt).count();
            let mut detail_parts = vec![agent_name];
            if turns == 1 {
                detail_parts.push("1 turn".to_string());
            } else if turns > 1 {
                detail_parts.push(format!("{turns} turns"));
            }
            match conv.status {
                ConversationStatus::Working => detail_parts.push("working".to_string()),
                ConversationStatus::WaitingForUser => detail_parts.push("needs you".to_string()),
                ConversationStatus::Stopped => detail_parts.push("stopped".to_string()),
                _ => {}
            }
            let is_current = Some(conv.id) == self.active_conv_id;
            if is_current {
                detail_parts.push("shown".to_string());
            }
            let title = if !conv.title.trim().is_empty() {
                conv.title.clone()
            } else if let Some(first_user) = conv.steps.iter().find(|s| s.kind == StepKind::UserPrompt) {
                display_text(&first_user.summary)
            } else {
                "New conversation".to_string()
            };
            let can_dismiss = conv.status != ConversationStatus::Working;
            let cid = conv.id;
            let on_sel = self.on_select.clone();
            let on_dim = self.on_dismiss.clone();
            rows = rows.child(OtherChatRow {
                agent_id: conv.agent_id.0.clone(),
                title,
                detail: detail_parts.join(" \u{00b7} "),
                highlighted: idx == active_cursor,
                is_current,
                can_dismiss,
                on_hover: EventHandler::new(move |_| {
                    cursor.set_if_modified(idx);
                }),
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_sel.call(cid);
                }),
                on_dismiss: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_dim.call(cid);
                }),
                key: DiffKey::from(&format!("other-chat-{}", conv.id.0)),
            });
        }

        let list_el: Element = if self.convs.len() > 6 {
            ScrollView::new()
                .width(Size::fill())
                .max_height(Size::px(300.0))
                .show_scrollbar(false)
                .child(rows)
                .into_element()
        } else {
            rows.into_element()
        };

        let on_close_backdrop = self.on_close.clone();
        rect()
            .layer(Layer::OverlayLevel(crate::ui::theme::POPUP_OVERLAY_LEVEL))
            .position(Position::new_absolute().top(HEAD_POPOVER_TOP).left(100.0))
            .maybe_child(self.open.then(|| {
                rect()
                    .layer(Layer::Relative(0))
                    .position(Position::new_global().top(0.0).left(0.0))
                    .width(Size::window_percent(100.0))
                    .height(Size::window_percent(100.0))
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        on_close_backdrop.call(());
                    })
            }))
            .child(
                rect().layer(Layer::Relative(4)).child(
                    PopupPresence::inline(self.open).child(
                        surface_glass(14.0).child(
                            rect()
                                .width(Size::px(270.0))
                                .padding(Gaps::new_all(6.0))
                                .corner_radius(CornerRadius::new_all(12.0))
                                .overflow(Overflow::Clip)
                                .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation())
                                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                                    if !is_open || convs_for_key.is_empty() {
                                        return;
                                    }
                                    let len = convs_for_key.len();
                                    match classify_list_key(&e, ListNavConfig::menu()) {
                                        Some(ListNavAction::MoveNext) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            let next = (*cursor.peek() + 1) % len;
                                            cursor.set(next);
                                        }
                                        Some(ListNavAction::MovePrev) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            let prev = (*cursor.peek() + len - 1) % len;
                                            cursor.set(prev);
                                        }
                                        Some(ListNavAction::First) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            cursor.set(0);
                                        }
                                        Some(ListNavAction::Last) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            cursor.set(len - 1);
                                        }
                                        Some(ListNavAction::Activate) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            if let Some(c) = convs_for_key.get(*cursor.peek()) {
                                                on_sel_key.call(c.id);
                                            }
                                        }
                                        Some(ListNavAction::Dismiss) => {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            on_close_key.call(());
                                        }
                                        _ => {}
                                    }
                                })
                                .child(list_el),
                        ),
                    ),
                ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct OtherChatRow {
    agent_id: String,
    title: String,
    detail: String,
    highlighted: bool,
    is_current: bool,
    can_dismiss: bool,
    on_hover: EventHandler<()>,
    on_press: EventHandler<Event<PressEventData>>,
    on_dismiss: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for OtherChatRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for OtherChatRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let bg = if self.highlighted {
            fb.background(
                theme.rgba(ThemeRole::Accent).with_alpha(0.14).to_color(),
                theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color(),
                theme.rgba(ThemeRole::Accent).with_alpha(0.24).to_color(),
            )
        } else {
            Color::TRANSPARENT
        };
        let on_hover = self.on_hover.clone();
        let on_press = self.on_press.clone();
        let on_dismiss = self.on_dismiss.clone();
        let mut fb_enter = fb.on_pointer_over();
        let show_dismiss = self.can_dismiss && self.highlighted;

        fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Fixed(8.0), Gaps::new(6.0, 8.0, 6.0, 8.0)))
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.title.clone())
                .width(Size::fill())
                .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(move |e: Event<PointerEventData>| {
                    fb_enter(e);
                    on_hover.call(());
                })
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| on_press.call(e))
                .child(agent_badge_emblem(&self.agent_id, 20.0, 12.5, 999.0, false))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .overflow(Overflow::Clip)
                        .spacing(1.0)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.title.clone())
                                .font_size(12.0)
                                .font_weight(if self.is_current {
                                    FontWeight::SEMI_BOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.detail.clone())
                                .font_size(10.5)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                )
                .maybe_child(
                    self.is_current
                        .then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent)),
                )
                .maybe_child(show_dismiss.then(|| {
                    IconButton::new("close", "Remove chat")
                        .tooltip("Remove chat")
                        .size(20.0)
                        .icon_size(IconSize::Small)
                        .on_press(move |e: Event<PressEventData>| on_dismiss.call(e))
                })),
            Some(fb),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// Staged Attachments (`AP-11`) & Media Warning Banner
// ============================================================================

#[derive(Clone, PartialEq)]
struct StagedMediaTile {
    file: InstructionAttachment,
    static_snapshot: bool,
    on_remove: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for StagedMediaTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for StagedMediaTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let remove_fb = use_interactive_feedback(true);
        let is_video = self.file.kind == AttachmentKind::Video;
        let tip = format!("{} \u{00b7} {}", self.file.name, format_file_size(self.file.size_bytes));
        let on_remove = self.on_remove.clone();
        let remove_bg = remove_fb.background(
            Color::from_argb(153, 0, 0, 0),
            Color::from_argb(217, 0, 0, 0),
            Color::from_argb(235, 0, 0, 0),
        );

        let inner_preview: Element = if is_previewable_local_image(&self.file) {
            AttachmentImagePreview {
                path: PathBuf::from(&self.file.path),
                size: 72.0,
                static_snapshot: self.static_snapshot,
                key: DiffKey::from(&self.file.path),
            }
            .into_element()
        } else {
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .center()
                .spacing(3.0)
                .child(Icon::new("document").size(IconSize::Large).role(ThemeRole::Accent))
                .child(
                    rect().width(Size::fill()).padding(Gaps::new(0.0, 5.0, 0.0, 5.0)).child(
                        label()
                            .width(Size::fill())
                            .text(self.file.name.clone())
                            .font_size(9.5)
                            .text_align(TextAlign::Center)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
                )
                .into_element()
        };

        KitTooltip::new(tip).child(
            rect()
                .width(Size::px(72.0))
                .height(Size::px(72.0))
                .corner_radius(CornerRadius::new_all(16.0))
                .overflow(Overflow::Clip)
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color())
                .border(
                    Border::new()
                        .width(0.5)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.rgba(ThemeRole::Border).with_alpha(0.80).to_color()),
                )
                .child(inner_preview)
                .maybe_child(is_video.then(|| {
                    rect()
                        .position(Position::new_absolute().top(23.0).left(23.0))
                        .width(Size::px(26.0))
                        .height(Size::px(26.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(Color::from_argb(140, 0, 0, 0))
                        .center()
                        .child(colored_icon("play", IconSize::Small, Color::WHITE))
                }))
                .child(
                    rect()
                        .layer(Layer::Relative(2))
                        .position(Position::new_absolute().top(4.0).right(4.0))
                        .child(
                            KitTooltip::new(format!("Remove {}", self.file.name)).child(
                                crate::ui::kit::PressWrap::new(Corners::Capsule)
                                    .height(Size::px(20.0))
                                    .width(Size::px(20.0))
                                    // Lifts into glass while pressed, sized to the control (LiquidGlassEverywhere.md).
                                    .child(
                                        rect()
                                            .a11y_role(AccessibilityRole::Button)
                                            .a11y_alt(format!("Remove {}", self.file.name))
                                            .width(Size::fill())
                                            .height(Size::fill())
                                            .corner_radius(CornerRadius::new_all(999.0))
                                            .background(remove_bg)
                                            .center()
                                            .cursor(CursorIcon::Pointer)
                                            .on_pointer_over(remove_fb.on_pointer_over())
                                            .on_pointer_out(remove_fb.on_pointer_out())
                                            .on_press(move |e: Event<PressEventData>| on_remove.call(e))
                                            .child(colored_icon("close", IconSize::Small, Color::WHITE)),
                                    ),
                            ),
                        ),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct StagedFileChip {
    file: InstructionAttachment,
    max_name_width: f32,
    max_chip_width: f32,
    on_remove: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for StagedFileChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for StagedFileChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let remove_fb = use_interactive_feedback(true);
        let on_remove = self.on_remove.clone();
        let size_str = format_file_size(self.file.size_bytes);
        let tip = format!("{} \u{00b7} {size_str}", self.file.name);
        let x_bg = remove_fb.background(
            Color::TRANSPARENT,
            theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color(),
        );

        KitTooltip::new(tip).child(
            rect()
                .height(Size::px(24.0))
                .max_width(Size::px(self.max_chip_width))
                .overflow(Overflow::Clip)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .padding(Gaps::new(0.0, 4.0, 0.0, 10.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color())
                .child(
                    label()
                        .text(self.file.name.clone())
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1)
                        .max_width(Size::px(self.max_name_width))
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .child(
                    label()
                        .text(size_str)
                        .font_size(11.0)
                        .color(theme.color(ThemeRole::TextMuted))
                        .max_lines(1),
                )
                .child(
                    KitTooltip::new(format!("Remove {}", self.file.name)).child(
                        crate::ui::kit::PressWrap::new(Corners::Capsule)
                            .height(Size::px(18.0))
                            .width(Size::px(18.0))
                            // Lifts into glass while pressed, sized to the control (LiquidGlassEverywhere.md).
                            .child(
                                rect()
                                    .a11y_role(AccessibilityRole::Button)
                                    .a11y_alt(format!("Remove {}", self.file.name))
                                    .width(Size::fill())
                                    .height(Size::fill())
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .background(x_bg)
                                    .center()
                                    .cursor(CursorIcon::Pointer)
                                    .on_pointer_over(remove_fb.on_pointer_over())
                                    .on_pointer_out(remove_fb.on_pointer_out())
                                    .on_press(move |e: Event<PressEventData>| on_remove.call(e))
                                    .child(
                                        Icon::new("close")
                                            .size(IconSize::Small)
                                            .role(if remove_fb.is_hovered() {
                                                ThemeRole::Text
                                            } else {
                                                ThemeRole::TextMuted
                                            }),
                                    ),
                            ),
                    ),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct MediaWarningBanner {
    issue: MediaCompatibilityIssue,
    from_instructions: bool,
    avail_width: f32,
    nudged: bool,
    nudge_seq: u64,
    on_use_best: EventHandler<ModelId>,
    on_pick: EventHandler<()>,
    on_send_anyway: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for MediaWarningBanner {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for MediaWarningBanner {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let nudge_anim = use_animation_with_dependencies(&self.nudge_seq, |conf, seq| {
            if *seq == 0 {
                conf.on_creation(OnCreation::Finish);
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Rerun);
            }
            AnimNum::new(0.0, 1.0)
                .duration(motion::MEDIA_NUDGE)
                .function(Function::Linear)
        });

        let nudge_x = if self.nudge_seq == 0 {
            0.0
        } else {
            let p = nudge_anim.get().value().clamp(0.0, 1.0);
            if p < 0.25 {
                -3.0 * (p / 0.25)
            } else if p < 0.75 {
                -3.0 + 6.0 * ((p - 0.25) / 0.50)
            } else {
                3.0 * (1.0 - (p - 0.75) / 0.25)
            }
        };

        let things: Vec<&str> = self
            .issue
            .unsupported_kinds
            .iter()
            .map(|k| match k {
                AttachmentKind::Image => "images",
                AttachmentKind::Video => "videos",
                AttachmentKind::Audio => "audio",
                AttachmentKind::Pdf => "PDFs",
                AttachmentKind::Document => "documents",
            })
            .collect();
        let things_text = things.join(" or ");
        let body_suffix = if self.from_instructions {
            format!(
                " can't read {things_text} attached to your active instructions. The agent would only get the file's name, so it can't tell what is in it."
            )
        } else {
            format!(
                " can't read {things_text}. The agent would only get the file's name, so it can't tell what is in it."
            )
        };
        let ack_label = if self.from_instructions {
            "Keep anyway"
        } else {
            "Send anyway"
        };

        let border_w = if self.nudged { 1.5 } else { 0.5 };
        let border_col = if self.nudged {
            theme.color(ThemeRole::Warning)
        } else {
            theme.rgba(ThemeRole::Warning).with_alpha(0.55).to_color()
        };

        let on_use = self.on_use_best.clone();
        let on_pick = self.on_pick.clone();
        let on_anyway = self.on_send_anyway.clone();

        let suggestion_pair = self
            .issue
            .suggested_model_id
            .clone()
            .zip(self.issue.suggested_model_name.clone());
        let primary_label = suggestion_pair
            .as_ref()
            .map(|(_, target_name)| format!("Use {}", short_model_name(target_name)));
        let est_primary_w = primary_label
            .as_ref()
            .map(|s| s.chars().count() as f32 * 7.2 + 24.0)
            .unwrap_or(0.0);
        let est_secondary_w = 56.0 + 6.0 + (ack_label.chars().count() as f32 * 7.2 + 22.0);
        let split_action_rows = suggestion_pair.is_some() && (est_primary_w + 6.0 + est_secondary_w > self.avail_width);

        let primary_btn = suggestion_pair.map(|(target_id, target_name)| SmallActionButton {
            label: format!("Use {}", short_model_name(&target_name)),
            tooltip: Some(format!("Switch to {target_name}")),
            primary: true,
            max_label_width: (self.avail_width - 24.0).max(96.0),
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_use.call(target_id.clone());
            }),
            key: DiffKey::None,
        });
        let pick_btn = SmallActionButton {
            label: "Pick…".to_string(),
            tooltip: Some("Choose another model".to_string()),
            primary: false,
            max_label_width: 120.0,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_pick.call(());
            }),
            key: DiffKey::None,
        };
        let ack_btn = SmallActionButton {
            label: ack_label.to_string(),
            tooltip: None,
            primary: false,
            max_label_width: 140.0,
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_anyway.call(());
            }),
            key: DiffKey::None,
        };

        let actions_el: Element = if split_action_rows {
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .maybe_child(primary_btn.map(|btn| {
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .child(btn)
                }))
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(6.0)
                        .child(pick_btn)
                        .child(ack_btn),
                )
                .into_element()
        } else {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .maybe_child(primary_btn)
                .child(pick_btn)
                .child(ack_btn)
                .into_element()
        };

        rect()
            .width(Size::fill())
            .offset_x(nudge_x)
            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
            .spacing(6.0)
            .corner_radius(CornerRadius::new_all(12.0))
            .background(theme.rgba(ThemeRole::Warning).with_alpha(0.15).to_color())
            .border(
                Border::new()
                    .width(border_w)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_col),
            )
            .child(
                paragraph()
                    .width(Size::fill())
                    .font_size(12.0)
                    .line_height(1.4)
                    .color(theme.color(ThemeRole::Text))
                    .span(Span::new(self.issue.model_name.clone()).font_weight(FontWeight::SEMI_BOLD))
                    .span(Span::new(body_suffix)),
            )
            .child(actions_el)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct SmallActionButton {
    label: String,
    tooltip: Option<String>,
    primary: bool,
    max_label_width: f32,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for SmallActionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SmallActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = match theme.scheme {
            ResolvedScheme::Light => Color::WHITE,
            ResolvedScheme::Dark => theme.color(ThemeRole::Ink),
        };
        let (bg, fg, base_border) = if self.primary {
            (
                fb.background(
                    accent,
                    mix_color(accent, Color::BLACK, 0.12),
                    mix_color(accent, Color::BLACK, 0.20),
                ),
                on_accent,
                Border::new(),
            )
        } else {
            (
                fb.background(
                    Color::TRANSPARENT,
                    theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(),
                ),
                theme.color(ThemeRole::Text),
                Border::new()
                    .width(0.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::Border)),
            )
        };
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, base_border);
        let on_press = self.on_press.clone();

        let btn = fb_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(fb_liquid.lift_in(Corners::Fixed(8.0), Gaps::new(3.0, 10.0, 3.0, 10.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .padding(Gaps::new(3.0, 10.0, 3.0, 10.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .border(border)
                .center()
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
                            FontWeight::NORMAL
                        })
                        .color(fg)
                        .max_lines(1)
                        .max_width(Size::px(self.max_label_width))
                        .text_overflow(TextOverflow::Ellipsis),
                ),
            Some(fb),
        );

        if let Some(tip) = &self.tooltip {
            KitTooltip::new(tip.clone()).child(btn).into_element()
        } else {
            btn.into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// Composer Bar Controls (`AP-12`, `DC-01`)
// ============================================================================

#[derive(Clone, PartialEq)]
struct ComposerCaptureRegionButton {
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ComposerCaptureRegionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ComposerCaptureRegionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let bg = fb.background(
            well_color(&theme),
            theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color(),
        );
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let on_press = self.on_press.clone();

        KitTooltip::new("Capture region").child(
            fb_liquid.attach(
                rect()
                    .child(fb_liquid.lift(Corners::Capsule))
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Capture region")
                    .width(Size::px(32.0))
                    .height(Size::px(32.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .border(border)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| on_press.call(e))
                    .child(
                        Icon::new("capture-region")
                            .size(IconSize::Regular)
                            .role(ThemeRole::TextMuted),
                    ),
                Some(fb),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ComposerAttachButton {
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ComposerAttachButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ComposerAttachButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let bg = fb.background(
            well_color(&theme),
            theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color(),
        );
        let icon_col = mix_color(
            theme.color(ThemeRole::TextMuted),
            theme.color(ThemeRole::Text),
            fb.hover_progress(),
        );
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let on_press = self.on_press.clone();

        KitTooltip::new("Attach file").child(
            fb_liquid.attach(
                rect()
                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                    .child(fb_liquid.lift(Corners::Capsule))
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Attach file")
                    .width(Size::px(32.0))
                    .height(Size::px(32.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .border(border)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| on_press.call(e))
                    .child(paperclip_icon(IconSize::Large, icon_col)),
                Some(fb),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ComposerModelChip {
    agent_id: String,
    model_name: String,
    effort_label: Option<String>,
    text_only: bool,
    expanded: bool,
    max_width: f32,
    on_sized: EventHandler<(f32, f32, f32, f32)>,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ComposerModelChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ComposerModelChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let expanded_bg = theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color();
        let rest_bg = if self.expanded { expanded_bg } else { well_color(&theme) };
        let bg = fb.background(
            rest_bg,
            expanded_bg,
            theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color(),
        );
        let text_col = if self.expanded || fb.is_hovered() {
            theme.color(ThemeRole::Text)
        } else {
            theme.faded(ThemeRole::Text, 0.90)
        };
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let tip = if self.text_only {
            "This model reads text only, not pictures (Pick a model)"
        } else {
            "Pick a model"
        };
        let on_sized = self.on_sized.clone();
        let on_press = self.on_press.clone();

        let effort_reserve = self
            .effort_label
            .as_ref()
            .map_or(0.0, |eff| eff.chars().count() as f32 * 7.0 + 10.0);
        let dot_reserve = if self.text_only { 12.0 } else { 0.0 };
        let model_max_w = (self.max_width - 57.0 - effort_reserve - dot_reserve).max(32.0);

        KitTooltip::new(tip).child(
            fb_liquid.attach(
                rect()
                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                    .child(fb_liquid.lift_in(Corners::Capsule, Gaps::new(0.0, 10.0, 0.0, 7.0)))
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Select model and effort")
                    .height(Size::px(32.0))
                    .max_width(Size::px(self.max_width))
                    .overflow(Overflow::Clip)
                    .padding(Gaps::new(0.0, 10.0, 0.0, 7.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .border(border)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .cursor(CursorIcon::Pointer)
                    .on_sized(move |e: Event<SizedEventData>| {
                        on_sized.call((e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height()));
                    })
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| on_press.call(e))
                    .child(agent_badge_emblem(&self.agent_id, 16.0, 10.5, 999.0, false))
                    .child(
                        RollingText::new(self.model_name.clone())
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .max_width(model_max_w)
                            .color(text_col),
                    )
                    .maybe_child(self.effort_label.as_ref().map(|eff| {
                        RollingText::new(eff.clone())
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted))
                    }))
                    .maybe_child(self.text_only.then(|| {
                        rect()
                            .width(Size::px(6.0))
                            .height(Size::px(6.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(theme.color(ThemeRole::Warning))
                    }))
                    .child(Icon::new("choose").size(IconSize::Small).role(ThemeRole::TextMuted)),
                Some(fb),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ComposerInstructionsButton {
    active: bool,
    active_count: usize,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ComposerInstructionsButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ComposerInstructionsButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        // Green while any instruction is on, like every switch; a plain well while none is.
        let vivid = use_vivid();
        let (bg, icon_colour) = if self.active {
            let on = vivid.on;
            (
                fb.background(
                    on.to_color(),
                    on.with_alpha(0.9).to_color(),
                    on.with_alpha(0.8).to_color(),
                ),
                vivid.ink.to_color(),
            )
        } else {
            (
                fb.background(
                    well_color(&theme),
                    theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color(),
                ),
                theme.color(ThemeRole::Text),
            )
        };
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let tip = if self.active_count > 0 {
            format!("Agent instructions \u{00b7} {} on", self.active_count)
        } else {
            "Agent instructions".to_string()
        };
        let on_press = self.on_press.clone();

        KitTooltip::new(tip.clone()).child(
            fb_liquid.attach(
                rect()
                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                    .child(fb_liquid.lift(Corners::Capsule))
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(tip)
                    .width(Size::px(32.0))
                    .height(Size::px(32.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .border(border)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| on_press.call(e))
                    .child(Icon::new("sparkles").size(IconSize::Regular).color(icon_colour)),
                Some(fb),
            ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ComposerMicButton {
    phase: AgentDictationPhase,
    hold_key_label: String,
    static_snapshot: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ComposerMicButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ComposerMicButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let fb_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let is_connecting = self.phase == AgentDictationPhase::Connecting && !self.static_snapshot;
        let is_listening = self.phase == AgentDictationPhase::Listening && !self.static_snapshot;

        // DC-01: 1.2s breathing opacity while connecting (`zendia-mic-wait`).
        let wait_anim = use_animation_with_dependencies(&is_connecting, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::reverse());
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(1.0, 0.55).duration(motion::MIC_WAIT).ease(Ease::InOut)
        });

        // DC-01: 1.6s expanding accent pulse ring while recording (`zendia-mic-pulse`).
        let pulse_anim = use_animation_with_dependencies(&is_listening, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::restart());
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.0, 1.0).duration(motion::MIC_PULSE).ease(Ease::Out)
        });

        let accent = theme.color(ThemeRole::Accent);
        let on_accent = match theme.scheme {
            ResolvedScheme::Light => Color::WHITE,
            ResolvedScheme::Dark => theme.color(ThemeRole::Ink),
        };

        let (bg, icon_col, tip) = match self.phase {
            AgentDictationPhase::Idle => {
                let hover_bg = theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color();
                let press_bg = theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color();
                let fg = mix_color(theme.color(ThemeRole::TextMuted), accent, fb.hover_progress());
                (
                    fb.background(well_color(&theme), hover_bg, press_bg),
                    fg,
                    format!("Dictate (hold {})", self.hold_key_label),
                )
            }
            AgentDictationPhase::Connecting => {
                let bg = theme.rgba(ThemeRole::Accent).with_alpha(0.24).to_color();
                (bg, accent, "Cancel dictation".to_string())
            }
            AgentDictationPhase::Listening => {
                let hover = mix_color(accent, theme.color(ThemeRole::Text), 0.15);
                let press = mix_color(accent, Color::BLACK, 0.12);
                (
                    fb.background(accent, hover, press),
                    on_accent,
                    "Finish dictation".to_string(),
                )
            }
            AgentDictationPhase::Finishing => {
                let bg = theme.rgba(ThemeRole::Accent).with_alpha(0.36).to_color();
                (bg, accent, "Writing it down\u{2026}".to_string())
            }
        };

        let opacity = if is_connecting {
            wait_anim.get().value().clamp(0.55, 1.0)
        } else {
            1.0
        };
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let on_press = self.on_press.clone();

        // Paint the 0..8px expanding pulse ring around the 32x32 mic button while listening.
        let pulse_ring = is_listening.then(|| {
            let p = pulse_anim.get().value().clamp(0.0, 1.0);
            let spread = 8.0 * p;
            let alpha = ((0.45 * (1.0 - p)) * 255.0).round() as u8;
            let sk_col = SkColor::from_argb(alpha, accent.r(), accent.g(), accent.b());
            let ring_cb = RenderCallback::new(move |ctx| {
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    let cx = ctx.size.width * 0.5;
                    let cy = ctx.size.height * 0.5;
                    let mut paint = Paint::default();
                    paint.set_anti_alias(true);
                    paint.set_style(PaintStyle::Fill);
                    paint.set_color(sk_col);
                    canvas.draw_circle((cx, cy), 16.0 + spread, &paint);
                }
            });
            rect()
                .position(Position::new_absolute().top(-8.0).left(-8.0))
                .width(Size::px(48.0))
                .height(Size::px(48.0))
                .background(Fill::Callback(ring_cb))
        });

        KitTooltip::new(tip.clone()).child(
            rect()
                .width(Size::px(32.0))
                .height(Size::px(32.0))
                .maybe_child(pulse_ring)
                .child(
                    fb_liquid.attach(
                        rect()
                            // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                            .child(fb_liquid.lift(Corners::Capsule))
                            .a11y_id(a11y_id)
                            .a11y_focusable(true)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(tip)
                            .width(Size::px(32.0))
                            .height(Size::px(32.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(bg)
                            .border(border)
                            .opacity(opacity)
                            .center()
                            .cursor(CursorIcon::Pointer)
                            .on_pointer_over(fb.on_pointer_over())
                            .on_pointer_out(fb.on_pointer_out())
                            .on_press(move |e: Event<PressEventData>| on_press.call(e))
                            // Dictation's bars move while it listens (IconGuide.md, section 6: activity).
                            .child(
                                AnimatedIcon::new("dictation")
                                    .size(IconSize::Large)
                                    .color(icon_col)
                                    .active(is_listening),
                            ),
                        Some(fb),
                    ),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ComposerSendButton {
    is_stop: bool,
    is_steering: bool,
    is_dictating: bool,
    send_after_dictation: bool,
    enabled: bool,
    agent_accent: Color,
    static_snapshot: bool,
    on_press: EventHandler<Event<PressEventData>>,
    key: DiffKey,
}

impl KeyExt for ComposerSendButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ComposerSendButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(self.enabled);
        let fb_liquid = use_liquid_press(self.enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let pulse_live = self.is_stop && !self.static_snapshot;
        let stop_pulse = use_animation_with_dependencies(&pulse_live, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::restart());
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(1800))
                .ease(Ease::Out)
        });

        let accent = if self.is_stop {
            self.agent_accent
        } else {
            theme.color(ThemeRole::Accent)
        };
        let on_accent = match theme.scheme {
            ResolvedScheme::Light => Color::WHITE,
            ResolvedScheme::Dark => theme.color(ThemeRole::Ink),
        };

        let (bg, opacity) = if self.enabled {
            let hover = mix_color(accent, theme.color(ThemeRole::Text), 0.15);
            let press = mix_color(accent, Color::BLACK, 0.12);
            (fb.background(accent, hover, press), 1.0)
        } else {
            (theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color(), 0.70)
        };
        let border = focus_ring_border(matches!(focus(), Focus::Keyboard), &theme, Border::new());
        let (tip, shortcut) = if self.is_stop {
            ("Stop", Some("Ctrl+."))
        } else if self.is_steering {
            ("Steer: tell it now, while it works", Some("Enter"))
        } else if self.is_dictating {
            if self.send_after_dictation {
                ("Sends once the dictation is written down", None)
            } else {
                ("Finish dictation and send", Some("Enter"))
            }
        } else {
            ("Send", Some("Enter"))
        };

        let on_press = self.on_press.clone();
        let enabled = self.enabled;
        let stop_square_col = {
            let lum = 0.2126 * accent.r() as f32 + 0.7152 * accent.g() as f32 + 0.0722 * accent.b() as f32;
            if lum > 168.0 {
                theme.color(ThemeRole::Ink)
            } else {
                Color::WHITE
            }
        };
        let _ = on_accent;
        let inner: Element = if self.is_stop {
            rect()
                .width(Size::px(11.0))
                .height(Size::px(11.0))
                .corner_radius(CornerRadius::new_all(2.5))
                .background(stop_square_col)
                .into_element()
        } else {
            Icon::new("arrow-up")
                .size(IconSize::Regular)
                .role(if self.enabled {
                    ThemeRole::TextOnAccent
                } else {
                    ThemeRole::TextMuted
                })
                .into_element()
        };

        // Soft expanding ripple ring around the Stop button while the agent is working.
        let stop_ring = pulse_live.then(|| {
            let p = stop_pulse.get().value().clamp(0.0, 1.0);
            let spread = 7.0 * p;
            let alpha = ((0.38 * (1.0 - p).powi(2)) * 255.0).round() as u8;
            let sk_col = SkColor::from_argb(alpha, accent.r(), accent.g(), accent.b());
            let ring_cb = RenderCallback::new(move |ctx| {
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    let cx = ctx.size.width * 0.5;
                    let cy = ctx.size.height * 0.5;
                    let mut paint = Paint::default();
                    paint.set_anti_alias(true);
                    paint.set_style(PaintStyle::Stroke);
                    paint.set_stroke_width(1.6 * (1.0 - 0.35 * p));
                    paint.set_color(sk_col);
                    canvas.draw_circle((cx, cy), 16.0 + spread, &paint);
                }
            });
            rect()
                .interactive(false)
                .position(Position::new_absolute().top(-8.0).left(-8.0))
                .width(Size::px(48.0))
                .height(Size::px(48.0))
                .background(Fill::Callback(ring_cb))
        });

        KitTooltip::new(tip).maybe_shortcut(shortcut.map(str::to_string)).child(
            rect()
                .width(Size::px(32.0))
                .height(Size::px(32.0))
                .maybe_child(stop_ring)
                .child(
                    fb_liquid.attach(
                        rect()
                            // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                            .child(fb_liquid.lift(Corners::Capsule))
                            .a11y_id(a11y_id)
                            .a11y_enabled(enabled)
                            .a11y_focusable(enabled)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(tip)
                            .width(Size::px(32.0))
                            .height(Size::px(32.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(bg)
                            .border(border)
                            .opacity(opacity)
                            .center()
                            .cursor(if enabled {
                                CursorIcon::Pointer
                            } else {
                                CursorIcon::Default
                            })
                            .on_pointer_over(fb.on_pointer_over())
                            .on_pointer_out(fb.on_pointer_out())
                            .on_press(move |e: Event<PressEventData>| {
                                if enabled {
                                    on_press.call(e);
                                }
                            })
                            .child(inner),
                        Some(fb),
                    ),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Returns whether `e` matches a configured `zendia.dictation.hold-key` token such as `<A-Space>` (`AGK-03`).
pub fn matches_dictation_hold_key(e: &KeyboardEventData, hold_key: &str) -> bool {
    let Ok(expected) = hold_key.trim().parse::<zendia_keymap::KeyStroke>() else {
        return false;
    };
    crate::input::key_stroke_from_event(&e.key, e.code, e.modifiers) == Some(expected)
}

/// Parses clipboard text containing copied file paths or `file://` URIs into [`InstructionAttachment`]s (`AGK-04`).
/// Returns empty if any non-comment line is not an existing regular file so ordinary text pastes stay untouched.
pub fn parse_clipboard_file_attachments(raw: &str) -> Vec<InstructionAttachment> {
    let paths = parse_clipboard_file_paths(raw);
    if paths.is_empty() {
        return Vec::new();
    }
    let (staged, _) = stage_attachment_paths(&[], &paths);
    staged
}

#[cfg(test)]
mod tests {
    use super::step_row_reveal;

    #[test]
    fn step_rows_cascade_in_and_all_finish_with_the_group() {
        assert_eq!(step_row_reveal(0.0, 0), 0.0);
        for index in 0..12 {
            assert_eq!(step_row_reveal(1.0, index), 1.0);
            assert!(step_row_reveal(1.2, index) <= 1.0);
        }
        // Halfway open, earlier rows are further in than later ones.
        assert!(step_row_reveal(0.5, 0) > step_row_reveal(0.5, 3));
        // Rows past the fifth share its timing instead of waiting longer and longer.
        assert_eq!(step_row_reveal(0.5, 5), step_row_reveal(0.5, 40));
    }
}
