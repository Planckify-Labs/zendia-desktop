/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia-specific settings groups: Vim Mode, Agents, and Web Chat.

use crate::ui::agent::agent_logo_element;
use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{DETAIL_TILE_HEIGHT, Plate, detail_color, plate_color, plate_edge};
use crate::ui::kit::{ControlTile, KeyLabel, TILE_RADIUS, focus_ring_border, use_interactive_feedback, use_vivid};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    ServiceStatusBanner, SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsPalette, SettingsToggleRow,
    quiet_note, section_heading, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::settings::tiles::{SettingTile, state_tag, tile_grid, use_page_width};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use crate::ui::vim::MascotPicker;
use crate::ui::webchat::chat_site_logo;
use freya::prelude::*;
use zendia_browser_core::agent::{AGENT_PANEL_ID, AGENTS_PANEL_ID};
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::{SidePanelId, SidePanelLayout, SidePanelSide};
use zendia_browser_core::input_state::{StatuslineShow, VimWindowColour};
use zendia_browser_core::model::{Agent, AgentId, ChatSite, ModelInfo, ServiceId, ServiceStatus};
use zendia_browser_core::modules::service_status_in;
use zendia_browser_core::webchat::WEBCHAT_PANEL_ID;
use zendia_module_api::ui::UiTone;

/// Vim Mode settings group: opt-in vim mode, statusline resting style, and InputServer status.
#[derive(Clone, PartialEq)]
pub struct VimSettingsGroup;

