/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Separated floating Liquid Glass Control Center cards column for Background Tabs.
//!
//! No monolithic sidebar frame: each functional group floats as its own luminous-rim Liquid Glass card over the soft
//! blurred backdrop, separated by crisp air gaps:
//! - One distinct floating Liquid Glass card per Agent run (circular agent disc, live working/attention state, inline
//!   per-group tab search, nested tab pills)
//! - Optional floating `"Clear N finished"` capsule when finished agent runs exist
//! - Separated `My Background Tabs` floating Liquid Glass card with inline tab search and a circular `+` action button

use crate::ui::agent::{OrbPhase, WorkingOrb, agent_logo_element};
use crate::ui::background_tabs::overlay::floating_card_glass;
use crate::ui::background_tabs::state::BackgroundTabsViewState;
use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::core_view::use_core;
use crate::ui::kit::tile::{DiscTone, IconDisc, Plate, plate_color, plate_edge, use_vivid, well_color};
use crate::ui::kit::{
    AnimatedIcon, Icon, IconSize, KitTooltip, SelectionPlate, TextField, focus_ring_border, use_interactive_feedback,
    use_smooth_scroll, use_surface_theme,
};
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, SoftScroll, use_glass_appearance, use_press};
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use std::collections::HashSet;
use zendia_browser_core::agent::AGENT_PANEL_ID;
use zendia_browser_core::background_tabs::{
    BackgroundAgentGroup, BackgroundAgentGroupStatus, BackgroundTabRow, BackgroundTabsViewModel,
};
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::SidePanelId;
use zendia_browser_core::model::TabId;

/// Control Center card corner radius for each separated floating card in the side stack.
const CARD_RADIUS: f32 = 22.0;
/// Air gap separating floating Liquid Glass cards vertically so the blurred backdrop reads between them.
const CARD_GAP: f32 = 10.0;
/// Corner radius for nested tactile tab rows inside a floating glass card (concentric with `CARD_RADIUS`).
const ROW_RADIUS: f32 = 13.0;
/// Height of each nested tactile tab row inside a card.
const ROW_HEIGHT: f32 = 42.0;
/// Height of the inline per-card search well placed between a card's header and its tab rows.
const SEARCH_WELL_HEIGHT: f32 = 30.0;
/// Height of the inline empty-search row inside a card when no tabs match the local query.
const NO_MATCH_HEIGHT: f32 = 34.0;

fn tab_matches_query(row: &BackgroundTabRow, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    row.title.to_lowercase().contains(query_lower)
        || row.host.to_lowercase().contains(query_lower)
        || row.url.to_lowercase().contains(query_lower)
}

/// Vertical column of separated floating Liquid Glass cards managing Agent Tabs and My Background Tabs.
#[derive(Clone, PartialEq)]
pub struct BackgroundTabsRail {
    pub state: BackgroundTabsViewState,
    pub view: BackgroundTabsViewModel,
    pub selected_tab: Option<TabId>,
    pub width: f32,
    pub static_snapshot: bool,
}

impl Component for BackgroundTabsRail {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let scroll_controller = use_scroll_controller(ScrollConfig::default);
        let mut cards_glide = use_smooth_scroll(scroll_controller);
        let state = self.state;
        let collapsed_groups = state.collapsed_groups.read().clone();

        // Scrollable stack of separated floating Liquid Glass cards wrapped in `SoftScroll` (Skia `clip_shader`
        // alpha-mask feathering with zero `save_layer`, preserving live Liquid Glass refraction while dissolving
        // top/bottom overflow identically to the main tab bar).
        let mut cards_stack = rect()
            .width(Size::fill())
            .padding(Gaps::new(0.0, 0.0, 6.0, 0.0))
            .spacing(CARD_GAP)
            .on_wheel(move |e: Event<WheelEventData>| cards_glide.wheel(&e));

        for group in &self.view.agent_groups {
            cards_stack = cards_stack.child(AgentGroupGlassCard {
                group: group.clone(),
                collapsed: collapsed_groups.contains(&group.conversation_id.0),
                selected_tab: self.selected_tab,
                state,
                static_snapshot: self.static_snapshot,
                key: DiffKey::from(&format!("bg-agent-card-{}", group.conversation_id.0)),
            });
        }

        let finished_count = self.view.finished_agent_tab_count;
        if finished_count > 0 {
            let core_clear = core.clone();
            cards_stack = cards_stack.child(ClearFinishedGlassPill {
                count: finished_count,
                on_press: EventHandler::new(move |_| {
                    core_clear.invoke_or_log(Command::BackgroundTabsCloseFinishedAgents);
                }),
                key: DiffKey::from(&"bg-clear-finished-pill"),
            });
        }

        cards_stack = cards_stack.child(UserTabsGlassCard {
            tabs: self.view.user_tabs.clone(),
            selected_tab: self.selected_tab,
            state,
            static_snapshot: self.static_snapshot,
            key: DiffKey::from(&"bg-user-tabs-card"),
        });

