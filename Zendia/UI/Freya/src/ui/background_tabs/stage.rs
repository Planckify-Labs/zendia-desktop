/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Separated floating Liquid Glass top islands, circular action cards, big Glance-style live page card, and sculpted
//! Control Center empty/sleeping hubs for Background Tabs.

use crate::ui::agent::{AgentPageControlGlow, OrbPhase, WorkingOrb, agent_logo_element};
use crate::ui::background_tabs::autocomplete::{
    AutocompleteAction, AutocompleteDropdown, BG_MAX_AUTOCOMPLETE_ROWS, BG_SUGGESTIONS_DEBOUNCE_MS, action_for_result,
    query_background_autocomplete, step_highlight,
};
use crate::ui::background_tabs::overlay::floating_card_glass;
use crate::ui::background_tabs::state::BackgroundTabsViewState;
use crate::ui::chrome::layout::{FLOATING_SPLIT_GAP, FLOATING_SPLIT_INNER_RADIUS};
use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::core_view::{SliceMask, use_core};
use crate::ui::dnd::{PagePaneDropRect, RectBounds, try_use_drag_context};
use crate::ui::kit::animated_icon::IconEvent;
use crate::ui::kit::tile::{CapsuleButton, Plate, plate_color, plate_edge, use_vivid, well_color};
use crate::ui::kit::{
    AnimatedIcon, Icon, IconAnimation, IconSize, KitTooltip, TextField, focus_ring_border, surface_glass,
    use_interactive_feedback, use_liquid_press, use_surface_theme,
};
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, GlassVariant, use_glass_appearance};
use crate::ui::page::crash_overlay::CrashOverlay;
use crate::ui::page::load_bar::PageLoadBar;
use crate::ui::page::page_area::{PaneMode, PlaceholderPage};
use crate::ui::page::surface::PageSurface;
use crate::ui::page::surface_store::PageSurfaceContext;
use crate::ui::profiles::ProfileLogoCradle;
use crate::ui::theme::{ResolvedScheme, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::Instant;
use zendia_browser_core::address_bar::AddressBarFilter;
use zendia_browser_core::agent::AGENT_PANEL_ID;
use zendia_browser_core::background_tabs::{BackgroundTabOwner, BackgroundTabsViewModel, display_host};
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::SidePanelId;
use zendia_browser_core::model::{ConversationId, Tab, TabId};

/// Height of the separated floating Liquid Glass top islands & circular action buttons.
const TOP_ISLAND_HEIGHT: f32 = 40.0;
/// Generous Glance-inspired corner radius for the elevated live page card.
const BG_PAGE_CARD_RADIUS: f32 = 18.0;
/// Control Center card corner radius for the sleeping-tab floating glass card.
const HERO_CARD_RADIUS: f32 = 28.0;
/// Width of the floating Liquid Glass search/URL capsule on the empty logo view (mirrors `HomeTab`).
const EMPTY_SEARCH_WIDTH: f32 = 520.0;
/// Height of the floating Liquid Glass search/URL capsule on the empty logo view.
const EMPTY_SEARCH_HEIGHT: f32 = 50.0;

/// Resolved owner display metadata for the selected background tab's top capsule and sleep card.
#[derive(Clone, PartialEq)]
pub struct SelectedOwnerDisplay {
    pub is_agent: bool,
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    pub agent_color: Option<Color>,
    pub conversation_id: Option<ConversationId>,
    pub run_title: Option<String>,
    pub conversation_exists: bool,
    pub is_driving: bool,
    pub needs_attention: bool,
}

impl SelectedOwnerDisplay {
    pub fn from_model(model: &zendia_browser_core::model::BrowserModel, tab_id: TabId) -> Self {
        let is_driving = model.driving_tabs.contains_key(&tab_id);
        let needs_attention = zendia_browser_core::captcha::captcha_subagent_ui_visible()
            && model.tab_captcha_findings.contains_key(&tab_id);
        match model.background_tab_owner(tab_id) {
            Some(BackgroundTabOwner::Agent {
                agent_id,
                conversation_id,
                run_title,
            }) => {
                let agent_rec = model.agent(agent_id);
                let agent_name = agent_rec.map(|a| a.name.clone()).unwrap_or_else(|| agent_id.0.clone());
                let agent_color = agent_rec.map(|a| Color::from_rgb(a.accent_rgb.0, a.accent_rgb.1, a.accent_rgb.2));
                let conv = model.conversations.iter().find(|c| c.id == *conversation_id);
                let resolved_title = conv
                    .map(|c| c.title.clone())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| {
                        if run_title.trim().is_empty() {
                            "Ended run".to_string()
                        } else {
                            run_title.clone()
                        }
                    });
                Self {
                    is_agent: true,
                    agent_id: Some(agent_id.0.clone()),
                    agent_name: Some(agent_name),
                    agent_color,
                    conversation_id: Some(*conversation_id),
                    run_title: Some(resolved_title),
                    conversation_exists: conv.is_some(),
                    is_driving,
                    needs_attention,
                }
            }
            _ => Self {
                is_agent: false,
                agent_id: None,
                agent_name: None,
                agent_color: None,
                conversation_id: None,
                run_title: None,
                conversation_exists: false,
                is_driving,
                needs_attention,
            },
        }
    }
}

/// Top row of separated floating Liquid Glass islands, capsules, and circular action cards above the floating stage.
#[derive(Clone, PartialEq)]
pub struct BackgroundTabsTopBar {
    pub state: BackgroundTabsViewState,
    pub view: BackgroundTabsViewModel,
    pub selected_tab: Option<Tab>,
    pub selected_unloaded: bool,
    pub selected_pinned: bool,
    pub owner: Option<SelectedOwnerDisplay>,
    pub rail_collapsed: bool,
    pub is_empty_hub: bool,
    pub static_snapshot: bool,
}