impl Component for VimSettingsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (vim_enabled, statusline, browser_settings, input_status) = {
            let model = core.model().read();
            (
                model.vim_mode_enabled,
                model.statusline.clone(),
                model.settings.clone(),
                service_status_in(&model.services, ServiceId::InputServer),
            )
        };

        let mut leader_draft = use_state(|| browser_settings.vim_leader.clone());
        let mut last_model_leader = use_state(|| browser_settings.vim_leader.clone());
        if *last_model_leader.peek() != browser_settings.vim_leader {
            last_model_leader.set(browser_settings.vim_leader.clone());
            leader_draft.set(browser_settings.vim_leader.clone());
        }
        let mut timeout_draft = use_state(|| browser_settings.vim_timeoutlen.to_string());
        let mut last_model_timeout = use_state(|| browser_settings.vim_timeoutlen);
        if *last_model_timeout.peek() != browser_settings.vim_timeoutlen {
            last_model_timeout.set(browser_settings.vim_timeoutlen);
            timeout_draft.set(browser_settings.vim_timeoutlen.to_string());
        }

        let core_vim = core.clone();
        let core_sl_enabled = core.clone();
        let core_show = core.clone();
        let core_mascot = core.clone();
        let core_colour = core.clone();
        let core_leader = core.clone();
        let core_timeout = core.clone();
        let core_restart = core.clone();
        let input_down = !matches!(input_status, ServiceStatus::Running);
        let user_json_hint = zendia_browser_core::settings::user_keymap_profile_paths()
            .into_iter()
            .next()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "~/.config/zendia/zendia/zendia.json".to_string());

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading(
                "Vim Mode",
                Some("Browse from the keyboard, with modes, hints on links, and a list of keys as you type."),
            ))
            .child(
                ControlTile::switch("keyboard", "Vim mode", vim_enabled)
                    .detail(if vim_enabled {
                        "The keys below work beside the standard shortcuts"
                    } else {
                        "The keyboard works as in any other browser"
                    })
                    .on_press(move |()| {
                        core_vim.invoke_or_log(Command::VimSetEnabled { enabled: !vim_enabled });
                    }),
            )
            .maybe_child(input_down.then(|| ServiceStatusBanner {
                service: ServiceId::InputServer,
                status: input_status.clone(),
                on_restart: EventHandler::new(move |_| {
                    core_restart.invoke_or_log(Command::ServiceRestart {
                        service: ServiceId::InputServer,
                    });
                }),
            }))
            .child(settings_group_section(vec![
                subsection_heading("Mode mascot", Some("It changes shape and colour with each mode.")),
                MascotPicker::new(statusline.mascot, move |mascot| {
                    core_mascot.invoke_or_log(Command::StatuslineSetMascot { mascot });
                })
                .into_element(),
                settings_card(vec![
                    SettingsToggleRow::new("Show it in the corner", statusline.enabled, move |next| {
                        core_sl_enabled.invoke_or_log(Command::StatuslineSetEnabled { enabled: next });
                    })
                    .description("With the keys you have typed so far, while Vim mode is on.")
                    .key("vim-statusline-enabled")
                    .into_element(),
                    SettingsChoiceRow::new(
                        "When you stop typing",
                        statusline.show.as_str(),
                        vec![
                            ("shrink".to_string(), "Shrink".to_string()),
                            ("always".to_string(), "Stay".to_string()),
                            ("never".to_string(), "Hide".to_string()),
                        ],
                        move |val: String| {
                            if let Some(show) = StatuslineShow::parse(&val) {
                                core_show.invoke_or_log(Command::StatuslineSetShow { show });
                            }
                        },
                    )
                    .key("vim-statusline-show")
                    .into_element(),
                ]),
            ]))
            .child(settings_card(vec![
                SettingsChoiceRow::new(
                    "Window colour in Vim mode",
                    statusline.window_colour.as_str(),
                    vec![
                        ("mode".to_string(), "Follows the mode".to_string()),
                        ("space".to_string(), "Keeps the space’s colour".to_string()),
                    ],
                    move |value: String| {
                        if let Some(colour) = VimWindowColour::parse(&value) {
                            core_colour.invoke_or_log(Command::VimSetWindowColour { colour });
                        }
                    },
                )
                .description("The mascot shows the mode either way.")
                .key("vim-window-colour")
                .into_element(),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Keys", None),
                settings_card(vec![
                    settings_text_input_row(
                        "Leader key",
                        "What <leader> stands for, such as <Space> or a comma.",
                        leader_draft,
                        "<Space>",
                        move |val| {
                            core_leader.invoke_or_log(Command::SettingsSet {
                                key: "vim.leader".to_string(),
                                value: val,
                            });
                        },
                    ),
                    settings_text_input_row(
                        "Wait for the next key",
                        "In milliseconds, from 10 to 10000, when keys so far could mean two things.",
                        timeout_draft,
                        "300",
                        move |val| {
                            core_timeout.invoke_or_log(Command::SettingsSet {
                                key: "vim.timeoutlen".to_string(),
                                value: val,
                            });
                        },
                    ),
                    quiet_note(format!("Your own keys: {user_json_hint}")),
                ]),
                settings_card(vec![
                    shortcut_hint_row("Command Palette", "<C-k>"),
                    shortcut_hint_row("Settings", "<C-,>"),
                    shortcut_hint_row("Agent panel", "<C-S-a>"),
                    shortcut_hint_row("Explorer in the sidebar (Vim)", "<C-A-e>"),
                    shortcut_hint_row("Window mode (Vim)", "<C-A-w>"),
                ]),
                quiet_note(if vim_enabled {
                    "Vim's keys are in use, beside the standard shortcuts."
                } else {
                    "The standard shortcuts are in use."
                }),
            ]))
    }
}

fn shortcut_hint_row(title: &str, keys: &str) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .main_align(Alignment::SpaceBetween)
        .cross_align(Alignment::center())
        .child(
            label()
                .text(title.to_string())
                .font_size(13.0)
                .font_weight(FontWeight::MEDIUM)
                .color(theme.color(ThemeRole::Text)),
        )
        .child(KeyLabel::new(keys))
        .into_element()
}