        rect()
            .width(Size::px(self.width))
            .height(Size::fill())
            .child(SoftScroll {
                controller: scroll_controller,
                inside: ScrollView::new_controlled(scroll_controller)
                    .width(Size::fill())
                    .height(Size::fill())
                    .show_scrollbar(false)
                    .child(cards_stack)
                    .into_element(),
            })
    }
}

/// One separated floating Liquid Glass card per Agent conversation/run (Control Center widget style).
#[derive(Clone, PartialEq)]
struct AgentGroupGlassCard {
    group: BackgroundAgentGroup,
    collapsed: bool,
    selected_tab: Option<TabId>,
    state: BackgroundTabsViewState,
    static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for AgentGroupGlassCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AgentGroupGlassCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let header_feedback = use_interactive_feedback(true);
        let header_hovered = header_feedback.is_hovered();
        let search_query = use_state(String::new);
        let search_a11y_id = use_hook(AccessibilityId::new_unique);

        let conv_id = self.group.conversation_id;
        let state = self.state;
        let tab_count = self.group.tabs.len();
        let (r, g, b) = self.group.agent_accent_rgb;
        let agent_color = Color::from_rgb(r, g, b);

        let query_lower = search_query.read().trim().to_lowercase();
        let visible_tabs: Vec<&BackgroundTabRow> = self
            .group
            .tabs
            .iter()
            .filter(|row| tab_matches_query(row, &query_lower))
            .collect();
        let first_match = visible_tabs.first().map(|r| r.tab_id);

        // Smooth velocity-preserving spring height for collapsing/expanding the card, arriving agent tabs, and live
        // per-card search filtering.
        let rows_h = if !visible_tabs.is_empty() {
            visible_tabs.len() as f32 * ROW_HEIGHT + (visible_tabs.len() - 1) as f32 * 4.0
        } else if tab_count > 0 {
            NO_MATCH_HEIGHT
        } else {
            0.0
        };
        let full_reveal_h = if tab_count > 0 {
            6.0 + SEARCH_WELL_HEIGHT + 6.0 + rows_h
        } else {
            0.0
        };
        let target_h = if self.collapsed { 0.0 } else { full_reveal_h };
        let instant = self.static_snapshot || reduce_motion;
        let height_spec = if self.collapsed {
            SpringSpec::new(0.28, 0.0)
        } else {
            SpringSpec::new(0.36, 0.08)
        }
        .motion(reduce_motion);
        let mut height_spring = use_spring_spec(target_h, height_spec);
        height_spring.spec(height_spec);
        if (height_spring.peek().target - target_h).abs() > 0.1
            || (instant && (height_spring.peek().value - target_h).abs() > 0.1)
        {
            height_spring.set(target_h, instant, None);
        }
        let animated_h = if instant {
            target_h
        } else {
            height_spring.value().max(0.0)
        };
        let expand_ratio = if full_reveal_h > 0.5 {
            (animated_h / full_reveal_h).clamp(0.0, 1.0)
        } else if self.collapsed {
            0.0
        } else {
            1.0
        };

        let chevron_target = if self.collapsed { 0.0 } else { 1.0 };
        let mut chevron_spring = use_spring_spec(chevron_target, height_spec);
        chevron_spring.spec(height_spec);
        if (chevron_spring.peek().target - chevron_target).abs() > 0.001
            || (instant && (chevron_spring.peek().value - chevron_target).abs() > 0.001)
        {
            chevron_spring.set(chevron_target, instant, None);
        }
        let chevron_t = if instant {
            chevron_target
        } else {
            chevron_spring.value().clamp(0.0, 1.0)
        };

        let is_working = self.group.status == BackgroundAgentGroupStatus::Working;
        let needs_you = self.group.status == BackgroundAgentGroupStatus::NeedsYou;
        let is_stopped = self.group.status == BackgroundAgentGroupStatus::Stopped;