impl Component for BackgroundTabsTopBar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let drag_ctx = try_use_drag_context();
        let url_bar_bounds = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None::<RectBounds>)));
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_background_tabs_url_bar(None);
                }
            }
        });
        let state = self.state;
        let url_focus = use_focus(state.url_bar_a11y_id);
        let url_focused = url_focus().is_focused();
        let url_editing = *state.url_bar_editing.read() || url_focused;
        let url_select_seq = *state.url_bar_select_seq.read();
        let mut promote_anim_seq = use_state(|| 0u64);
        let mut pin_anim_seq = use_state(|| 0u64);

        // Autocomplete state for the top floating URL bar.
        let mut url_autofill_suppressed = use_state(|| true);
        let mut url_caret_request = use_state(|| None::<usize>);
        let mut url_prev_typed = use_state(|| state.url_bar_text.peek().clone());
        let mut url_highlighted = use_state(|| None::<usize>);
        let mut url_last_query = use_state(|| state.url_bar_text.peek().clone());
        let mut url_last_suggest = use_state(String::new);
        let url_suggest_seq = use_hook(|| std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)));

        let instant = self.static_snapshot || reduce_motion;

        // Velocity-preserving spring width/presence for the optional audio toggle circle so the URL bar glides cleanly.
        let is_audible = self.selected_tab.as_ref().is_some_and(|t| t.is_audible);
        let is_muted = self.selected_tab.as_ref().is_some_and(|t| t.is_muted);
        let show_audio = !self.is_empty_hub && (is_audible || is_muted);
        let audio_target = if show_audio { 1.0 } else { 0.0 };
        let audio_spec = if show_audio {
            SpringSpec::new(0.36, 0.08)
        } else {
            SpringSpec::new(0.28, 0.0)
        }
        .motion(reduce_motion);
        let audio_p_spec = audio_spec.without_bounce();
        let mut audio_geo_spring = use_spring_spec(audio_target, audio_spec);
        audio_geo_spring.spec(audio_spec);
        if (audio_geo_spring.peek().target - audio_target).abs() > 0.001
            || (instant && (audio_geo_spring.peek().value - audio_target).abs() > 0.001)
        {
            audio_geo_spring.set(audio_target, instant, None);
        }
        let mut audio_p_spring = use_spring_spec(audio_target, audio_p_spec);
        audio_p_spring.spec(audio_p_spec);
        if (audio_p_spring.peek().target - audio_target).abs() > 0.001
            || (instant && (audio_p_spring.peek().value - audio_target).abs() > 0.001)
        {
            audio_p_spring.set(audio_target, instant, None);
        }
        let audio_geo = if instant {
            audio_target
        } else {
            audio_geo_spring.value().max(0.0)
        };
        let audio_p = if instant {
            audio_target
        } else {
            audio_p_spring.value().clamp(0.0, 1.0)
        };
        let mut last_audio_visual = use_state(|| (is_audible, is_muted));
        if show_audio {
            last_audio_visual.set_if_modified((is_audible, is_muted));
        }

        // Velocity-preserving spring width/presence for the Agent ownership capsule (hidden on user background tabs,
        // and smoothly morphing width both on appear/disappear AND when switching between agents of different lengths).
        let agent_owner_now = (!self.is_empty_hub)
            .then(|| self.owner.as_ref().filter(|o| o.is_agent).cloned())
            .flatten();
        let show_agent_owner = agent_owner_now.is_some();
        let owner_w_target = agent_owner_now.as_ref().map_or(0.0, owner_island_target_width);
        let owner_p_target = if show_agent_owner { 1.0 } else { 0.0 };
        let owner_spec = if show_agent_owner {
            SpringSpec::new(0.38, 0.08)
        } else {
            SpringSpec::new(0.30, 0.0)
        }
        .motion(reduce_motion);
        let owner_p_spec = owner_spec.without_bounce();
        let mut owner_w_spring = use_spring_spec(owner_w_target, owner_spec);
        owner_w_spring.spec(owner_spec);
        if (owner_w_spring.peek().target - owner_w_target).abs() > 0.1
            || (instant && (owner_w_spring.peek().value - owner_w_target).abs() > 0.1)
        {
            owner_w_spring.set(owner_w_target, instant, None);
        }
        let mut owner_p_spring = use_spring_spec(owner_p_target, owner_p_spec);
        owner_p_spring.spec(owner_p_spec);
        if (owner_p_spring.peek().target - owner_p_target).abs() > 0.001
            || (instant && (owner_p_spring.peek().value - owner_p_target).abs() > 0.001)
        {
            owner_p_spring.set(owner_p_target, instant, None);
        }
        let owner_w = if instant {
            owner_w_target
        } else {
            owner_w_spring.value().max(0.0)
        };
        let owner_p = if instant {
            owner_p_target
        } else {
            owner_p_spring.value().clamp(0.0, 1.0)
        };
        let mut last_agent_owner = use_state(|| agent_owner_now.clone());
        if let Some(ref owner) = agent_owner_now {
            last_agent_owner.set_if_modified(Some(owner.clone()));
        }

        // Velocity-preserving spring width/presence for the right split-pill tab actions (`[Pin Sleep] [Move Close]`)
        // so even selecting/clearing the last tab glides the URL bar with zero snap.
        let sel_id_now = self.selected_tab.as_ref().map(|t| t.id);
        let show_actions = !self.is_empty_hub && sel_id_now.is_some();
        let actions_target = if show_actions { 1.0 } else { 0.0 };
        let actions_spec = if show_actions {
            SpringSpec::new(0.36, 0.08)
        } else {
            SpringSpec::new(0.28, 0.0)
        }
        .motion(reduce_motion);
        let actions_p_spec = actions_spec.without_bounce();
        let mut actions_geo_spring = use_spring_spec(actions_target, actions_spec);
        actions_geo_spring.spec(actions_spec);
        if (actions_geo_spring.peek().target - actions_target).abs() > 0.001
            || (instant && (actions_geo_spring.peek().value - actions_target).abs() > 0.001)
        {
            actions_geo_spring.set(actions_target, instant, None);
        }
        let mut actions_p_spring = use_spring_spec(actions_target, actions_p_spec);
        actions_p_spring.spec(actions_p_spec);
        if (actions_p_spring.peek().target - actions_target).abs() > 0.001
            || (instant && (actions_p_spring.peek().value - actions_target).abs() > 0.001)
        {
            actions_p_spring.set(actions_target, instant, None);
        }
        let actions_geo = if instant {
            actions_target
        } else {
            actions_geo_spring.value().max(0.0)
        };
        let actions_p = if instant {
            actions_target
        } else {
            actions_p_spring.value().clamp(0.0, 1.0)
        };
        let mut last_action_visual = use_state(|| (sel_id_now, self.selected_pinned, self.selected_unloaded));
        if sel_id_now.is_some() {
            last_action_visual.set_if_modified((sel_id_now, self.selected_pinned, self.selected_unloaded));
        }

        // Keep URL bar synchronized with the selected tab whenever the user is not editing it.
        if !url_editing {
            let synced_url = self
                .selected_tab
                .as_ref()
                .map(|t| {
                    if t.url == "about:blank" || t.url == "about:newtab" {
                        String::new()
                    } else {
                        t.url.clone()
                    }
                })
                .unwrap_or_default();
            if *state.url_bar_text.peek() != synced_url {
                let mut u = state.url_bar_text;
                u.set(synced_url.clone());
                url_prev_typed.set(synced_url.clone());
                url_last_query.set(synced_url);
            }
            url_autofill_suppressed.set_if_modified(true);
            url_highlighted.set_if_modified(None);
        }

        // Clean minimal floating top islands in the empty launch hub (mirrors Control Center's top `+` and dismiss).
        if self.is_empty_hub {
            if let Some(ref dnd) = drag_ctx {
                dnd.register_background_tabs_url_bar(None);
            }
            let title_pill = floating_card_glass(Corners::Capsule)
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .child(
                    rect()
                        .height(Size::px(TOP_ISLAND_HEIGHT))
                        .padding(Gaps::new(0.0, 14.0, 0.0, 7.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            rect()
                                .width(Size::px(26.0))
                                .height(Size::px(26.0))
                                .corner_radius(CornerRadius::new_all(13.0))
                                .background(well_color(&theme))
                                .center()
                                .child(
                                    AnimatedIcon::new("background-tabs")
                                        .size(IconSize::Regular)
                                        .role(ThemeRole::Text),
                                ),
                        )
                        .child(
                            label()
                                .text("Background Tabs")
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1),
                        ),
                );

            let add_circle = GlassCircleButton {
                icon: "add".to_string(),
                tooltip: "New Background Tab (Ctrl+T)",
                tone: CircleTone::Neutral,
                active_anim: false,
                event_trigger: 0,
                event_kind: IconEvent::Bounce,
                disabled: false,
                presence: 1.0,
                on_press: EventHandler::new(move |_| state.focus_empty_input()),
                key: DiffKey::from(&"bg-empty-top-add"),
            };
            let done_circle = GlassCircleButton {
                icon: "check".to_string(),
                tooltip: "Done · Return to main browser (Ctrl+Shift+B / Esc)",
                tone: CircleTone::Neutral,
                active_anim: false,
                event_trigger: 0,
                event_kind: IconEvent::Bounce,
                disabled: false,
                presence: 1.0,
                on_press: EventHandler::new(move |_| state.close()),
                key: DiffKey::from(&"bg-empty-top-done"),
            };

            return rect()
                .width(Size::fill())
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(title_pill)
                .child(rect().width(Size::flex(1.0)))
                .child(add_circle)
                .child(done_circle)
                .into_element();
        }

        let sel_id = self.selected_tab.as_ref().map(|t| t.id);
        let can_back = self.selected_tab.as_ref().is_some_and(|t| t.can_navigate_back);
        let can_forward = self.selected_tab.as_ref().is_some_and(|t| t.can_navigate_forward);
        let is_loading = self.selected_tab.as_ref().is_some_and(|t| t.is_loading);
        let any_agent_working = self.view.working_agent_count > 0;

        let core_back = core.clone();
        let core_fwd = core.clone();
        let core_reload = core.clone();
        let core_load = core.clone();
        let core_mute = core.clone();
        let core_pin = core.clone();
        let core_sleep = core.clone();
        let core_promote = core.clone();
        let core_close_tab = core.clone();

        // 1. Left separated islands: Morphing Rail Toggle (circle when open, informative capsule when collapsed) + Nav.
        let rail_toggle = RailToggleIsland {
            rail_collapsed: self.rail_collapsed,
            total_count: self.view.total_count,
            any_agent_working,
            static_snapshot: self.static_snapshot,
            on_press: EventHandler::new(move |_| state.toggle_rail()),
            key: DiffKey::from(&"bg-top-rail-toggle"),
        };

        let nav_island = floating_card_glass(Corners::Capsule)
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .child(
                rect()
                    .height(Size::px(TOP_ISLAND_HEIGHT))
                    .padding(Gaps::new(0.0, 5.0, 0.0, 5.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(2.0)
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .child(CapsuleInnerIconButton {
                        icon: "back".to_string(),
                        tooltip: "Back",
                        tone: CircleTone::Neutral,
                        size: 30.0,
                        corners: CornerRadius::new_all(15.0),
                        event_trigger: 0,
                        event_kind: IconEvent::Bounce,
                        disabled: sel_id.is_none() || !can_back || self.selected_unloaded,
                        on_press: EventHandler::new(move |_| {
                            if let Some(tid) = sel_id {
                                core_back.invoke_or_log(Command::NavigationBack {
                                    tab_id: Some(tid),
                                    count: None,
                                });
                            }
                        }),
                        key: DiffKey::from(&"bg-top-back"),
                    })
                    .child(CapsuleInnerIconButton {
                        icon: "forward".to_string(),
                        tooltip: "Forward",
                        tone: CircleTone::Neutral,
                        size: 30.0,
                        corners: CornerRadius::new_all(15.0),
                        event_trigger: 0,
                        event_kind: IconEvent::Bounce,
                        disabled: sel_id.is_none() || !can_forward || self.selected_unloaded,
                        on_press: EventHandler::new(move |_| {
                            if let Some(tid) = sel_id {
                                core_fwd.invoke_or_log(Command::NavigationForward {
                                    tab_id: Some(tid),
                                    count: None,
                                });
                            }
                        }),
                        key: DiffKey::from(&"bg-top-fwd"),
                    })
                    .child(CapsuleInnerIconButton {
                        icon: if is_loading { "stop" } else { "reload" }.to_string(),
                        tooltip: if is_loading { "Stop loading" } else { "Reload" },
                        tone: CircleTone::Neutral,
                        size: 30.0,
                        corners: CornerRadius::new_all(15.0),
                        event_trigger: 0,
                        event_kind: IconEvent::Bounce,
                        disabled: sel_id.is_none(),
                        on_press: EventHandler::new(move |_| {
                            if let Some(tid) = sel_id {
                                if is_loading {
                                    core_reload.invoke_or_log(Command::NavigationStop { tab_id: Some(tid) });
                                } else {
                                    core_reload.invoke_or_log(Command::NavigationReload {
                                        tab_id: Some(tid),
                                        bypass_cache: false,
                                    });
                                }
                            }
                        }),
                        key: DiffKey::from(&"bg-top-reload"),
                    }),
            );

        // 2. Center floating URL Liquid Glass capsule with inline autofill + floating autocomplete dropdown.
        let mut editing_change = state.url_bar_editing;
        let mut editing_blur = state.url_bar_editing;
        let mut editing_submit = state.url_bar_editing;
        let mut editing_esc = state.url_bar_editing;

        let url_query = state.url_bar_text.read().clone();
        let tab_current_url = self.selected_tab.as_ref().map(|t| t.url.as_str()).unwrap_or_default();
        let url_user_typing = url_focused && !url_query.trim().is_empty() && url_query.as_str() != tab_current_url;

        if url_user_typing && *url_last_suggest.peek() != url_query {
            url_last_suggest.set(url_query.clone());
            let mine = url_suggest_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            let seq_ref = std::sync::Arc::clone(&url_suggest_seq);
            let fetch_core = core.clone();
            let q = url_query.clone();
            spawn(async move {
                timer(std::time::Duration::from_millis(BG_SUGGESTIONS_DEBOUNCE_MS)).await;
                if seq_ref.load(std::sync::atomic::Ordering::Relaxed) == mine {
                    fetch_core.invoke_or_log(Command::SearchSuggestionsFetch {
                        query: q,
                        filter: AddressBarFilter::All,
                    });
                }
            });
        }

        let url_autocomplete = if url_user_typing {
            // Subscribe only to autocomplete-relevant slices while actively typing so async `SearchSuggestionsChanged`
            // updates render immediately without re-rendering on unrelated downloads/media/notifications events.
            let model = core.read_slices(
                SliceMask::TABS
                    | SliceMask::SPACES
                    | SliceMask::SETTINGS
                    | SliceMask::SUGGESTIONS
                    | SliceMask::LIBRARY
                    | SliceMask::PAGE,
            );
            query_background_autocomplete(
                &model,
                &url_query,
                !*url_autofill_suppressed.read(),
                BG_MAX_AUTOCOMPLETE_ROWS,
            )
        } else {
            Default::default()
        };

        let url_ac_count = url_autocomplete.results.len();
        if *url_last_query.peek() != url_query {
            url_last_query.set(url_query.clone());
            url_highlighted.set(if url_ac_count > 0 && url_user_typing {
                Some(0)
            } else {
                None
            });
        }
        let url_current_hl = url_highlighted.read().filter(|&i| i < url_ac_count);
        let url_inline_suffix = (url_user_typing && url_current_hl == Some(0))
            .then(|| url_autocomplete.autofill.as_ref().map(|af| af.suffix.clone()))
            .flatten();
        let url_completed_text = url_autocomplete.autofill.as_ref().map(|af| af.completed_text.clone());

        let url_results_for_pick = url_autocomplete.results.clone();
        let core_pick = core.clone();
        let mut editing_pick = state.url_bar_editing;
        let pick_url_result = move |idx: usize| {
            let Some(result) = url_results_for_pick.get(idx) else {
                return;
            };
            let action = {
                let model = core_pick.model().peek();
                action_for_result(&model, result)
            };
            editing_pick.set_if_modified(false);
            url_highlighted.set_if_modified(None);
            state.url_bar_a11y_id.request_unfocus();
            state.overlay_a11y_id.request_focus();
            match action {
                Some(AutocompleteAction::SelectBackgroundTab(target)) => {
                    state.select(Some(target));
                }
                Some(AutocompleteAction::NavigateUrl(target_url)) => {
                    if let Some(tid) = sel_id {
                        core_pick.invoke_or_log(Command::NavigationLoadUrl {
                            tab_id: Some(tid),
                            input: target_url,
                        });
                    }
                }
                None => {}
            }
        };
        let mut pick_url_submit = pick_url_result.clone();
        let mut pick_url_click = pick_url_result.clone();
        let url_autofill_submit_url = url_autocomplete.autofill.as_ref().map(|af| af.url.clone());

        let url_lead: Element = if let Some(tab) = &self.selected_tab {
            TabFavicon::new(tab.favicon_image.clone(), tab.favicon.clone())
                .tile(24.0, 14.0, 12.0)
                .faded(self.selected_unloaded)
                .into_element()
        } else {
            rect()
                .width(Size::px(24.0))
                .height(Size::px(24.0))
                .corner_radius(CornerRadius::new_all(12.0))
                .background(well_color(&theme))
                .center()
                .child(Icon::new("globe").size(IconSize::Small).role(ThemeRole::TextMuted))
                .into_element()
        };

        let mut url_text_accept = state.url_bar_text;
        let url_dropdown = (url_user_typing && !url_autocomplete.results.is_empty()).then(|| AutocompleteDropdown {
            results: url_autocomplete.results.clone(),
            highlighted: url_current_hl,
            top_offset: TOP_ISLAND_HEIGHT + 8.0,
            on_select: EventHandler::new(move |idx: usize| pick_url_click(idx)),
            on_hover: EventHandler::new(move |idx: usize| url_highlighted.set_if_modified(Some(idx))),
            key: DiffKey::from(&"bg-top-url-autocomplete"),
        });

        let url_bar_hovered = drag_ctx.as_ref().is_some_and(|dnd| dnd.is_background_url_bar_hovered());
        if let Some(ref dnd) = drag_ctx {
            let reg = (!self.is_empty_hub)
                .then(|| url_bar_bounds.get().map(|b| (b, sel_id)))
                .flatten();
            dnd.register_background_tabs_url_bar(reg);
        }

        let url_bar_border = if url_bar_hovered {
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(theme.color(ThemeRole::Accent))
        } else {
            focus_ring_border(url_editing, &theme, Border::new().width(0.0).fill(Color::TRANSPARENT))
        };
        let url_bar_sized = {
            let drag_ctx = drag_ctx.clone();
            let url_bar_bounds = std::rc::Rc::clone(&url_bar_bounds);
            let is_empty_hub = self.is_empty_hub;
            move |e: Event<SizedEventData>| {
                let bounds = RectBounds::from_area(e.area);
                url_bar_bounds.set(Some(bounds));
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_background_tabs_url_bar((!is_empty_hub).then_some((bounds, sel_id)));
                }
            }
        };

        let url_island = rect()
            .width(Size::flex(1.0))
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .on_sized(url_bar_sized)
            .child(
                floating_card_glass(Corners::Capsule)
                    .width(Size::fill())
                    .height(Size::px(TOP_ISLAND_HEIGHT))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(TOP_ISLAND_HEIGHT))
                            .padding(Gaps::new(0.0, 12.0, 0.0, 8.0))
                            .corner_radius(CornerRadius::new_all(TOP_ISLAND_HEIGHT / 2.0))
                            .border(url_bar_border)
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(url_lead)
                            .child(
                                rect().width(Size::flex(1.0)).font_size(12.5).child(
                                    TextField::new(state.url_bar_text)
                                        .a11y_id(state.url_bar_a11y_id)
                                        .enabled(sel_id.is_some())
                                        .select_all_on_open(url_select_seq > 0)
                                        .select_all_seq(url_select_seq)
                                        .caret_request(url_caret_request)
                                        .inline_completion(url_inline_suffix)
                                        .on_inline_completion(move |accepted: bool| {
                                            if accepted {
                                                if let Some(completed) = &url_completed_text {
                                                    url_prev_typed.set(completed.clone());
                                                    url_text_accept.set(completed.clone());
                                                    url_caret_request.set(Some(completed.len()));
                                                    url_autofill_suppressed.set_if_modified(false);
                                                }
                                            } else {
                                                url_autofill_suppressed.set_if_modified(true);
                                            }
                                        })
                                        .placeholder(if sel_id.is_some() {
                                            "Enter URL or search (Ctrl+L)"
                                        } else {
                                            "No background tab selected"
                                        })
                                        .width(Size::fill())
                                        .padding(Gaps::new(5.0, 2.0, 5.0, 2.0))
                                        .color(theme.color(ThemeRole::Text))
                                        .placeholder_color(theme.color(ThemeRole::TextMuted))
                                        .on_change(move |next: String| {
                                            editing_change.set_if_modified(true);
                                            let prev = url_prev_typed.peek().clone();
                                            let was_deletion =
                                                next.is_empty() || (next.len() < prev.len() && prev.starts_with(&next));
                                            url_prev_typed.set(next);
                                            url_autofill_suppressed.set_if_modified(was_deletion);
                                        })
                                        .on_blur(move |_| {
                                            editing_blur.set_if_modified(false);
                                            url_highlighted.set_if_modified(None);
                                        })
                                        .on_submit(move |val: String| {
                                            let hl = *url_highlighted.peek();
                                            if let Some(idx) = hl
                                                && idx < url_ac_count
                                            {
                                                if idx == 0
                                                    && let Some(ref af_url) = url_autofill_submit_url
                                                {
                                                    editing_submit.set_if_modified(false);
                                                    url_highlighted.set_if_modified(None);
                                                    if let Some(tid) = sel_id {
                                                        core_load.invoke_or_log(Command::NavigationLoadUrl {
                                                            tab_id: Some(tid),
                                                            input: af_url.clone(),
                                                        });
                                                    }
                                                    state.url_bar_a11y_id.request_unfocus();
                                                    state.overlay_a11y_id.request_focus();
                                                    return;
                                                }
                                                pick_url_submit(idx);
                                                return;
                                            }
                                            editing_submit.set_if_modified(false);
                                            let trimmed = val.trim().to_string();
                                            if !trimmed.is_empty()
                                                && let Some(tid) = sel_id
                                            {
                                                core_load.invoke_or_log(Command::NavigationLoadUrl {
                                                    tab_id: Some(tid),
                                                    input: trimmed,
                                                });
                                            }
                                            state.url_bar_a11y_id.request_unfocus();
                                            state.overlay_a11y_id.request_focus();
                                        })
                                        .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                                            let accel = e.modifiers.contains(Modifiers::CONTROL)
                                                || e.modifiers.contains(Modifiers::META);
                                            let shift = e.modifiers.contains(Modifiers::SHIFT);
                                            if accel && shift && e.code == Code::KeyB {
                                                return false;
                                            }
                                            if url_ac_count > 0 {
                                                if e.key == Key::Named(NamedKey::ArrowDown)
                                                    || (e.modifiers == Modifiers::CONTROL && e.code == Code::KeyN)
                                                {
                                                    e.stop_propagation();
                                                    e.prevent_default();
                                                    let cur = *url_highlighted.peek();
                                                    url_highlighted.set(step_highlight(cur, url_ac_count, 1));
                                                    return false;
                                                }
                                                if e.key == Key::Named(NamedKey::ArrowUp)
                                                    || (e.modifiers == Modifiers::CONTROL && e.code == Code::KeyP)
                                                {
                                                    e.stop_propagation();
                                                    e.prevent_default();
                                                    let cur = *url_highlighted.peek();
                                                    url_highlighted.set(step_highlight(cur, url_ac_count, -1));
                                                    return false;
                                                }
                                            }
                                            match &e.key {
                                                Key::Named(NamedKey::Tab) => false,
                                                Key::Named(NamedKey::Escape) => {
                                                    e.stop_propagation();
                                                    e.prevent_default();
                                                    editing_esc.set_if_modified(false);
                                                    url_highlighted.set_if_modified(None);
                                                    state.url_bar_a11y_id.request_unfocus();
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
                            ),
                    ),
            )
            .maybe_child(url_dropdown);

        // 3. Separated Agent Ownership Floating Glass Capsule (only for agent-owned tabs; user tabs keep the top bar
        // clean and give that width back to the URL bar).
        let owner_slot = (owner_w > 1.0 || owner_p > 0.01)
            .then(|| {
                let effective_owner = agent_owner_now.clone().or_else(|| last_agent_owner.read().clone())?;
                let slot_w = (owner_w + 8.0 * owner_p).max(0.0);
                let gap_w = 8.0 * owner_p;
                let pill_w = owner_w.max(TOP_ISLAND_HEIGHT);
                let mut slot = rect()
                    .width(Size::px(slot_w))
                    .height(Size::px(TOP_ISLAND_HEIGHT))
                    .padding(Gaps::new(0.0, gap_w, 0.0, 0.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .child(OwnerGlassIsland {
                        owner: effective_owner,
                        state,
                        width: pill_w,
                        presence: owner_p,
                        interactive: show_agent_owner,
                        static_snapshot: self.static_snapshot,
                        key: DiffKey::from(&"bg-top-owner-island"),
                    });
                if owner_w < TOP_ISLAND_HEIGHT || owner_p < 0.995 {
                    slot = slot.overflow(Overflow::Clip);
                }
                Some(slot)
            })
            .flatten();

        // 4. Right separated circular Liquid Glass action cards (Control Center style!) + Done icon.
        let (eff_audible, eff_muted) = if show_audio {
            (is_audible, is_muted)
        } else {
            *last_audio_visual.read()
        };
        let audio_slot = (audio_geo > 0.01 || audio_p > 0.01).then(|| {
            let slot_w = ((TOP_ISLAND_HEIGHT + 8.0) * audio_geo).max(0.0);
            let gap_w = 8.0 * audio_p;
            let mut slot = rect()
                .width(Size::px(slot_w))
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .padding(Gaps::new(0.0, gap_w, 0.0, 0.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .child(GlassCircleButton {
                    icon: if eff_muted { "sound-off" } else { "sound" }.to_string(),
                    tooltip: if eff_muted { "Unmute tab" } else { "Mute tab" },
                    tone: if eff_audible && !eff_muted {
                        CircleTone::On
                    } else {
                        CircleTone::Neutral
                    },
                    active_anim: eff_audible && !eff_muted && show_audio && !self.static_snapshot,
                    event_trigger: 0,
                    event_kind: IconEvent::Bounce,
                    disabled: sel_id.is_none() || !show_audio,
                    presence: audio_p,
                    on_press: EventHandler::new(move |_| {
                        if let Some(tid) = sel_id
                            && show_audio
                        {
                            core_mute.invoke_or_log(Command::TabToggleMute { tab_id: Some(tid) });
                        }
                    }),
                    key: DiffKey::from(&"bg-top-mute"),
                });
            if audio_geo < 0.995 || audio_p < 0.995 {
                slot = slot.overflow(Overflow::Clip);
            }
            slot
        });

        // Paired split-pill Liquid Glass cluster matching Zendia's floating top bar:
        // `[Pin | Sleep]` (left split-pill) + 3 px gap + `[Move-to-Main | Close]` (right split-pill).
        // The two outer buttons (`Pin` and `Close`) hug the outer `20 px` capsule ends concentrically (`17 px` outer
        // radius, `6 px` inner facing corners), while the two inner buttons (`Sleep` and `Move-to-Main`) stay fully
        // rounded circles (`17 px`).
        const SPLIT_INSET: f32 = 3.0;
        const SPLIT_BTN_SIZE: f32 = TOP_ISLAND_HEIGHT - SPLIT_INSET * 2.0; // 34.0
        const SPLIT_OUTER_R: f32 = TOP_ISLAND_HEIGHT * 0.5 - SPLIT_INSET; // 17.0
        const SPLIT_INNER_FACING_R: f32 = 6.0;
        const ACTIONS_CLUSTER_W: f32 = (SPLIT_INSET * 2.0 + SPLIT_BTN_SIZE * 2.0 + 2.0) * 2.0 + FLOATING_SPLIT_GAP; // 155.0
        let pin_corners = CornerRadius::new(SPLIT_OUTER_R, SPLIT_INNER_FACING_R, SPLIT_INNER_FACING_R, SPLIT_OUTER_R);
        let sleep_corners = CornerRadius::new_all(SPLIT_OUTER_R);
        let promote_corners = CornerRadius::new_all(SPLIT_OUTER_R);
        let close_corners = CornerRadius::new(SPLIT_INNER_FACING_R, SPLIT_OUTER_R, SPLIT_OUTER_R, SPLIT_INNER_FACING_R);

        let (eff_sel_id, eff_pinned, eff_sleeping) = if show_actions {
            (sel_id, self.selected_pinned, self.selected_unloaded)
        } else {
            *last_action_visual.read()
        };
        let tab_actions_slot = (actions_geo > 0.01 || actions_p > 0.01)
            .then(|| {
                let tid = eff_sel_id?;
                let slot_w = ((ACTIONS_CLUSTER_W + 8.0) * actions_geo).max(0.0);
                let gap_w = 8.0 * actions_p;
                let state_pill = floating_card_glass(Corners::split_left(FLOATING_SPLIT_INNER_RADIUS))
                    .height(Size::px(TOP_ISLAND_HEIGHT))
                    .presence(actions_p)
                    .child(
                        rect()
                            .height(Size::px(TOP_ISLAND_HEIGHT))
                            .padding(Gaps::new_all(SPLIT_INSET))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(2.0)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(CapsuleInnerIconButton {
                                icon: "pin".to_string(),
                                tooltip: if eff_pinned {
                                    "Pinned · Kept when window closes (click to unpin)"
                                } else {
                                    "Pin tab to keep when window closes"
                                },
                                tone: if eff_pinned {
                                    CircleTone::On
                                } else {
                                    CircleTone::Neutral
                                },
                                size: SPLIT_BTN_SIZE,
                                corners: pin_corners,
                                event_trigger: *pin_anim_seq.read(),
                                event_kind: IconEvent::Enable,
                                disabled: !show_actions,
                                on_press: EventHandler::new(move |_| {
                                    if !show_actions {
                                        return;
                                    }
                                    let next = pin_anim_seq.peek().wrapping_add(1);
                                    pin_anim_seq.set(next);
                                    core_pin.invoke_or_log(Command::BackgroundTabTogglePin { tab_id: tid });
                                }),
                                key: DiffKey::from(&"bg-top-pin"),
                            })
                            .child(CapsuleInnerIconButton {
                                icon: if eff_sleeping { "wake-tab" } else { "sleeping-tab" }.to_string(),
                                tooltip: if eff_sleeping {
                                    "Wake sleeping tab"
                                } else {
                                    "Put tab to sleep to free RAM"
                                },
                                tone: if eff_sleeping {
                                    CircleTone::Busy
                                } else {
                                    CircleTone::Neutral
                                },
                                size: SPLIT_BTN_SIZE,
                                corners: sleep_corners,
                                event_trigger: 0,
                                event_kind: IconEvent::Bounce,
                                disabled: !show_actions,
                                on_press: EventHandler::new(move |_| {
                                    if !show_actions {
                                        return;
                                    }
                                    if eff_sleeping {
                                        core_sleep.invoke_or_log(Command::BackgroundTabWake { tab_id: tid });
                                    } else {
                                        core_sleep.invoke_or_log(Command::BackgroundTabSleep { tab_id: tid });
                                    }
                                }),
                                key: DiffKey::from(&"bg-top-sleep"),
                            }),
                    );

                let lifecycle_pill = floating_card_glass(Corners::split_right(FLOATING_SPLIT_INNER_RADIUS))
                    .height(Size::px(TOP_ISLAND_HEIGHT))
                    .presence(actions_p)
                    .child(
                        rect()
                            .height(Size::px(TOP_ISLAND_HEIGHT))
                            .padding(Gaps::new_all(SPLIT_INSET))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(2.0)
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(CapsuleInnerIconButton {
                                icon: "pop-out".to_string(),
                                tooltip: "Move to Main Tabs",
                                tone: CircleTone::Neutral,
                                size: SPLIT_BTN_SIZE,
                                corners: promote_corners,
                                event_trigger: *promote_anim_seq.read(),
                                event_kind: IconEvent::Enable,
                                disabled: !show_actions,
                                on_press: EventHandler::new(move |_| {
                                    if !show_actions {
                                        return;
                                    }
                                    let next = promote_anim_seq.peek().wrapping_add(1);
                                    promote_anim_seq.set(next);
                                    core_promote.invoke_or_log(Command::BackgroundTabPromote { tab_id: tid });
                                }),
                                key: DiffKey::from(&"bg-top-promote"),
                            })
                            .child(CapsuleInnerIconButton {
                                icon: "close".to_string(),
                                tooltip: "Close background tab (Ctrl+W)",
                                tone: CircleTone::DangerHover,
                                size: SPLIT_BTN_SIZE,
                                corners: close_corners,
                                event_trigger: 0,
                                event_kind: IconEvent::Bounce,
                                disabled: !show_actions,
                                on_press: EventHandler::new(move |_| {
                                    if !show_actions {
                                        return;
                                    }
                                    core_close_tab.invoke_or_log(Command::BackgroundTabClose { tab_id: tid });
                                }),
                                key: DiffKey::from(&"bg-top-close-tab"),
                            }),
                    );

                let mut slot = rect()
                    .width(Size::px(slot_w))
                    .height(Size::px(TOP_ISLAND_HEIGHT))
                    .padding(Gaps::new(0.0, gap_w, 0.0, 0.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .child(
                        rect()
                            .width(Size::px(ACTIONS_CLUSTER_W))
                            .height(Size::px(TOP_ISLAND_HEIGHT))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(FLOATING_SPLIT_GAP)
                            .child(state_pill)
                            .child(lifecycle_pill),
                    );
                if actions_geo < 0.995 || actions_p < 0.995 {
                    slot = slot.overflow(Overflow::Clip);
                }
                Some(slot)
            })
            .flatten();

        let done_circle = GlassCircleButton {
            icon: "check".to_string(),
            tooltip: "Done · Return to main browser (Ctrl+Shift+B / Esc)",
            tone: CircleTone::Neutral,
            active_anim: false,
            event_trigger: 0,
            event_kind: IconEvent::Bounce,
            disabled: false,
            presence: 1.0,
            on_press: EventHandler::new(move |_| state.close()),
            key: DiffKey::from(&"bg-top-done"),
        };

        // Group the right-side action cluster so each animated slot (`owner_slot`, `audio_slot`, `tab_actions_slot`)
        // supplies its own trailing `8.0 * p` gap with zero abrupt jump when any island appears or disappears.
        let right_actions = rect()
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .maybe_child(owner_slot)
            .maybe_child(audio_slot)
            .maybe_child(tab_actions_slot)
            .child(done_circle);

        rect()
            .width(Size::fill())
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(rail_toggle)
            .child(nav_island)
            .child(url_island)
            .child(right_actions)
            .into_element()
    }
}

fn rail_collapsed_pill_width(total_count: usize) -> f32 {
    let digits = if total_count == 0 {
        1
    } else {
        total_count.to_string().len()
    };
    let extra_digits = digits.saturating_sub(1) as f32;
    182.0 + extra_digits * 7.5
}

/// Morphing floating Liquid Glass rail toggle that smoothly springs between the `40x40` sidebar icon circle and the
/// collapsed `"Background Tabs · N"` capsule so the URL bar glides cleanly alongside it.
#[derive(Clone, PartialEq)]
struct RailToggleIsland {
    rail_collapsed: bool,
    total_count: usize,
    any_agent_working: bool,
    static_snapshot: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for RailToggleIsland {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for RailToggleIsland {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let on_press = self.on_press.clone();

        let collapsed_w = rail_collapsed_pill_width(self.total_count);
        let target_w = if self.rail_collapsed {
            collapsed_w
        } else {
            TOP_ISLAND_HEIGHT
        };
        let instant = self.static_snapshot || reduce_motion;
        let spec = if self.rail_collapsed {
            SpringSpec::new(0.38, 0.08)
        } else {
            SpringSpec::new(0.32, 0.0)
        }
        .motion(reduce_motion);
        let mut width_spring = use_spring_spec(target_w, spec);
        width_spring.spec(spec);
        if (width_spring.peek().target - target_w).abs() > 0.1
            || (instant && (width_spring.peek().value - target_w).abs() > 0.1)
        {
            width_spring.set(target_w, instant, None);
        }
        let spring_w = width_spring.value();
        let animated_w = if instant {
            target_w
        } else {
            spring_w.max(TOP_ISLAND_HEIGHT)
        };

        let span = (collapsed_w - TOP_ISLAND_HEIGHT).max(1.0);
        let pill_t = ((animated_w - TOP_ISLAND_HEIGHT) / span).clamp(0.0, 1.0);
        let icon_opacity = (1.0 - pill_t * 3.0).clamp(0.0, 1.0);
        let pill_opacity = ((pill_t - 0.18) / 0.82).clamp(0.0, 1.0);

        let hover_bg = feedback.background(
            Color::TRANSPARENT,
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
        );

        let icon_view = (icon_opacity > 0.01).then(|| {
            let mut slot = rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::px(TOP_ISLAND_HEIGHT))
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .center()
                .child(
                    rect()
                        .width(Size::px(30.0))
                        .height(Size::px(30.0))
                        .corner_radius(CornerRadius::new_all(15.0))
                        .background(if pill_t <= 0.01 { hover_bg } else { Color::TRANSPARENT })
                        .center()
                        .child(
                            AnimatedIcon::new("sidebar")
                                .size(IconSize::Regular)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                );
            if icon_opacity < 0.999 {
                slot = slot.opacity(icon_opacity);
            }
            slot
        });

        let pill_view = (pill_opacity > 0.01).then(|| {
            let lead_disc: Element = if self.any_agent_working && !self.static_snapshot {
                rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .center()
                    .child(WorkingOrb::new(OrbPhase::Thinking, theme.color(ThemeRole::Accent)).size(20.0))
                    .into_element()
            } else {
                rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(13.0))
                    .background(well_color(&theme))
                    .center()
                    .child(
                        Icon::new("background-tabs")
                            .size(IconSize::Regular)
                            .role(ThemeRole::Text),
                    )
                    .into_element()
            };
            let mut row = rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::px(collapsed_w))
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .padding(Gaps::new(0.0, 12.0, 0.0, 7.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(lead_disc)
                .child(
                    label()
                        .text(format!("Background Tabs · {}", self.total_count))
                        .font_size(12.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1),
                );
            if pill_opacity < 0.999 {
                row = row.offset_x(-6.0 * (1.0 - pill_t)).opacity(pill_opacity);
            }
            row
        });

        let inner = rect()
            .width(Size::fill())
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .corner_radius(CornerRadius::new_all(TOP_ISLAND_HEIGHT / 2.0))
            .overflow(Overflow::Clip)
            .background(if pill_t > 0.01 { hover_bg } else { Color::TRANSPARENT })
            .maybe_child(icon_view)
            .maybe_child(pill_view);

        let glass = floating_card_glass(Corners::Capsule)
            .width(Size::px(animated_w))
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .pressed_by(liquid.press())
            .child(inner);

        let outer = liquid.attach(
            rect()
                .width(Size::px(animated_w))
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(glass),
            Some(feedback),
        );

        KitTooltip::new(if self.rail_collapsed {
            "Show Background Tabs cards"
        } else {
            "Hide Background Tabs cards"
        })
        .child(outer)
        .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn owner_island_target_width(owner: &SelectedOwnerDisplay) -> f32 {
    let can_open = owner.conversation_exists && owner.conversation_id.is_some();
    let agent_chars = owner.agent_name.as_deref().map_or(5, |name| name.chars().count());
    let run_chars = owner.run_title.as_deref().map_or(0, |title| title.chars().count());
    // Left/right padding (16) + leading 26 px disc + 8 px gap + optional trailing 8 px gap & 24 px chat circle.
    let chrome = if can_open { 82.0 } else { 54.0 };
    let text_w = (agent_chars as f32 * 6.8).max(run_chars as f32 * 5.8) + 8.0;
    (chrome + text_w).clamp(168.0, 268.0)
}

/// Separated floating Liquid Glass agent ownership capsule in the top row.
#[derive(Clone, PartialEq)]
struct OwnerGlassIsland {
    owner: SelectedOwnerDisplay,
    state: BackgroundTabsViewState,
    width: f32,
    presence: f32,
    interactive: bool,
    static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for OwnerGlassIsland {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for OwnerGlassIsland {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let state = self.state;

        let conv_id = self.owner.conversation_id;
        let can_open = self.interactive && self.owner.is_agent && self.owner.conversation_exists && conv_id.is_some();
        let feedback = use_interactive_feedback(can_open);
        let liquid = use_liquid_press(can_open);
        if !can_open {
            liquid.press().release();
        }
        let animated_w = self.width.max(TOP_ISLAND_HEIGHT);

        let agent_id = self.owner.agent_id.clone().unwrap_or_default();
        let agent_name = self.owner.agent_name.clone().unwrap_or_else(|| "Agent".to_string());
        let run_title = self.owner.run_title.clone().unwrap_or_default();

        let disc_bg = if self.owner.needs_attention {
            vivid.busy.to_color()
        } else if let Some(accent) = self.owner.agent_color {
            Color::from_argb(48, accent.r(), accent.g(), accent.b())
        } else {
            well_color(&theme)
        };
        let disc_content: Element = if self.owner.is_driving && !self.static_snapshot {
            WorkingOrb::new(
                OrbPhase::Thinking,
                self.owner.agent_color.unwrap_or_else(|| theme.color(ThemeRole::Accent)),
            )
            .size(18.0)
            .into_element()
        } else if self.owner.needs_attention {
            Icon::new("warning")
                .size(IconSize::Regular)
                .color(vivid.ink.to_color())
                .into_element()
        } else {
            agent_logo_element(&agent_id, 15.0, !self.owner.conversation_exists)
        };

        let hover_wash = if can_open {
            feedback.background(
                Color::TRANSPARENT,
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
            )
        } else {
            Color::TRANSPARENT
        };

        let inner_row = rect()
            .width(Size::fill())
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .padding(Gaps::new(0.0, 9.0, 0.0, 7.0))
            .corner_radius(CornerRadius::new_all(TOP_ISLAND_HEIGHT / 2.0))
            .overflow(Overflow::Clip)
            .background(hover_wash)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(13.0))
                    .background(disc_bg)
                    .center()
                    .child(disc_content),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(0.5)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(agent_name)
                            .font_size(11.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .maybe_child((!run_title.is_empty()).then(|| {
                        label()
                            .width(Size::fill())
                            .text(run_title)
                            .font_size(10.5)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                    })),
            )
            .maybe_child(can_open.then(|| {
                rect()
                    .width(Size::px(24.0))
                    .height(Size::px(24.0))
                    .corner_radius(CornerRadius::new_all(12.0))
                    .background(plate_color(&theme, Plate::Rest))
                    .center()
                    .child(Icon::new("chat").size(IconSize::Small).role(ThemeRole::Text))
            }));

        let glass = floating_card_glass(Corners::Capsule)
            .width(Size::px(animated_w))
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .presence(self.presence)
            .pressed_by(liquid.press())
            .child(inner_row);

        let outer = liquid.attach(
            rect()
                .width(Size::px(animated_w))
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .cursor(if can_open {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    if let Some(cid) = conv_id
                        && can_open
                    {
                        e.stop_propagation();
                        core.invoke_or_log(Command::AgentSwitchConversation { conversation_id: cid });
                        core.invoke_or_log(Command::PanelOpen {
                            panel_id: SidePanelId::new(AGENT_PANEL_ID),
                            focus: true,
                        });
                        state.close();
                    }
                })
                .child(glass),
            can_open.then_some(feedback),
        );

        KitTooltip::new(if can_open {
            "Open owning agent chat"
        } else {
            "Opened by an ended agent run"
        })
        .enabled(self.owner.is_agent)
        .child(outer)
        .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Big Glance-inspired floating rounded live page card (`18 px` corners), or sculpted Control Center floating Liquid
/// Glass cards for the empty launch hub and sleeping-tab wake view.
#[derive(Clone, PartialEq)]
pub struct BackgroundTabsPageCard {
    pub state: BackgroundTabsViewState,
    pub selected_tab: Option<Tab>,
    pub selected_unloaded: bool,
    pub owner: Option<SelectedOwnerDisplay>,
    pub ordered_ids: Vec<TabId>,
    pub mode: PaneMode,
    pub static_snapshot: bool,
    pub presence: f32,
}

impl Component for BackgroundTabsPageCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let backdrop_theme = use_theme();
        let vivid = use_vivid();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let page_ctx = try_consume_context::<PageSurfaceContext>();
        let drag_ctx = try_use_drag_context();
        let stage_bounds = use_hook(|| std::rc::Rc::new(std::cell::Cell::new(None::<RectBounds>)));
        use_drop({
            let drag_ctx = drag_ctx.clone();
            move || {
                if let Some(ref dnd) = drag_ctx {
                    dnd.register_background_tab_pane(None);
                    dnd.register_background_tabs_stage(None);
                }
            }
        });
        let state = self.state;
        let empty_focus = use_focus(state.empty_input_a11y_id);
        let empty_focused = empty_focus().is_focused();
        let mut empty_autofill_suppressed = use_state(|| false);
        let mut empty_caret_request = use_state(|| None::<usize>);
        let mut empty_prev_typed = use_state(|| state.empty_url_input.peek().clone());
        let mut empty_highlighted = use_state(|| None::<usize>);
        let mut empty_last_query = use_state(|| state.empty_url_input.peek().clone());
        let mut empty_last_suggest = use_state(String::new);
        let empty_suggest_seq = use_hook(|| std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)));

        let tab_switch_motion = core.read_slices(SliceMask::LAYOUT).layout.tab_switch_motion;
        let active_profile = core.read_slices(SliceMask::PROFILES).profile_manager.active().cloned();
        let current_tab_id = self.selected_tab.as_ref().map(|t| t.id);
        let current_view_id = self.selected_tab.as_ref().and_then(|t| t.view_id);
        let is_crashed = current_tab_id.is_some_and(|tid| {
            core.read_slices(SliceMask::TABS)
                .tab_crash_overlays
                .get(&tid)
                .is_some_and(|overlay| overlay.active)
        });

        let card_bg = match theme.scheme {
            ResolvedScheme::Light => Color::from_rgb(255, 255, 255),
            ResolvedScheme::Dark => Color::from_rgb(20, 21, 26),
        };

        // Empty state (0 background tabs) OR a freshly created blank background tab (`about:newtab` / `about:blank`):
        // shows Zendia's logo in its glass bowl right at the center (matching the main new tab, with no customizations)
        // plus a floating Liquid Glass search/URL capsule with full inline & dropdown autocomplete underneath.
        let is_blank_selected = self.selected_tab.as_ref().is_some_and(|t| {
            !self.selected_unloaded && (t.url.is_empty() || t.url == "about:newtab" || t.url == "about:blank")
        });
        let is_live_surface = self.mode == PaneMode::Live
            && current_tab_id.is_some()
            && !is_blank_selected
            && !self.selected_unloaded
            && !is_crashed
            && current_view_id.is_some();

        // Keep DragContextState in sync across tab switches, sleep/wake transitions, and resizes so OS file drops
        // always target the currently visible background tab (and never leak through to the main window behind it).
        if let Some(ref dnd) = drag_ctx {
            if let Some(bounds) = stage_bounds.get() {
                if is_live_surface && let Some(tab_id) = current_tab_id {
                    dnd.register_background_tab_pane(Some(PagePaneDropRect {
                        tab_id,
                        view_id: current_view_id,
                        bounds,
                    }));
                } else {
                    dnd.register_background_tabs_stage(Some((bounds, current_tab_id)));
                }
            } else {
                dnd.register_background_tab_pane(None);
                dnd.register_background_tabs_stage(None);
            }
        }
        let stage_drop_hint = drag_ctx.as_ref().and_then(|dnd| dnd.hovered_background_stage());
        let on_stage_sized = {
            let drag_ctx = drag_ctx.clone();
            let stage_bounds = std::rc::Rc::clone(&stage_bounds);
            move |e: Event<SizedEventData>| {
                let bounds = RectBounds::from_area(e.area);
                stage_bounds.set(Some(bounds));
                if let Some(ref dnd) = drag_ctx {
                    if is_live_surface && let Some(tab_id) = current_tab_id {
                        dnd.register_background_tab_pane(Some(PagePaneDropRect {
                            tab_id,
                            view_id: current_view_id,
                            bounds,
                        }));
                    } else {
                        dnd.register_background_tabs_stage(Some((bounds, current_tab_id)));
                    }
                }
            }
        };
        let stage_drop_overlay = |hint: String, radius: f32| {
            let accent = theme.color(ThemeRole::Accent);
            rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .corner_radius(CornerRadius::new_all(radius))
                .interactive(Interactive::No)
                .border(
                    Border::new()
                        .width(2.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(accent.with_a(180)),
                )
                .child(
                    rect()
                        .position(Position::new_absolute().left(0.0).bottom(24.0))
                        .width(Size::percent(100.0))
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::center())
                        .cross_align(Alignment::center())
                        .interactive(Interactive::No)
                        .child(
                            surface_glass(999.0)
                                .variant(GlassVariant::Default)
                                .elevated(true)
                                .optical(true)
                                .adaptive(false)
                                .pops_in(false)
                                .child(
                                    rect()
                                        .padding(Gaps::new(7.0, 14.0, 7.0, 14.0))
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(8.0)
                                        .child(Icon::new("downloads").size(IconSize::Regular).role(ThemeRole::Accent))
                                        .child(
                                            label()
                                                .text(hint)
                                                .font_size(12.5)
                                                .font_weight(FontWeight::MEDIUM)
                                                .color(theme.color(ThemeRole::Text)),
                                        ),
                                ),
                        ),
                )
        };
        let blank_tab_focus_key = (is_blank_selected && !self.static_snapshot)
            .then(|| self.selected_tab.as_ref().map(|t| t.id.0))
            .flatten();
        use_side_effect_with_deps(&blank_tab_focus_key, move |tid| {
            if tid.is_some() {
                state.empty_input_a11y_id.request_focus();
            }
        });

        // Main-tab-style directional vertical slide + fade when switching between background tabs in rail order.
        let motion_enabled = tab_switch_motion && !reduce_motion && !self.static_snapshot;
        let mut last_tab = use_state(|| current_tab_id);
        let mut last_switch = use_state(|| None::<Instant>);
        let mut slide = use_state(|| (0u64, 0.0f32));
        let mut pending_slide = use_state(|| None::<(u64, f32, Instant)>);

        if *last_tab.peek() != current_tab_id {
            let now = Instant::now();
            let repeat = last_switch
                .peek()
                .is_some_and(|at| now.duration_since(at) < motion::TAB_REPEAT);
            let previous = *last_tab.peek();
            pending_slide.set_if_modified(None);
            if motion_enabled
                && !repeat
                && let (Some(from), Some(to)) = (previous, current_tab_id)
                && let (Some(from_idx), Some(to_idx)) = (
                    self.ordered_ids.iter().position(|id| *id == from),
                    self.ordered_ids.iter().position(|id| *id == to),
                )
                && from_idx != to_idx
            {
                let direction = if to_idx > from_idx { 1.0 } else { -1.0 };
                let needs_paint_wait = self.mode == PaneMode::Live
                    && !self.selected_unloaded
                    && !is_blank_selected
                    && !is_crashed
                    && current_view_id.is_some_and(|vid| {
                        !crate::frames::has_presented_frame(vid)
                            && page_ctx
                                .as_ref()
                                .is_some_and(|ctx| ctx.surfaces().peek().get(&vid).is_none_or(|s| !s.has_frame))
                    });
                if needs_paint_wait && let Some(vid) = current_view_id {
                    let started_at = now;
                    pending_slide.set(Some((vid, direction, started_at)));
                    spawn(async move {
                        timer(motion::TAB_PENDING).await;
                        if pending_slide
                            .peek()
                            .is_some_and(|(id, _, at)| id == vid && at == started_at)
                        {
                            pending_slide.set(None);
                        }
                    });
                } else {
                    let seq = slide.peek().0 + 1;
                    slide.set((seq, direction));
                }
            }
            last_switch.set(Some(now));
            last_tab.set(current_tab_id);
        }

        let current_pending = *pending_slide.read();
        if let Some((target_vid, direction, started_at)) = current_pending
            && let Some(ctx) = &page_ctx
        {
            let has_frame = crate::frames::has_presented_frame(target_vid)
                || ctx
                    .surfaces()
                    .read()
                    .get(&target_vid)
                    .is_some_and(|surface| surface.has_frame);
            if has_frame {
                pending_slide.set(None);
                if started_at.elapsed() <= motion::TAB_PENDING {
                    let seq = slide.peek().0 + 1;
                    slide.set((seq, direction));
                }
            }
        }

        let (slide_seq, slide_direction) = *slide.read();
        let slide_anim = use_animation_with_dependencies(&slide_seq, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::TAB_SLIDE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let fade_anim = use_animation_with_dependencies(&slide_seq, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(motion::TAB_FADE_FROM, 1.0)
                .duration(motion::TAB_FADE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let raw_slide_t = slide_anim.get().value().clamp(0.0, 1.0);
        let raw_fade_t = fade_anim.get().value().clamp(0.0, 1.0);
        let slide_t = if motion_enabled { raw_slide_t } else { 1.0 };
        let slide_offset = slide_direction * motion::TAB_SLIDE_PX * (1.0 - slide_t);
        let slide_opacity = if motion_enabled { raw_fade_t } else { 1.0 };
        if self.selected_tab.is_none() || is_blank_selected {
            let target_tab_id = self.selected_tab.as_ref().map(|t| t.id);
            let empty_query = state.empty_url_input.read().clone();
            let empty_typing = empty_focused && !empty_query.trim().is_empty();

            if empty_typing && *empty_last_suggest.peek() != empty_query {
                empty_last_suggest.set(empty_query.clone());
                let mine = empty_suggest_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                let seq_ref = std::sync::Arc::clone(&empty_suggest_seq);
                let fetch_core = core.clone();
                let q = empty_query.clone();
                spawn(async move {
                    timer(std::time::Duration::from_millis(BG_SUGGESTIONS_DEBOUNCE_MS)).await;
                    if seq_ref.load(std::sync::atomic::Ordering::Relaxed) == mine {
                        fetch_core.invoke_or_log(Command::SearchSuggestionsFetch {
                            query: q,
                            filter: AddressBarFilter::All,
                        });
                    }
                });
            }

            let empty_autocomplete = if empty_typing {
                // Subscribe only to autocomplete-relevant slices while actively typing so async
                // `SearchSuggestionsChanged` updates render immediately without unrelated churn.
                let model = core.read_slices(
                    SliceMask::TABS
                        | SliceMask::SPACES
                        | SliceMask::SETTINGS
                        | SliceMask::SUGGESTIONS
                        | SliceMask::LIBRARY
                        | SliceMask::PAGE,
                );
                query_background_autocomplete(
                    &model,
                    &empty_query,
                    !*empty_autofill_suppressed.read(),
                    BG_MAX_AUTOCOMPLETE_ROWS,
                )
            } else {
                Default::default()
            };

            let empty_ac_count = empty_autocomplete.results.len();
            if *empty_last_query.peek() != empty_query {
                empty_last_query.set(empty_query.clone());
                empty_highlighted.set(if empty_ac_count > 0 && empty_typing {
                    Some(0)
                } else {
                    None
                });
            }
            let empty_current_hl = empty_highlighted.read().filter(|&i| i < empty_ac_count);
            let empty_inline_suffix = (empty_typing && empty_current_hl == Some(0))
                .then(|| empty_autocomplete.autofill.as_ref().map(|af| af.suffix.clone()))
                .flatten();
            let empty_completed_text = empty_autocomplete.autofill.as_ref().map(|af| af.completed_text.clone());
            let empty_autofill_url = empty_autocomplete.autofill.as_ref().map(|af| af.url.clone());

            let core_open = core.clone();
            let mut empty_input = state.empty_url_input;
            let open_destination = {
                let core_open = core_open.clone();
                move |raw: String| {
                    let trimmed = raw.trim().to_string();
                    empty_input.set(String::new());
                    empty_prev_typed.set(String::new());
                    empty_highlighted.set_if_modified(None);
                    empty_autofill_suppressed.set_if_modified(false);
                    if let Some(tid) = target_tab_id {
                        if !trimmed.is_empty() {
                            core_open.invoke_or_log(Command::NavigationLoadUrl {
                                tab_id: Some(tid),
                                input: trimmed,
                            });
                        }
                    } else {
                        core_open.invoke_or_log(Command::BackgroundTabNew {
                            url: (!trimmed.is_empty()).then_some(trimmed),
                            open_ui: true,
                        });
                    }
                }
            };

            let empty_results_for_pick = empty_autocomplete.results.clone();
            let core_pick = core.clone();
            let mut open_from_pick = open_destination.clone();
            let pick_empty_result = move |idx: usize| {
                let Some(result) = empty_results_for_pick.get(idx) else {
                    return;
                };
                let action = {
                    let model = core_pick.model().peek();
                    action_for_result(&model, result)
                };
                match action {
                    Some(AutocompleteAction::SelectBackgroundTab(target)) => {
                        let mut input = state.empty_url_input;
                        input.set(String::new());
                        empty_prev_typed.set(String::new());
                        empty_highlighted.set_if_modified(None);
                        state.select(Some(target));
                    }
                    Some(AutocompleteAction::NavigateUrl(target_url)) => {
                        open_from_pick(target_url);
                    }
                    None => {}
                }
            };
            let mut pick_empty_submit = pick_empty_result.clone();
            let mut pick_empty_click = pick_empty_result.clone();
            let mut open_submit_fallback = open_destination.clone();
            let mut open_btn = open_destination.clone();
            let empty_autofill_btn_url = empty_autofill_url.clone();

            let mut empty_text_accept = state.empty_url_input;
            let empty_dropdown =
                (empty_typing && !empty_autocomplete.results.is_empty()).then(|| AutocompleteDropdown {
                    results: empty_autocomplete.results.clone(),
                    highlighted: empty_current_hl,
                    top_offset: EMPTY_SEARCH_HEIGHT + 10.0,
                    on_select: EventHandler::new(move |idx: usize| pick_empty_click(idx)),
                    on_hover: EventHandler::new(move |idx: usize| empty_highlighted.set_if_modified(Some(idx))),
                    key: DiffKey::from(&"bg-empty-url-autocomplete"),
                });

            let search_capsule = rect()
                .width(Size::px(EMPTY_SEARCH_WIDTH))
                .height(Size::px(EMPTY_SEARCH_HEIGHT))
                .child(
                    floating_card_glass(Corners::Capsule)
                        .width(Size::px(EMPTY_SEARCH_WIDTH))
                        .height(Size::px(EMPTY_SEARCH_HEIGHT))
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::px(EMPTY_SEARCH_HEIGHT))
                                .padding(Gaps::new(0.0, 8.0, 0.0, 18.0))
                                .corner_radius(CornerRadius::new_all(EMPTY_SEARCH_HEIGHT / 2.0))
                                .border(focus_ring_border(
                                    empty_focused,
                                    &theme,
                                    Border::new().width(0.0).fill(Color::TRANSPARENT),
                                ))
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::center())
                                .spacing(12.0)
                                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                                .child(Icon::new("search").size(IconSize::Large).role(ThemeRole::TextMuted))
                                .child(
                                    rect().width(Size::flex(1.0)).font_size(15.0).child(
                                        TextField::new(state.empty_url_input)
                                            .a11y_id(state.empty_input_a11y_id)
                                            .caret_request(empty_caret_request)
                                            .inline_completion(empty_inline_suffix)
                                            .on_inline_completion(move |accepted: bool| {
                                                if accepted {
                                                    if let Some(completed) = &empty_completed_text {
                                                        empty_prev_typed.set(completed.clone());
                                                        empty_text_accept.set(completed.clone());
                                                        empty_caret_request.set(Some(completed.len()));
                                                        empty_autofill_suppressed.set_if_modified(false);
                                                    }
                                                } else {
                                                    empty_autofill_suppressed.set_if_modified(true);
                                                }
                                            })
                                            .on_change(move |next: String| {
                                                let prev = empty_prev_typed.peek().clone();
                                                let was_deletion = next.is_empty()
                                                    || (next.len() < prev.len() && prev.starts_with(&next));
                                                empty_prev_typed.set(next);
                                                empty_autofill_suppressed.set_if_modified(was_deletion);
                                            })
                                            .on_blur(move |_| {
                                                empty_highlighted.set_if_modified(None);
                                            })
                                            .placeholder("Search or enter address")
                                            .width(Size::fill())
                                            .padding(Gaps::new(6.0, 2.0, 6.0, 2.0))
                                            .color(theme.color(ThemeRole::Text))
                                            .placeholder_color(theme.color(ThemeRole::TextMuted))
                                            .on_submit(move |val: String| {
                                                let hl = *empty_highlighted.peek();
                                                if let Some(idx) = hl
                                                    && idx < empty_ac_count
                                                {
                                                    if idx == 0
                                                        && let Some(ref af_url) = empty_autofill_url
                                                    {
                                                        open_submit_fallback(af_url.clone());
                                                        return;
                                                    }
                                                    pick_empty_submit(idx);
                                                    return;
                                                }
                                                open_submit_fallback(val);
                                            })
                                            .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                                                let accel = e.modifiers.contains(Modifiers::CONTROL)
                                                    || e.modifiers.contains(Modifiers::META);
                                                let shift = e.modifiers.contains(Modifiers::SHIFT);
                                                if accel && shift && e.code == Code::KeyB {
                                                    return false;
                                                }
                                                if empty_ac_count > 0 {
                                                    if e.key == Key::Named(NamedKey::ArrowDown)
                                                        || (e.modifiers == Modifiers::CONTROL && e.code == Code::KeyN)
                                                    {
                                                        e.stop_propagation();
                                                        e.prevent_default();
                                                        let cur = *empty_highlighted.peek();
                                                        empty_highlighted.set(step_highlight(cur, empty_ac_count, 1));
                                                        return false;
                                                    }
                                                    if e.key == Key::Named(NamedKey::ArrowUp)
                                                        || (e.modifiers == Modifiers::CONTROL && e.code == Code::KeyP)
                                                    {
                                                        e.stop_propagation();
                                                        e.prevent_default();
                                                        let cur = *empty_highlighted.peek();
                                                        empty_highlighted.set(step_highlight(cur, empty_ac_count, -1));
                                                        return false;
                                                    }
                                                }
                                                match &e.key {
                                                    Key::Named(NamedKey::Tab) => false,
                                                    Key::Named(NamedKey::Escape) => {
                                                        e.stop_propagation();
                                                        e.prevent_default();
                                                        empty_highlighted.set_if_modified(None);
                                                        state.empty_input_a11y_id.request_unfocus();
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
                                .child(EmptySearchSubmitButton {
                                    on_press: EventHandler::new(move |_| {
                                        if *empty_highlighted.peek() == Some(0)
                                            && let Some(ref af_url) = empty_autofill_btn_url
                                        {
                                            open_btn(af_url.clone());
                                            return;
                                        }
                                        let raw = state.empty_url_input.peek().clone();
                                        open_btn(raw);
                                    }),
                                    key: DiffKey::from(&"bg-empty-go"),
                                }),
                        ),
                )
                .maybe_child(empty_dropdown);

            let mut blank_stage = rect()
                .width(Size::fill())
                .height(Size::fill())
                .on_sized(on_stage_sized)
                .center()
                .child(
                    rect()
                        .cross_align(Alignment::center())
                        .spacing(22.0)
                        .child(
                            ProfileLogoCradle::new(active_profile)
                                .size(100.0)
                                .static_snapshot(self.static_snapshot),
                        )
                        .child(
                            label()
                                .text(if target_tab_id.is_some() {
                                    "Background Tab"
                                } else {
                                    "Background Tabs"
                                })
                                .font_size(30.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(backdrop_theme.color(ThemeRole::Text))
                                .max_lines(1),
                        )
                        .child(
                            rect()
                                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                                .child(search_capsule),
                        ),
                )
                .maybe_child(stage_drop_hint.map(|hint| stage_drop_overlay(hint, BG_PAGE_CARD_RADIUS)));
            if slide_offset.abs() > 0.01 {
                blank_stage = blank_stage.offset_y(slide_offset);
            }
            return blank_stage.into_element();
        }

        let Some(tab) = &self.selected_tab else {
            return rect().into_element();
        };

        let tab_id = tab.id;

        // RAM-safe sleeping tab card: sculpted separated floating Liquid Glass card over the blurred backdrop.
        if self.selected_unloaded {
            let core_wake = core.clone();
            let core_promote = core.clone();
            let host = display_host(&tab.url);

            let sleep_card = floating_card_glass(Corners::Fixed(HERO_CARD_RADIUS))
                .width(Size::px(430.0))
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(26.0, 26.0, 24.0, 26.0))
                        .cross_align(Alignment::center())
                        .spacing(12.0)
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            rect()
                                .width(Size::px(60.0))
                                .height(Size::px(60.0))
                                .center()
                                .child(
                                    TabFavicon::new(tab.favicon_image.clone(), tab.favicon.clone())
                                        .tile(56.0, 28.0, 28.0)
                                        .faded(true),
                                )
                                .child(
                                    rect()
                                        .position(Position::new_absolute().right(0.0).bottom(0.0))
                                        .width(Size::px(24.0))
                                        .height(Size::px(24.0))
                                        .corner_radius(CornerRadius::new_all(12.0))
                                        .background(vivid.busy.to_color())
                                        .center()
                                        .child(
                                            Icon::new("sleeping-tab")
                                                .size(IconSize::Small)
                                                .color(vivid.ink.to_color()),
                                        ),
                                ),
                        )
                        .child(
                            label()
                                .text(tab.display_title())
                                .font_size(17.0)
                                .font_weight(FontWeight::BOLD)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(2)
                                .text_align(TextAlign::Center),
                        )
                        .child(
                            label()
                                .text(format!("{host}  ·  Sleeping to save memory"))
                                .font_size(12.5)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            rect()
                                .margin(Gaps::new(6.0, 0.0, 0.0, 0.0))
                                .direction(Direction::Horizontal)
                                .spacing(10.0)
                                .child(
                                    CapsuleButton::new("Wake Tab", move |_| {
                                        core_wake.invoke_or_log(Command::BackgroundTabWake { tab_id });
                                    })
                                    .icon("wake-tab")
                                    .primary(true),
                                )
                                .child(
                                    CapsuleButton::new("Move to Main", move |_| {
                                        core_promote.invoke_or_log(Command::BackgroundTabPromote { tab_id });
                                    })
                                    .icon("pop-out"),
                                ),
                        ),
                );

            let mut sleep_stage = rect()
                .width(Size::fill())
                .height(Size::fill())
                .on_sized(on_stage_sized)
                .center()
                .child(sleep_card)
                .maybe_child(stage_drop_hint.map(|hint| stage_drop_overlay(hint, BG_PAGE_CARD_RADIUS)));
            if slide_offset.abs() > 0.01 {
                sleep_stage = sleep_stage.offset_y(slide_offset);
            }
            return sleep_stage.into_element();
        }

        // Live interactive page surface inside the big Glance-inspired rounded floating stage card.
        let page_content: Element = if is_crashed {
            CrashOverlay::new(tab_id).into_element()
        } else {
            match self.mode {
                PaneMode::Live => PageSurface::for_tab(tab_id)
                    .key(tab_id.0)
                    .width(Size::fill())
                    .height(Size::fill())
                    .into_element(),
                PaneMode::Placeholder => PlaceholderPage {
                    title: tab.display_title(),
                    url: tab.url.clone(),
                }
                .into_element(),
            }
        };

        let is_driving = self.owner.as_ref().is_some_and(|o| o.is_driving);
        let driving_accent = self
            .owner
            .as_ref()
            .and_then(|o| o.agent_color)
            .unwrap_or_else(|| theme.color(ThemeRole::Accent));

        // The live page card itself holds no Glass, so fading smoothly with `self.presence * slide_opacity` is safe.
        let total_opacity = (self.presence * slide_opacity).clamp(0.0, 1.0);
        let drag_ctx_press = drag_ctx.clone();
        let mut live_card = rect()
            .width(Size::fill())
            .height(Size::fill())
            .corner_radius(CornerRadius::new_all(BG_PAGE_CARD_RADIUS))
            .overflow(Overflow::Clip)
            .background(card_bg)
            .border(plate_edge(&theme))
            .on_sized(on_stage_sized)
            .on_pointer_down(move |e: Event<PointerEventData>| {
                if e.button().is_none_or(|button| button == MouseButton::Left)
                    && let Some(ref dnd) = drag_ctx_press
                {
                    dnd.set_page_held();
                }
            })
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .child(page_content)
            .maybe_child(stage_drop_hint.map(|hint| stage_drop_overlay(hint, BG_PAGE_CARD_RADIUS)))
            .child(PageLoadBar {
                tab_id,
                left: 0.0,
                right: 0.0,
                top: 0.0,
                gap: 8.0,
                dim: false,
            })
            .child(
                AgentPageControlGlow::new(is_driving, driving_accent, BG_PAGE_CARD_RADIUS)
                    .layer_z(6)
                    .static_snapshot(self.static_snapshot),
            );
        if (total_opacity - 1.0).abs() > 0.001 {
            live_card = live_card.opacity(total_opacity);
        }
        if slide_offset.abs() > 0.01 {
            live_card = live_card.offset_y(slide_offset);
        }
        live_card.into_element()
    }
}

/// Visual tone for a standalone circular Liquid Glass action button.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CircleTone {
    Neutral,
    On,
    Busy,
    DangerHover,
}

/// Standalone `40x40` circular Liquid Glass action button (Control Center style) with tactile `use_liquid_press`.
#[derive(Clone, PartialEq)]
struct GlassCircleButton {
    icon: String,
    tooltip: &'static str,
    tone: CircleTone,
    active_anim: bool,
    event_trigger: u64,
    event_kind: IconEvent,
    disabled: bool,
    presence: f32,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for GlassCircleButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for GlassCircleButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        if !enabled {
            liquid.press().release();
        }
        let hovered = feedback.is_hovered();
        let on_press = self.on_press.clone();

        let (disc_bg, glyph_color) = match self.tone {
            CircleTone::On => (vivid.on.to_color(), vivid.ink.to_color()),
            CircleTone::Busy => (vivid.busy.to_color(), vivid.ink.to_color()),
            CircleTone::DangerHover if hovered && enabled => (vivid.danger.to_color(), Color::WHITE),
            CircleTone::Neutral | CircleTone::DangerHover => (
                feedback.background(
                    Color::TRANSPARENT,
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ),
                theme.color(if enabled { ThemeRole::Text } else { ThemeRole::TextMuted }),
            ),
        };

        let anim = if self.active_anim {
            IconAnimation::Activity(true)
        } else if self.event_trigger > 0 {
            IconAnimation::Event {
                trigger: self.event_trigger,
                event: self.event_kind,
            }
        } else {
            IconAnimation::Still
        };

        let mut content = rect()
            .width(Size::px(TOP_ISLAND_HEIGHT))
            .height(Size::px(TOP_ISLAND_HEIGHT))
            .center()
            .child(
                rect()
                    .width(Size::px(30.0))
                    .height(Size::px(30.0))
                    .corner_radius(CornerRadius::new_all(15.0))
                    .background(disc_bg)
                    .center()
                    .child(
                        AnimatedIcon::new(self.icon.clone())
                            .size(IconSize::Regular)
                            .color(glyph_color)
                            .animation(anim),
                    ),
            );
        if !enabled {
            content = content.opacity(0.45);
        }

        let glass = floating_card_glass(Corners::Capsule)
            .size(TOP_ISLAND_HEIGHT, TOP_ISLAND_HEIGHT)
            .pressed_by(liquid.press())
            .presence(self.presence)
            .child(content);

        let outer = liquid.attach(
            rect()
                .width(Size::px(TOP_ISLAND_HEIGHT))
                .height(Size::px(TOP_ISLAND_HEIGHT))
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled {
                        on_press.call(());
                    }
                })
                .child(glass),
            enabled.then_some(feedback),
        );

        KitTooltip::new(self.tooltip).child(outer).into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Icon button nested inside a floating Liquid Glass capsule or split-pill segment, taking custom concentric
/// corner radii so outer split-pill buttons hug their capsule curvature cleanly.
#[derive(Clone, PartialEq)]
struct CapsuleInnerIconButton {
    icon: String,
    tooltip: &'static str,
    tone: CircleTone,
    size: f32,
    corners: CornerRadius,
    event_trigger: u64,
    event_kind: IconEvent,
    disabled: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for CapsuleInnerIconButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CapsuleInnerIconButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let hovered = feedback.is_hovered();
        let on_press = self.on_press.clone();

        let (bg, glyph_color) = match self.tone {
            CircleTone::On => (vivid.on.to_color(), vivid.ink.to_color()),
            CircleTone::Busy => (vivid.busy.to_color(), vivid.ink.to_color()),
            CircleTone::DangerHover if hovered && enabled => (vivid.danger.to_color(), Color::WHITE),
            CircleTone::Neutral | CircleTone::DangerHover => (
                if enabled {
                    feedback.background(
                        Color::TRANSPARENT,
                        plate_color(&theme, Plate::Hover),
                        plate_color(&theme, Plate::Open),
                    )
                } else {
                    Color::TRANSPARENT
                },
                theme.color(if enabled { ThemeRole::Text } else { ThemeRole::TextMuted }),
            ),
        };
        let anim = if self.event_trigger > 0 {
            IconAnimation::Event {
                trigger: self.event_trigger,
                event: self.event_kind,
            }
        } else {
            IconAnimation::Still
        };
        let press_scale = feedback.scale();

        let mut btn = rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .corner_radius(self.corners)
            .background(bg)
            .center()
            .cursor(if enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if enabled {
                    on_press.call(());
                }
            })
            .child(
                AnimatedIcon::new(self.icon.clone())
                    .size(IconSize::Regular)
                    .color(glyph_color)
                    .animation(anim),
            );
        if !enabled {
            btn = btn.opacity(0.35);
        }
        if (press_scale - 1.0).abs() > 0.001 {
            btn = btn.scale((press_scale, press_scale));
        }

        KitTooltip::new(self.tooltip).child(btn).into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Circular submit button embedded at the end of the empty-state floating Liquid Glass search capsule.
#[derive(Clone, PartialEq)]
struct EmptySearchSubmitButton {
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for EmptySearchSubmitButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for EmptySearchSubmitButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let hovered = feedback.is_hovered();
        let pressed = feedback.is_pressed();
        let on_press = self.on_press.clone();

        let (bg, fg) = if hovered || pressed {
            (vivid.on.to_color(), vivid.ink.to_color())
        } else {
            (plate_color(&theme, Plate::Open), theme.color(ThemeRole::Text))
        };
        let press_scale = feedback.scale();

        let mut btn = rect()
            .width(Size::px(34.0))
            .height(Size::px(34.0))
            .corner_radius(CornerRadius::new_all(17.0))
            .background(bg)
            .border(plate_edge(&theme))
            .center()
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(feedback.on_pointer_down())
            .on_global_pointer_up(feedback.on_pointer_up())
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(Icon::new("go").size(IconSize::Regular).color(fg));
        if (press_scale - 1.0).abs() > 0.001 {
            btn = btn.scale((press_scale, press_scale));
        }

        KitTooltip::new("Open in Background Tabs").child(btn).into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