fn settings_text_input_row(
    title: &str,
    description: &str,
    draft: State<String>,
    placeholder: &str,
    on_commit: impl Fn(String) + Clone + 'static,
) -> Element {
    let theme = use_theme();
    let commit_enter = on_commit.clone();
    let commit_btn = on_commit;
    rect()
        .width(Size::fill())
        .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .main_align(Alignment::SpaceBetween)
        .cross_align(Alignment::center())
        .spacing(12.0)
        .child(
            rect()
                .width(Size::flex(1.0))
                .spacing(2.0)
                .child(
                    label()
                        .text(title.to_string())
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(
                    label()
                        .text(description.to_string())
                        .font_size(11.5)
                        .color(detail_color(&theme)),
                ),
        )
        .child(
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .child(
                    WellField::new(draft, placeholder)
                        .width(Size::px(130.0))
                        .on_submit(move |_: String| {
                            let val = draft.peek().trim().to_string();
                            if !val.is_empty() {
                                commit_enter(val);
                            }
                        }),
                )
                .child(SettingsButton::new("Apply", move |_| {
                    let val = draft.peek().trim().to_string();
                    if !val.is_empty() {
                        commit_btn(val);
                    }
                })),
        )
        .into_element()
}

/// Agents settings group: default agent, dock layout/side, automation toggles, instructions link, and AgentServer health.
#[derive(Clone, PartialEq)]
pub struct AgentsSettingsGroup;

impl Component for AgentsSettingsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (
            agents,
            default_agent_id,
            models_by_agent,
            agent_prefs,
            agents_prefs,
            browser_settings,
            instruction_count,
            agent_status,
        ) = {
            let model = core.model().read();
            (
                model.agents.clone(),
                model.default_agent_id.clone(),
                model.models_by_agent.clone(),
                model.panel_prefs(&SidePanelId::new(AGENT_PANEL_ID)),
                model.panel_prefs(&SidePanelId::new(AGENTS_PANEL_ID)),
                model.settings.clone(),
                model.active_instruction_count(),
                service_status_in(&model.services, ServiceId::AgentServer),
            )
        };

        let core_auto_start = core.clone();
        use_side_effect_with_deps(&browser_settings.ai_enabled, move |&enabled| {
            if enabled {
                let status = service_status_in(&core_auto_start.model().peek().services, ServiceId::AgentServer);
                if matches!(status, ServiceStatus::Stopped { .. }) {
                    core_auto_start.invoke_in_background(Command::AgentRefresh);
                }
            }
        });

        let core_restart = core.clone();
        let core_agent_layout = core.clone();
        let core_agent_side = core.clone();
        let core_agents_layout = core.clone();
        let core_captcha_agent = core.clone();
        let core_captcha_model = core.clone();
        let core_dictation = core.clone();
        let core_instr = core.clone();
        let agent_down = !matches!(agent_status, ServiceStatus::Running);
        let width = use_page_width();
        let mut dict_key_draft = use_state(|| browser_settings.dictation_hold_key.clone());
        let mut last_dict_key = use_state(|| browser_settings.dictation_hold_key.clone());
        if *last_dict_key.peek() != browser_settings.dictation_hold_key {
            last_dict_key.set(browser_settings.dictation_hold_key.clone());
            dict_key_draft.set(browser_settings.dictation_hold_key.clone());
        }

        let agent_cards: Vec<Element> = agents
            .iter()
            .map(|agent| {
                let is_default = default_agent_id.as_ref() == Some(&agent.id);
                let sel_core = core.clone();
                let aid = agent.id.clone();
                AgentSelectCard {
                    agent: agent.clone(),
                    selected: is_default,
                    on_select: EventHandler::new(move |_| {
                        sel_core.invoke_or_log(Command::AgentSelect {
                            agent_id: Some(aid.clone()),
                        });
                    }),
                    key: DiffKey::from(&agent.id.0),
                }
                .into_element()
            })
            .collect();

        let captcha_allowed = zendia_browser_core::captcha::captcha_subagent_allowed();
        let captcha_section = captcha_allowed.then(|| {
            let selected_captcha_agent = browser_settings.agent_captcha_agent.trim().to_string();
            let selected_captcha_model = browser_settings.agent_captcha_model.trim().to_string();

            let mut captcha_agent_options: Vec<(String, String)> =
                vec![(String::new(), "Auto (smart fallback)".to_string())];
            for agent in &agents {
                let label = if agent.available {
                    agent.name.clone()
                } else {
                    format!("{} (not installed)", agent.name)
                };
                captcha_agent_options.push((agent.id.0.clone(), label));
            }
            if !selected_captcha_agent.is_empty()
                && !captcha_agent_options.iter().any(|(id, _)| id == &selected_captcha_agent)
            {
                captcha_agent_options.push((
                    selected_captcha_agent.clone(),
                    format!("{selected_captcha_agent} (saved)"),
                ));
            }

            let format_model_label = |m: &ModelInfo, prefix: Option<&str>| -> String {
                let base = match prefix {
                    Some(p) => format!("{p} \u{00b7} {}", m.name),
                    None => m.name.clone(),
                };
                if m.inputs_known && !m.supports_images {
                    format!("{base} (text only)")
                } else {
                    base
                }
            };

            let mut captcha_model_options: Vec<(String, String)> =
                vec![(String::new(), "Auto (fast vision)".to_string())];
            let mut seen_model_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            let model_row_desc: String = if !selected_captcha_agent.is_empty() {
                let chosen_agent = agents.iter().find(|a| a.id.0 == selected_captcha_agent);
                let catalog = models_by_agent
                    .get(&AgentId::new(selected_captcha_agent.clone()))
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for m in catalog {
                    if seen_model_ids.insert(m.id.0.clone()) {
                        captcha_model_options.push((m.id.0.clone(), format_model_label(m, None)));
                    }
                }
                if chosen_agent.is_some_and(|a| !a.available) {
                    format!(
                        "{} is not installed; Zendia will fall back to another installed vision agent.",
                        chosen_agent.map_or(selected_captcha_agent.as_str(), |a| a.name.as_str())
                    )
                } else {
                    "Auto picks a fast vision model for this CLI and falls back automatically if unavailable."
                        .to_string()
                }
            } else {
                // Auto CLI: list default agent's models first, then other installed agents' unique models.
                let mut ordered_agents: Vec<&Agent> = Vec::new();
                if let Some(ref def_id) = default_agent_id
                    && let Some(def) = agents.iter().find(|a| a.available && &a.id == def_id)
                {
                    ordered_agents.push(def);
                }
                for a in &agents {
                    if a.available && !ordered_agents.iter().any(|x| x.id == a.id) {
                        ordered_agents.push(a);
                    }
                }
                let multiple_with_models = ordered_agents
                    .iter()
                    .filter(|a| models_by_agent.get(&a.id).is_some_and(|v| !v.is_empty()))
                    .count()
                    > 1;
                for a in ordered_agents {
                    let prefix = multiple_with_models.then_some(a.name.as_str());
                    if let Some(catalog) = models_by_agent.get(&a.id) {
                        for m in catalog {
                            // Avoid ambiguous cross-CLI generic ids like "auto" when CLI itself is Auto.
                            if multiple_with_models && m.id.0.eq_ignore_ascii_case("auto") {
                                continue;
                            }
                            if seen_model_ids.insert(m.id.0.clone()) {
                                captcha_model_options.push((m.id.0.clone(), format_model_label(m, prefix)));
                            }
                        }
                    }
                }
                "Auto chooses a fast vision-capable model across installed agents (e.g. Haiku, Flash, GPT-5 mini)."
                    .to_string()
            };
            if !selected_captcha_model.is_empty()
                && !captcha_model_options.iter().any(|(id, _)| id == &selected_captcha_model)
            {
                captcha_model_options.push((
                    selected_captcha_model.clone(),
                    format!("{selected_captcha_model} (saved)"),
                ));
            }

            settings_group_section(vec![
                subsection_heading(
                    "Challenge assistant",
                    Some("How the subagent explains active challenges and which model it uses."),
                ),
                tile_grid(
                    width,
                    vec![
                        SettingTile::new("agent.captcha_enabled", "subagent", "Assist with challenges")
                            .detail(
                                "Show cropped challenges and step-by-step controls in chat when an agent pauses on a challenge",
                            )
                            .into_element(),
                        SettingTile::new("agent.captcha_labels", "keyboard", "Label challenges for keys")
                            .detail("Place keyboard jump labels on the challenge before capturing its preview")
                            .into_element(),
                    ],
                ),
                settings_card(vec![
                    SettingsDropdownRow::new(
                        "Browser subagent CLI",
                        selected_captcha_agent,
                        captcha_agent_options,
                        move |val: String| {
                            core_captcha_agent.invoke_or_log(Command::SettingsSet {
                                key: "agent.captcha_agent".to_string(),
                                value: val,
                            });
                        },
                    )
                    .description("Which installed CLI runs challenge guides; Auto picks a fast vision-capable CLI.")
                    .key("agent-captcha-agent")
                    .into_element(),
                    SettingsDropdownRow::new(
                        "Browser subagent model",
                        selected_captcha_model,
                        captcha_model_options,
                        move |val: String| {
                            core_captcha_model.invoke_or_log(Command::SettingsSet {
                                key: "agent.captcha_model".to_string(),
                                value: val,
                            });
                        },
                    )
                    .description(model_row_desc)
                    .key("agent-captcha-model")
                    .into_element(),
                ]),
            ])
        });

        let ai_enabled = browser_settings.ai_enabled;
        let core_ai = core.clone();
        let master_ai_switch = ControlTile::switch("sparkles", "AI features", ai_enabled)
            .detail(if ai_enabled {
                "Agents, Web Chat, Ask menus, and background AgentServer are enabled"
            } else {
                "All built-in AI panels, buttons, Ask menus, and AgentServer are turned off"
            })
            .on_press(move |()| {
                core_ai.invoke_or_log(Command::SettingsSet {
                    key: "ai.enabled".to_string(),
                    value: if ai_enabled { "false" } else { "true" }.to_string(),
                });
            });

        if !ai_enabled {
            return rect()
                .width(Size::fill())
                .spacing(24.0)
                .child(section_heading(
                    "Agents",
                    Some("Turn off all built-in AI panels, toolbar buttons, Ask menus, and background AgentServer."),
                ))
                .child(master_ai_switch)
                .child(quiet_note(
                    "AI features are off. Turn them back on above whenever you want Agents or Web Chat.",
                ));
        }

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading(
                "Agents",
                Some("Who answers by default, where the panels sit, and what agents may do on their own."),
            ))
            .child(master_ai_switch)
            .maybe_child(agent_down.then(|| ServiceStatusBanner {
                service: ServiceId::AgentServer,
                status: agent_status.clone(),
                on_restart: EventHandler::new(move |_| {
                    core_restart.invoke_or_log(Command::ServiceRestart {
                        service: ServiceId::AgentServer,
                    });
                }),
            }))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Default agent",
                    Some("API keys stay in AgentServer and never reach the window."),
                ),
                tile_grid(width, agent_cards),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Where the panels sit", None),
                settings_card(vec![
                    SettingsChoiceRow::new(
                        "Agent panel",
                        panel_layout_str(agent_prefs.layout),
                        vec![
                            ("float".to_string(), "Float".to_string()),
                            ("slide".to_string(), "Slide".to_string()),
                            ("split".to_string(), "Split".to_string()),
                        ],
                        move |val: String| {
                            core_agent_layout.invoke_or_log(Command::PanelSetLayout {
                                panel_id: SidePanelId::new(AGENT_PANEL_ID),
                                layout: parse_layout(&val),
                            });
                        },
                    )
                    .key("agent-panel-layout")
                    .into_element(),
                    SettingsChoiceRow::new(
                        "Agent panel's side",
                        panel_side_str(agent_prefs.side),
                        vec![
                            ("left".to_string(), "Left".to_string()),
                            ("right".to_string(), "Right".to_string()),
                        ],
                        move |val: String| {
                            core_agent_side.invoke_or_log(Command::PanelSetSide {
                                panel_id: SidePanelId::new(AGENT_PANEL_ID),
                                side: parse_side(&val),
                            });
                        },
                    )
                    .key("agent-panel-side")
                    .into_element(),
                    SettingsChoiceRow::new(
                        "List of agents",
                        panel_layout_str(agents_prefs.layout),
                        vec![
                            ("float".to_string(), "Float".to_string()),
                            ("slide".to_string(), "Slide".to_string()),
                            ("split".to_string(), "Split".to_string()),
                        ],
                        move |val: String| {
                            core_agents_layout.invoke_or_log(Command::PanelSetLayout {
                                panel_id: SidePanelId::new(AGENTS_PANEL_ID),
                                layout: parse_layout(&val),
                            });
                        },
                    )
                    .key("agents-panel-layout")
                    .into_element(),
                ]),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Work and dictation", None),
                tile_grid(
                    width,
                    vec![
                        SettingTile::new("agent.steal_focus", "pointer", "Follow the agent's tab")
                            .detail("Off, agents work in their tabs and your own tab stays in front")
                            .into_element(),
                        SettingTile::new("agent.loop_enabled", "activity-log", "Keep at the work list")
                            .detail("An agent goes on until every item on its list is done")
                            .into_element(),
                    ],
                ),
                ControlTile::new(
                    "instructions",
                    "Instructions",
                    match instruction_count {
                        0 => "None active".to_string(),
                        count => format!("{count} active"),
                    },
                )
                .detail("What every agent is told before it starts")
                .on_press(move |()| {
                    core_instr.invoke_or_log(Command::AgentOpenInstructions);
                })
                .into_element(),
                settings_card(vec![settings_text_input_row(
                    "Hold to dictate",
                    "Opens the Agent panel and listens while you hold it, such as <A-Space>.",
                    dict_key_draft,
                    "<A-Space>",
                    move |val| {
                        core_dictation.invoke_or_log(Command::SettingsSet {
                            key: "agent.dictation_hold_key".to_string(),
                            value: val,
                        });
                    },
                )]),
            ]))
            .maybe_child(captcha_section)
    }
}