        // Control Center-style 36px circular agent emblem disc.
        let disc_bg = if needs_you {
            let warn = vivid.busy;
            Color::from_argb(56, warn.r, warn.g, warn.b)
        } else if is_working {
            Color::from_argb(56, r, g, b)
        } else {
            well_color(&theme)
        };
        let disc_border = if needs_you {
            let warn = vivid.busy;
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(Color::from_argb(190, warn.r, warn.g, warn.b))
        } else if is_working {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(Color::from_argb(175, r, g, b))
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        let status_color = match self.group.status {
            BackgroundAgentGroupStatus::NeedsYou => theme.color(ThemeRole::Warning),
            BackgroundAgentGroupStatus::Working => agent_color,
            _ => theme.color(ThemeRole::TextMuted),
        };
        let status_text = match self.group.status {
            BackgroundAgentGroupStatus::NeedsYou => "Needs you".to_string(),
            BackgroundAgentGroupStatus::Working => format!("Working · {tab_count}"),
            BackgroundAgentGroupStatus::Finished => format!("Done · {tab_count}"),
            BackgroundAgentGroupStatus::Idle => format!("{tab_count} tab{}", if tab_count == 1 { "" } else { "s" }),
            BackgroundAgentGroupStatus::Stopped => format!("Ended · {tab_count}"),
        };

        let core_chat = core.clone();
        let core_close = core.clone();
        let can_open_chat = self.group.conversation_exists;

        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
            .corner_radius(CornerRadius::new_all(14.0))
            .background(header_feedback.background(
                Color::TRANSPARENT,
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
            ))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(9.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(header_feedback.on_pointer_over())
            .on_pointer_out(header_feedback.on_pointer_out())
            .on_pointer_down(header_feedback.on_pointer_down())
            .on_global_pointer_up(header_feedback.on_pointer_up())
            .on_press(move |_| state.toggle_group(conv_id.0))
            .child(
                rect()
                    .width(Size::px(36.0))
                    .height(Size::px(36.0))
                    .corner_radius(CornerRadius::new_all(18.0))
                    .background(disc_bg)
                    .border(disc_border)
                    .center()
                    .child(agent_logo_element(&self.group.agent_id.0, 18.0, is_stopped))
                    .maybe_child((is_working && !self.static_snapshot).then(|| {
                        rect()
                            .position(Position::new_absolute().right(-1.0).bottom(-1.0))
                            .width(Size::px(14.0))
                            .height(Size::px(14.0))
                            .corner_radius(CornerRadius::new_all(7.0))
                            .background(Color::from_argb(220, 16, 18, 24))
                            .center()
                            .child(WorkingOrb::new(OrbPhase::Thinking, agent_color).size(10.0))
                    }))
                    .maybe_child(needs_you.then(|| {
                        rect()
                            .position(Position::new_absolute().right(-1.0).bottom(-1.0))
                            .width(Size::px(14.0))
                            .height(Size::px(14.0))
                            .corner_radius(CornerRadius::new_all(7.0))
                            .background(vivid.busy.to_color())
                            .center()
                            .child(
                                Icon::new("warning")
                                    .size(IconSize::fit(10.0))
                                    .color(vivid.ink.to_color()),
                            )
                    })),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.5)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .text(self.group.agent_name.clone())
                                    .font_size(12.5)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(theme.color(ThemeRole::Text))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis),
                            )
                            .maybe_child((!header_hovered).then(|| {
                                label()
                                    .text(status_text)
                                    .font_size(10.5)
                                    .font_weight(if needs_you || is_working {
                                        FontWeight::SEMI_BOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .color(status_color)
                                    .max_lines(1)
                            })),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.group.run_title.clone())
                            .font_size(11.0)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
            .maybe_child(header_hovered.then(|| {
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .maybe_child(can_open_chat.then(|| MiniCircleIconButton {
                        icon: "chat",
                        tooltip: "Open agent chat",
                        danger: false,
                        on_press: EventHandler::new(move |_| {
                            core_chat.invoke_or_log(Command::AgentSwitchConversation {
                                conversation_id: conv_id,
                            });
                            core_chat.invoke_or_log(Command::PanelOpen {
                                panel_id: SidePanelId::new(AGENT_PANEL_ID),
                                focus: true,
                            });
                            state.close();
                        }),
                        key: DiffKey::from(&format!("bg-grp-chat-{}", conv_id.0)),
                    }))
                    .child(MiniCircleIconButton {
                        icon: "close",
                        tooltip: "Close this run's background tabs",
                        danger: true,
                        on_press: EventHandler::new(move |_| {
                            core_close.invoke_or_log(Command::BackgroundTabsCloseAgentRun {
                                conversation_id: conv_id,
                            });
                        }),
                        key: DiffKey::from(&format!("bg-grp-close-{}", conv_id.0)),
                    })
            }))
            .maybe_child((!header_hovered && tab_count > 0).then(|| {
                rect()
                    .width(Size::px(14.0))
                    .height(Size::px(14.0))
                    .center()
                    .rotate(chevron_t * 90.0)
                    .child(
                        Icon::new("chevron-right")
                            .size(IconSize::Small)
                            .role(ThemeRole::TextMuted),
                    )
            }));

        let mut body = rect()
            .width(Size::fill())
            .padding(Gaps::new(9.0, 9.0, 9.0, 9.0))
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .child(header);

        if animated_h > 0.5 && full_reveal_h > 0.0 {
            let rows_section: Element = if !visible_tabs.is_empty() {
                let selected_target = visible_tabs
                    .iter()
                    .position(|r| self.selected_tab == Some(r.tab_id))
                    .map(|idx| (idx as f32 * (ROW_HEIGHT + 4.0), ROW_HEIGHT));
                let mut rows = rect().width(Size::fill()).spacing(4.0);
                for row in &visible_tabs {
                    rows = rows.child(CardTabRow {
                        row: (*row).clone(),
                        selected: self.selected_tab == Some(row.tab_id),
                        agent_accent: Some(agent_color),
                        state,
                        static_snapshot: self.static_snapshot,
                        key: DiffKey::from(&format!("bg-agent-tab-{}", row.tab_id.0)),
                    });
                }
                rect()
                    .width(Size::fill())
                    .child(
                        SelectionPlate::new(selected_target, plate_color(&theme, Plate::Open))
                            .corner_radius(ROW_RADIUS),
                    )
                    .child(rows)
                    .into_element()
            } else {
                let mut clear_q = search_query;
                rect()
                    .width(Size::fill())
                    .height(Size::px(NO_MATCH_HEIGHT))
                    .padding(Gaps::new(0.0, 6.0, 0.0, 10.0))
                    .corner_radius(CornerRadius::new_all(ROW_RADIUS))
                    .background(plate_color(&theme, Plate::Rest))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text("No matching tabs")
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(CardInlinePillButton {
                        label: "Clear".to_string(),
                        icon: None,
                        tooltip: "Clear search",
                        on_press: EventHandler::new(move |_| clear_q.set(String::new())),
                        key: DiffKey::from(&format!("bg-agent-clear-{}", conv_id.0)),
                    })
                    .into_element()
            };

            let mut inner_rows = rect()
                .width(Size::fill())
                .padding(Gaps::new(6.0, 0.0, 0.0, 0.0))
                .spacing(6.0)
                .child(CardSearchWell {
                    query: search_query,
                    a11y_id: search_a11y_id,
                    first_match,
                    state,
                    key: DiffKey::from(&format!("bg-agent-search-{}", conv_id.0)),
                })
                .child(rows_section);
            if expand_ratio < 0.999 && self.collapsed {
                inner_rows = inner_rows.offset_y(-8.0 * (1.0 - expand_ratio)).opacity(expand_ratio);
            } else if expand_ratio < 0.999 && animated_h < SEARCH_WELL_HEIGHT + 12.0 {
                inner_rows = inner_rows.offset_y(-8.0 * (1.0 - expand_ratio)).opacity(expand_ratio);
            }
            let is_animating_h = self.collapsed || (animated_h - full_reveal_h).abs() > 0.5;
            let mut reveal_box = rect().width(Size::fill()).child(inner_rows);
            if is_animating_h {
                reveal_box = reveal_box.height(Size::px(animated_h)).overflow(Overflow::Clip);
            }
            body = body.child(reveal_box);
        }

        floating_card_glass(Corners::Fixed(CARD_RADIUS))
            .width(Size::fill())
            .child(body)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Separated floating Liquid Glass card for user-created / demoted `My Background Tabs` with inline tab search and
/// a Control Center-style circular `+` creation button.
#[derive(Clone, PartialEq)]
struct UserTabsGlassCard {
    tabs: Vec<BackgroundTabRow>,
    selected_tab: Option<TabId>,
    state: BackgroundTabsViewState,
    static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for UserTabsGlassCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for UserTabsGlassCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let search_query = use_state(String::new);
        let search_a11y_id = use_hook(AccessibilityId::new_unique);
        let state = self.state;
        let core_new = core.clone();

        let query_lower = search_query.read().trim().to_lowercase();
        let visible_tabs: Vec<&BackgroundTabRow> = self
            .tabs
            .iter()
            .filter(|row| tab_matches_query(row, &query_lower))
            .collect();
        let first_match = visible_tabs.first().map(|r| r.tab_id);

        let target_rows_h = if self.tabs.is_empty() {
            0.0
        } else if !visible_tabs.is_empty() {
            visible_tabs.len() as f32 * ROW_HEIGHT + (visible_tabs.len() - 1) as f32 * 4.0
        } else {
            NO_MATCH_HEIGHT
        };
        let instant = self.static_snapshot || reduce_motion;
        let rows_spec = SpringSpec::new(0.32, 0.0).motion(reduce_motion);
        let mut rows_height_spring = use_spring_spec(target_rows_h, rows_spec);
        rows_height_spring.spec(rows_spec);
        if (rows_height_spring.peek().target - target_rows_h).abs() > 0.1
            || (instant && (rows_height_spring.peek().value - target_rows_h).abs() > 0.1)
        {
            rows_height_spring.set(target_rows_h, instant, None);
        }
        let animated_rows_h = if instant {
            target_rows_h
        } else {
            rows_height_spring.value().max(0.0)
        };

        let any_user_selected = self
            .selected_tab
            .is_some_and(|sel| self.tabs.iter().any(|row| row.tab_id == sel));
        let playing_count = self.tabs.iter().filter(|r| r.is_audible && !r.is_muted).count();
        let sleeping_count = self.tabs.iter().filter(|r| r.is_unloaded).count();
        let pinned_count = self.tabs.iter().filter(|r| r.is_pinned).count();
        let subtitle = if self.tabs.is_empty() {
            "Off your main sidebar".to_string()
        } else {
            let mut parts = vec![format!(
                "{} tab{}",
                self.tabs.len(),
                if self.tabs.len() == 1 { "" } else { "s" }
            )];
            if playing_count > 0 {
                parts.push(format!("{playing_count} playing"));
            } else if sleeping_count > 0 {
                parts.push(format!("{sleeping_count} sleeping"));
            }
            if pinned_count > 0 {
                parts.push(format!("{pinned_count} pinned"));
            }
            parts.join(" · ")
        };

        let header = rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(9.0)
            .child(
                IconDisc::new("background-tabs")
                    .size(36.0)
                    .icon_size(IconSize::Regular)
                    .tone(if any_user_selected { DiscTone::On } else { DiscTone::Off }),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.5)
                    .child(
                        label()
                            .width(Size::fill())
                            .text("My Background Tabs")
                            .font_size(12.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1),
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
            )
            .child(AddCircleButton {
                on_press: EventHandler::new(move |_| {
                    core_new.invoke_or_log(Command::BackgroundTabNew {
                        url: None,
                        open_ui: true,
                    });
                    state.focus_empty_input();
                }),
                key: DiffKey::from(&"bg-user-add-circle"),
            });

        let mut body = rect()
            .width(Size::fill())
            .padding(Gaps::new(9.0, 9.0, 9.0, 9.0))
            .spacing(6.0)
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .child(header);

        if self.tabs.is_empty() {
            body = body.child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .corner_radius(CornerRadius::new_all(ROW_RADIUS))
                    .background(plate_color(&theme, Plate::Rest))
                    .child(
                        label()
                            .width(Size::fill())
                            .text("Flushed when the window closes unless pinned.")
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    ),
            );
        } else {
            body = body.child(CardSearchWell {
                query: search_query,
                a11y_id: search_a11y_id,
                first_match,
                state,
                key: DiffKey::from(&"bg-user-search"),
            });

            let rows_inner: Element = if !visible_tabs.is_empty() {
                let selected_target = visible_tabs
                    .iter()
                    .position(|r| self.selected_tab == Some(r.tab_id))
                    .map(|idx| (idx as f32 * (ROW_HEIGHT + 4.0), ROW_HEIGHT));
                let mut rows = rect().width(Size::fill()).spacing(4.0);
                for row in &visible_tabs {
                    rows = rows.child(CardTabRow {
                        row: (*row).clone(),
                        selected: self.selected_tab == Some(row.tab_id),
                        agent_accent: None,
                        state,
                        static_snapshot: self.static_snapshot,
                        key: DiffKey::from(&format!("bg-user-tab-{}", row.tab_id.0)),
                    });
                }
                rect()
                    .width(Size::fill())
                    .child(
                        SelectionPlate::new(selected_target, plate_color(&theme, Plate::Open))
                            .corner_radius(ROW_RADIUS),
                    )
                    .child(rows)
                    .into_element()
            } else {
                let mut clear_q = search_query;
                rect()
                    .width(Size::fill())
                    .height(Size::px(NO_MATCH_HEIGHT))
                    .padding(Gaps::new(0.0, 6.0, 0.0, 10.0))
                    .corner_radius(CornerRadius::new_all(ROW_RADIUS))
                    .background(plate_color(&theme, Plate::Rest))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text("No matching tabs")
                            .font_size(11.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
                    .child(CardInlinePillButton {
                        label: "Clear".to_string(),
                        icon: None,
                        tooltip: "Clear search",
                        on_press: EventHandler::new(move |_| clear_q.set(String::new())),
                        key: DiffKey::from(&"bg-user-clear"),
                    })
                    .into_element()
            };

            let is_animating_h = (animated_rows_h - target_rows_h).abs() > 0.5;
            let mut rows_slot = rect().width(Size::fill()).child(rows_inner);
            if is_animating_h {
                rows_slot = rows_slot.height(Size::px(animated_rows_h)).overflow(Overflow::Clip);
            }
            body = body.child(rows_slot);
        }

        floating_card_glass(Corners::Fixed(CARD_RADIUS))
            .width(Size::fill())
            .child(body)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Compact inline per-card tab search field nested between a card's header and its tab rows.
#[derive(Clone, PartialEq)]
struct CardSearchWell {
    query: State<String>,
    a11y_id: AccessibilityId,
    first_match: Option<TabId>,
    state: BackgroundTabsViewState,
    key: DiffKey,
}

impl KeyExt for CardSearchWell {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CardSearchWell {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let focus = use_focus(self.a11y_id);
        let focused = focus().is_focused();
        let has_query = !self.query.read().trim().is_empty();
        let state = self.state;
        let a11y_id = self.a11y_id;
        let first_match = self.first_match;
        let mut clear_esc = self.query;
        let mut clear_btn = self.query;

        rect()
            .width(Size::fill())
            .height(Size::px(SEARCH_WELL_HEIGHT))
            .padding(Gaps::new(0.0, 4.0, 0.0, 9.0))
            .corner_radius(CornerRadius::new_all(SEARCH_WELL_HEIGHT * 0.5))
            .background(well_color(&theme))
            .border(focus_ring_border(
                focused,
                &theme,
                Border::new().width(0.0).fill(Color::TRANSPARENT),
            ))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(7.0)
            .child(Icon::new("search").size(IconSize::Small).role(ThemeRole::TextMuted))
            .child(
                rect().width(Size::flex(1.0)).font_size(12.0).child(
                    TextField::new(self.query)
                        .a11y_id(a11y_id)
                        .placeholder("Search tabs...")
                        .width(Size::fill())
                        .padding(Gaps::new(3.0, 2.0, 3.0, 2.0))
                        .color(theme.color(ThemeRole::Text))
                        .placeholder_color(theme.color(ThemeRole::TextMuted))
                        .on_submit(move |_| {
                            if let Some(tid) = first_match {
                                state.select(Some(tid));
                            }
                            a11y_id.request_unfocus();
                            state.overlay_a11y_id.request_focus();
                        })
                        .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                            let accel =
                                e.modifiers.contains(Modifiers::CONTROL) || e.modifiers.contains(Modifiers::META);
                            let shift = e.modifiers.contains(Modifiers::SHIFT);
                            if accel && shift && e.code == Code::KeyB {
                                return false;
                            }
                            match &e.key {
                                Key::Named(NamedKey::Tab) => false,
                                Key::Named(NamedKey::Escape) => {
                                    e.stop_propagation();
                                    e.prevent_default();
                                    if !clear_esc.peek().is_empty() {
                                        clear_esc.set(String::new());
                                    }
                                    a11y_id.request_unfocus();
                                    state.overlay_a11y_id.request_focus();
                                    false
                                }
                                _ => {
                                    e.stop_propagation();
                                    e.prevent_default();
                                    true
                                }
                            }
                        }),
                ),
            )
            .maybe_child(has_query.then(|| MiniCircleIconButton {
                icon: "close",
                tooltip: "Clear search",
                danger: false,
                on_press: EventHandler::new(move |_| clear_btn.set(String::new())),
                key: DiffKey::from(&"bg-card-search-clear"),
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Tactile nested tab pill row inside a floating Agent or My Background Tabs card.
#[derive(Clone, PartialEq)]
struct CardTabRow {
    row: BackgroundTabRow,
    selected: bool,
    agent_accent: Option<Color>,
    state: BackgroundTabsViewState,
    static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for CardTabRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CardTabRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let hovered = feedback.is_hovered();
        let tab_id = self.row.tab_id;
        let state = self.state;
        let drop_hovered = drag_ctx
            .as_ref()
            .is_some_and(|dnd| dnd.hovered_tab_load() == Some(tab_id));

        let registered_id = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(tab_id)));
        if registered_id.get() != tab_id {
            if let Some(ref dnd) = drag_ctx {
                dnd.unregister_background_tab_row(registered_id.get());
            }
            registered_id.set(tab_id);
        }
        use_drop({
            let drag_ctx = drag_ctx.clone();
            let registered_id = std::rc::Rc::clone(&registered_id);
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.unregister_background_tab_row(registered_id.get());
                }
            }
        });
        let on_row_sized = {
            let drag_ctx = drag_ctx.clone();
            move |e: Event<SizedEventData>| {
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_background_tab_row(tab_id, crate::ui::dnd::RectBounds::from_area(e.area));
                }
            }
        };

        let bg = if self.selected {
            Color::TRANSPARENT
        } else {
            feedback.background(
                plate_color(&theme, Plate::Rest),
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
            )
        };
        let border = if drop_hovered {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::Accent))
        } else if self.selected {
            plate_edge(&theme)
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        let title_color = if self.row.is_unloaded {
            theme.color(ThemeRole::TextMuted)
        } else {
            theme.color(ThemeRole::Text)
        };

        let core_mute = core.clone();
        let core_pin = core.clone();
        let core_promote = core.clone();
        let core_close = core.clone();
        let is_playing = self.row.is_audible && !self.row.is_muted;

        rect()
            .width(Size::fill())
            .height(Size::px(ROW_HEIGHT))
            .padding(Gaps::new(0.0, 7.0, 0.0, 8.0))
            .corner_radius(CornerRadius::new_all(ROW_RADIUS))
            .background(bg)
            .border(border)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .cursor(CursorIcon::Pointer)
            .on_sized(on_row_sized)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |_| state.select(Some(tab_id)))
            .child(
                TabFavicon::new(self.row.favicon_image.clone(), self.row.favicon.clone())
                    .tile(22.0, 13.0, 11.0)
                    .faded(self.row.is_unloaded),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(0.5)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.row.title.clone())
                            .font_size(12.0)
                            .font_weight(if self.selected {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .color(title_color)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.row.host.clone())
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
            .maybe_child((!hovered && self.row.is_driving).then(|| {
                let dot_color = self.agent_accent.unwrap_or_else(|| theme.color(ThemeRole::Accent));
                KitTooltip::new("Agent is working on this tab").child(
                    rect()
                        .width(Size::px(8.0))
                        .height(Size::px(8.0))
                        .corner_radius(CornerRadius::new_all(4.0))
                        .background(dot_color),
                )
            }))
            .maybe_child((!hovered && self.row.needs_attention).then(|| {
                KitTooltip::new("Needs your attention").child(
                    rect()
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(11.0))
                        .background(vivid.busy.to_color())
                        .center()
                        .child(Icon::new("warning").size(IconSize::Small).color(vivid.ink.to_color())),
                )
            }))
            .maybe_child((!hovered && self.row.is_pinned).then(|| {
                KitTooltip::new("Pinned · Kept when window closes").child(
                    rect()
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(11.0))
                        .background(vivid.on.to_color())
                        .center()
                        .child(Icon::new("pin").size(IconSize::Small).color(vivid.ink.to_color())),
                )
            }))
            .maybe_child((!hovered && (self.row.is_audible || self.row.is_muted)).then(|| {
                let muted = self.row.is_muted;
                let audio_bg = if is_playing {
                    vivid.on.to_color()
                } else {
                    well_color(&theme)
                };
                let audio_fg = if is_playing {
                    vivid.ink.to_color()
                } else {
                    theme.color(ThemeRole::TextMuted)
                };
                KitTooltip::new(if muted { "Unmute tab" } else { "Mute tab" }).child(
                    rect()
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(11.0))
                        .background(audio_bg)
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            core_mute.invoke_or_log(Command::TabToggleMute { tab_id: Some(tab_id) });
                        })
                        .child(
                            AnimatedIcon::new(if muted { "sound-off" } else { "sound" })
                                .size(IconSize::Small)
                                .color(audio_fg)
                                .active(is_playing && !self.static_snapshot),
                        ),
                )
            }))
            .maybe_child((!hovered && self.row.is_unloaded).then(|| {
                KitTooltip::new("Sleeping to save memory").child(
                    rect()
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(11.0))
                        .background(well_color(&theme))
                        .center()
                        .child(
                            Icon::new("sleeping-tab")
                                .size(IconSize::Small)
                                .role(ThemeRole::TextMuted),
                        ),
                )
            }))
            .maybe_child(hovered.then(|| {
                let pinned = self.row.is_pinned;
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(3.0)
                    .child(MiniCircleIconButton {
                        icon: if pinned { "unpin" } else { "pin" },
                        tooltip: if pinned {
                            "Unpin (flush on window close)"
                        } else {
                            "Pin to keep when window closes"
                        },
                        danger: false,
                        on_press: EventHandler::new(move |_| {
                            core_pin.invoke_or_log(Command::BackgroundTabTogglePin { tab_id });
                        }),
                        key: DiffKey::from(&format!("bg-row-pin-{}", tab_id.0)),
                    })
                    .child(MiniCircleIconButton {
                        icon: "pop-out",
                        tooltip: "Move to Main Tabs",
                        danger: false,
                        on_press: EventHandler::new(move |_| {
                            core_promote.invoke_or_log(Command::BackgroundTabPromote { tab_id });
                        }),
                        key: DiffKey::from(&format!("bg-row-prom-{}", tab_id.0)),
                    })
                    .child(MiniCircleIconButton {
                        icon: "close",
                        tooltip: "Close background tab",
                        danger: true,
                        on_press: EventHandler::new(move |_| {
                            core_close.invoke_or_log(Command::BackgroundTabClose { tab_id });
                        }),
                        key: DiffKey::from(&format!("bg-row-close-{}", tab_id.0)),
                    })
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Control Center-style circular `+` button in the `My Background Tabs` card header.
#[derive(Clone, PartialEq)]
struct AddCircleButton {
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for AddCircleButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AddCircleButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let hovered = feedback.is_hovered();
        let on_press = self.on_press.clone();

        let (bg, fg) = if hovered {
            (vivid.on.to_color(), vivid.ink.to_color())
        } else {
            (plate_color(&theme, Plate::Open), theme.color(ThemeRole::Text))
        };

        let btn = rect()
            .width(Size::px(30.0))
            .height(Size::px(30.0))
            .corner_radius(CornerRadius::new_all(15.0))
            .background(bg)
            .border(plate_edge(&theme))
            .center()
            .scale((feedback.scale(), feedback.scale()))
            .cursor(CursorIcon::Pointer)
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(Icon::new("add").size(IconSize::Regular).color(fg));

        KitTooltip::new("New background tab (Ctrl+T)").child(btn).into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Separated floating Liquid Glass pill to clear all finished agent background tabs in one click.
#[derive(Clone, PartialEq)]
struct ClearFinishedGlassPill {
    count: usize,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for ClearFinishedGlassPill {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ClearFinishedGlassPill {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let feedback = use_interactive_feedback(true);
        let press = use_press(true, false);
        let on_press = self.on_press.clone();

        let bg = feedback.background(
            Color::TRANSPARENT,
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
        );

        let inner = rect()
            .width(Size::fill())
            .height(Size::px(34.0))
            .padding(Gaps::new(0.0, 12.0, 0.0, 10.0))
            .corner_radius(CornerRadius::new_all(17.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(6.0)
            .child(Icon::new("close").size(IconSize::Small).role(ThemeRole::TextMuted))
            .child(
                label()
                    .text(format!(
                        "Clear {} finished agent tab{}",
                        self.count,
                        if self.count == 1 { "" } else { "s" }
                    ))
                    .font_size(11.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::Text))
                    .max_lines(1),
            );

        let mut pressed_down = feedback.pressed;
        let mut pressed_up = feedback.pressed;

        rect()
            .width(Size::fill())
            .height(Size::px(34.0))
            .corner_radius(CornerRadius::new_all(17.0))
            .cursor(CursorIcon::Pointer)
            .on_sized(move |e: Event<SizedEventData>| {
                press.note_size((e.area.width(), e.area.height()));
            })
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(move |e: Event<PointerEventData>| {
                pressed_down.set_if_modified(true);
                let global = e.global_location();
                let local = e.element_location();
                press.begin((global.x as f32, global.y as f32), (local.x as f32, local.y as f32));
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                let global = e.global_location();
                press.follow((global.x as f32, global.y as f32));
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| {
                pressed_up.set_if_modified(false);
                press.release();
            })
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(
                floating_card_glass(Corners::Capsule)
                    .width(Size::fill())
                    .height(Size::px(34.0))
                    .pressed_by(press)
                    .child(inner),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Compact `24x24` circular action button inside a card header or hovered tab row.
#[derive(Clone, PartialEq)]
struct MiniCircleIconButton {
    icon: &'static str,
    tooltip: &'static str,
    danger: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for MiniCircleIconButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for MiniCircleIconButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let hovered = feedback.is_hovered();
        let on_press = self.on_press.clone();

        let (bg, fg) = if self.danger && hovered {
            (vivid.danger.to_color(), Color::WHITE)
        } else {
            (
                feedback.background(
                    plate_color(&theme, Plate::Rest),
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ),
                theme.color(if hovered { ThemeRole::Text } else { ThemeRole::TextMuted }),
            )
        };

        let btn = rect()
            .width(Size::px(24.0))
            .height(Size::px(24.0))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(bg)
            .center()
            .scale((feedback.scale(), feedback.scale()))
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(Icon::new(self.icon).size(IconSize::Small).color(fg));

        KitTooltip::new(self.tooltip).child(btn).into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Compact pill button inside an inline card empty/filter recovery state.
#[derive(Clone, PartialEq)]
struct CardInlinePillButton {
    label: String,
    icon: Option<&'static str>,
    tooltip: &'static str,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for CardInlinePillButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CardInlinePillButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let feedback = use_interactive_feedback(true);
        let on_press = self.on_press.clone();
        let bg = feedback.background(
            plate_color(&theme, Plate::Rest),
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
        );

        let pill = rect()
            .height(Size::px(26.0))
            .padding(Gaps::new(0.0, 10.0, 0.0, 9.0))
            .corner_radius(CornerRadius::new_all(13.0))
            .background(bg)
            .border(plate_edge(&theme))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(5.0)
            .scale((feedback.scale(), feedback.scale()))
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .maybe_child(
                self.icon
                    .map(|ic| Icon::new(ic).size(IconSize::Small).role(ThemeRole::Text)),
            )
            .child(
                label()
                    .text(self.label.clone())
                    .font_size(11.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::Text))
                    .max_lines(1),
            );

        KitTooltip::new(self.tooltip).child(pill).into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Resolves which background tab should be shown in the stage given the current selection, filtered view, and
/// collapsed agent groups.
pub fn resolve_selected_tab(
    requested: Option<TabId>,
    view: &BackgroundTabsViewModel,
    collapsed_groups: &HashSet<u64>,
) -> Option<TabId> {
    if let Some(id) = requested {
        let still_present = view.agent_groups.iter().any(|g| g.tabs.iter().any(|t| t.tab_id == id))
            || view.user_tabs.iter().any(|t| t.tab_id == id);
        if still_present {
            return Some(id);
        }
    }
    view.ordered_tab_ids(collapsed_groups)
        .into_iter()
        .next()
        .or_else(|| {
            view.agent_groups
                .iter()
                .flat_map(|g| g.tabs.iter())
                .map(|t| t.tab_id)
                .next()
        })
        .or_else(|| view.user_tabs.first().map(|t| t.tab_id))
}