#[derive(Clone, PartialEq)]
struct AgentSelectCard {
    agent: Agent,
    selected: bool,
    on_select: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for AgentSelectCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AgentSelectCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let feedback_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_select = self.on_select.clone();
        let bg = feedback.background(
            plate_color(&theme, Plate::Rest),
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
        );
        let border = focus_ring_border(
            focus() == Focus::Keyboard,
            &theme,
            if self.selected {
                Border::new()
                    .width(2.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(vivid.on.to_color())
            } else {
                plate_edge(&theme)
            },
        );

        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Fixed(TILE_RADIUS), Gaps::new(12.0, 14.0, 12.0, 12.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Select {} agent", self.agent.name))
                .width(Size::flex(1.0))
                .height(Size::px(DETAIL_TILE_HEIGHT))
                .padding(Gaps::new(12.0, 14.0, 12.0, 12.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .corner_radius(CornerRadius::new_all(TILE_RADIUS))
                .background(bg)
                .border(border)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_select.call(()))
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                        e.stop_propagation();
                    }
                })
                .child(brand_tile(
                    agent_logo_element(&self.agent.id.0, 22.0, false),
                    36.0,
                    theme.scheme,
                ))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(1.0)
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(20.0))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .child(
                                    label()
                                        .width(Size::flex(1.0))
                                        .text(self.agent.name.clone())
                                        .font_size(13.0)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .maybe_child(
                                    self.selected
                                        .then(|| label().text("Default").font_size(12.0).color(detail_color(&theme))),
                                ),
                        )
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.agent.description.clone())
                                .font_size(11.5)
                                .color(detail_color(&theme))
                                .max_lines(2)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Web Chat settings group: dock layout/side, site list, and add-custom-site form.
#[derive(Clone, PartialEq)]
pub struct WebChatSettingsGroup;

impl Component for WebChatSettingsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let mut custom_name = use_state(String::new);
        let mut custom_url = use_state(String::new);

        let (ai_enabled, sites, active_site_id, prefs) = {
            let model = core.model().read();
            (
                model.settings.ai_enabled,
                model.chat_sites.clone(),
                model.active_chat_site_id.clone(),
                model.panel_prefs(&SidePanelId::new(WEBCHAT_PANEL_ID)),
            )
        };

        if !ai_enabled {
            let core_ai = core.clone();
            return rect()
                .width(Size::fill())
                .spacing(24.0)
                .child(section_heading(
                    "Web Chat",
                    Some("Chat websites in a panel beside the page, signed in with your own cookies."),
                ))
                .child(
                    ControlTile::switch("sparkles", "AI features", false)
                        .detail("Turn AI features back on to use Web Chat, Ask menus, and Agents")
                        .on_press(move |()| {
                            core_ai.invoke_or_log(Command::SettingsSet {
                                key: "ai.enabled".to_string(),
                                value: "true".to_string(),
                            });
                        }),
                );
        }

        let core_layout = core.clone();
        let core_side = core.clone();
        let core_add = core.clone();
        let mut add_site = move || {
            let url = custom_url.peek().trim().to_string();
            let name = custom_name.peek().trim().to_string();
            if url.is_empty() {
                return;
            }
            let name = (!name.is_empty()).then_some(name);
            if core_add.invoke_or_log(Command::WebChatAddSite { name, url }) {
                custom_name.set(String::new());
                custom_url.set(String::new());
            }
        };

        let site_rows: Vec<Element> = sites
            .iter()
            .map(|site| {
                let sel_core = core.clone();
                let rem_core = core.clone();
                let sid_sel = site.id.clone();
                let sid_rem = site.id.clone();
                WebChatSiteRow {
                    site: site.clone(),
                    active: active_site_id.as_ref() == Some(&site.id),
                    on_select: EventHandler::new(move |_| {
                        sel_core.invoke_or_log(Command::WebChatSelectSite {
                            site_id: sid_sel.clone(),
                        });
                    }),
                    on_remove: EventHandler::new(move |_| {
                        rem_core.invoke_or_log(Command::WebChatRemoveSite {
                            site_id: sid_rem.clone(),
                        });
                    }),
                    key: DiffKey::from(&site.id.0),
                }
                .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading(
                "Web Chat",
                Some("Chat websites in a panel beside the page, signed in with your own cookies."),
            ))
            .child(settings_group_section(vec![
                subsection_heading("Where the panel sits", None),
                settings_card(vec![
                    SettingsChoiceRow::new(
                        "Panel",
                        panel_layout_str(prefs.layout),
                        vec![
                            ("float".to_string(), "Float".to_string()),
                            ("slide".to_string(), "Slide".to_string()),
                            ("split".to_string(), "Split".to_string()),
                        ],
                        move |val: String| {
                            core_layout.invoke_or_log(Command::PanelSetLayout {
                                panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
                                layout: parse_layout(&val),
                            });
                        },
                    )
                    .key("webchat-layout")
                    .into_element(),
                    SettingsChoiceRow::new(
                        "Side",
                        panel_side_str(prefs.side),
                        vec![
                            ("left".to_string(), "Left".to_string()),
                            ("right".to_string(), "Right".to_string()),
                        ],
                        move |val: String| {
                            core_side.invoke_or_log(Command::PanelSetSide {
                                panel_id: SidePanelId::new(WEBCHAT_PANEL_ID),
                                side: parse_side(&val),
                            });
                        },
                    )
                    .key("webchat-side")
                    .into_element(),
                ]),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Chat sites", None),
                settings_card(site_rows),
                settings_card(vec![
                    subsection_heading("Add a site", None),
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(WellField::new(custom_name, "Name (optional)").width(Size::px(150.0)))
                        .child(WellField::new(custom_url, "https://chat.example.org").on_submit({
                            let mut add = add_site.clone();
                            move |_: String| add()
                        }))
                        .child(
                            SettingsButton::new("Add", move |_| add_site())
                                .icon("add")
                                .primary(true)
                                .key("add-webchat-btn"),
                        )
                        .into_element(),
                ]),
            ]))
    }
}

#[derive(Clone, PartialEq)]
struct WebChatSiteRow {
    site: ChatSite,
    active: bool,
    on_select: EventHandler<()>,
    on_remove: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for WebChatSiteRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for WebChatSiteRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let feedback = use_interactive_feedback(true);
        let on_select = self.on_select.clone();
        let on_remove = self.on_remove.clone();

        rect()
            .width(Size::fill())
            .padding(Gaps::new(7.0, 8.0, 7.0, 8.0))
            .corner_radius(CornerRadius::new_all(13.0))
            .background(feedback.background(Color::TRANSPARENT, palette.row_hover_bg, palette.row_hover_bg))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .spacing(10.0)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(12.0)
                    .child(brand_tile(
                        chat_site_logo(&self.site.id.0, 18.0, BRAND_TILE_INK),
                        30.0,
                        theme.scheme,
                    ))
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(1.0)
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(6.0)
                                    .child(
                                        label()
                                            .text(self.site.name.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .maybe_child(self.active.then(|| state_tag("Current", UiTone::Success)))
                                    .maybe_child(self.site.is_custom.then(|| state_tag("Custom", UiTone::Neutral))),
                            )
                            .child(
                                label()
                                    .text(self.site.url.clone())
                                    .font_size(11.5)
                                    .color(detail_color(&theme))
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
                    .maybe_child(
                        (!self.active)
                            .then(|| SettingsButton::new("Select", move |_| on_select.call(())).key("sel-site")),
                    )
                    .maybe_child(self.site.is_custom.then(|| {
                        SettingsButton::new("Remove", move |_| on_remove.call(()))
                            .danger(true)
                            .key("rm-site")
                    })),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Ink for single-colour brand marks (ChatGPT, Grok, custom sites) drawn on a brand disc.
const BRAND_TILE_INK: Color = Color::from_rgb(0x1f, 0x24, 0x30);

/// A white disc holding a brand logo. The disc stays white in the dark scheme too, like the agent badges, so
/// dark marks (Cursor, ChatGPT, Grok) keep their contrast and brand colours read the same everywhere.
fn brand_tile(logo: Element, size: f32, scheme: ResolvedScheme) -> Element {
    let edge = match scheme {
        ResolvedScheme::Dark => Color::from_argb(0, 0, 0, 0),
        ResolvedScheme::Light => Color::from_argb(26, 0, 0, 0),
    };
    rect()
        .width(Size::px(size))
        .height(Size::px(size))
        .corner_radius(CornerRadius::new_all(size / 2.0))
        .background(Color::WHITE)
        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(edge))
        .center()
        .child(logo)
        .into_element()
}

fn panel_layout_str(layout: SidePanelLayout) -> &'static str {
    match layout {
        SidePanelLayout::Float => "float",
        SidePanelLayout::Slide => "slide",
        SidePanelLayout::Split => "split",
    }
}

fn parse_layout(raw: &str) -> SidePanelLayout {
    match raw {
        "slide" => SidePanelLayout::Slide,
        "split" => SidePanelLayout::Split,
        _ => SidePanelLayout::Float,
    }
}

fn panel_side_str(side: SidePanelSide) -> &'static str {
    match side {
        SidePanelSide::Left => "left",
        SidePanelSide::Right => "right",
    }
}

fn parse_side(raw: &str) -> SidePanelSide {
    match raw {
        "left" => SidePanelSide::Left,
        _ => SidePanelSide::Right,
    }
}
