/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Toolbar surfaces: contributed toolbar buttons, the address bar slot, window controls, and the top toolbar.

use crate::ui::chrome::address_bar::try_use_address_bar_state;
use crate::ui::chrome::layout::{
    ChromePalette, FLOATING_SPLIT_GAP, FLOATING_SPLIT_INNER_RADIUS, FLOATING_TOP_BAR_HEIGHT,
    FLOATING_TOP_BAR_SIDE_INSET, RESIZE_HANDLE_WIDTH, TOP_TOOLBAR_HEIGHT, ToolbarSlots, URL_BAR_HEIGHT_SINGLE,
    URL_BAR_HEIGHT_TOP, show_window_controls_in_top_bar,
};
use crate::ui::chrome::menus::{AnchorRect, open_extension_context_menu, try_use_menu_state};
use crate::ui::chrome::sidebar::state::try_use_sidebar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::Pressable;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{AnimatedIcon, Icon, IconAnimation, IconSize, KitTooltip, mix_color, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::{
    Glass, GlassMaterial, GlassTune, GlassVariant, use_glass_tokens, use_provide_glass_presence,
};
use crate::ui::page::download_arc::try_use_download_arc;
use crate::ui::panels::{active_agent_accent, try_use_dock_state};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use crate::ui::vim::explorer::is_explorer_active;
use crate::ui::vim::hints::hint_badge_for_corner;
use crate::ui::vim::toolbar_focus::{apply_toolbar_cursor_bg, apply_toolbar_cursor_border, is_toolbar_cursor};
use crate::ui::webchat::logos::parse_hex_color;
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::address_bar::display_url_for_sidebar;
use zendia_browser_core::chrome_actions::ChromeAction;
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::{BadgeTone, ContributionSource, ToolbarBadge, ToolbarItem, ToolbarItemKind};
use zendia_browser_core::focus::FocusTarget;
use zendia_browser_core::model::{ConversationStatus, ServiceId, ServiceStatus, SidebarSide};
use zendia_browser_core::modules::service_status_in;
use zendia_keymap::KeyTable;

/// Renders one contributed [`ToolbarItem`] from the core's toolbar model.
#[derive(Clone, PartialEq)]
pub struct ToolbarItemView {
    pub item: ToolbarItem,
    pub location: State<String>,
    pub location_a11y_id: AccessibilityId,
    pub compact_urlbar: bool,
    pub dense: bool,
    pub tight: bool,
    /// Styled concentrically inside a floating Liquid Glass compact top bar island.
    pub floating_bar: bool,
    /// Places the hover tooltip beside the button (used in vertical collapsed sidebar rails).
    pub beside_tooltip: bool,
    /// Collapses the `"Chat"` pill text label when the top bar is narrower than `720 px` (`TB-01`).
    pub hide_chat_label: bool,
    key: DiffKey,
}

impl KeyExt for ToolbarItemView {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ToolbarItemView {
    pub fn new(item: ToolbarItem, location: State<String>, location_a11y_id: AccessibilityId) -> Self {
        Self {
            item,
            location,
            location_a11y_id,
            compact_urlbar: false,
            dense: false,
            tight: false,
            floating_bar: false,
            beside_tooltip: false,
            hide_chat_label: false,
            key: DiffKey::None,
        }
    }

    pub fn floating_bar(mut self, floating: bool) -> Self {
        self.floating_bar = floating;
        self
    }

    pub fn beside_tooltip(mut self, beside: bool) -> Self {
        self.beside_tooltip = beside;
        self
    }

    pub fn compact_urlbar(mut self, compact: bool) -> Self {
        self.compact_urlbar = compact;
        self
    }

    pub fn dense(mut self, dense: bool) -> Self {
        self.dense = dense;
        self
    }

    pub fn tight(mut self, tight: bool) -> Self {
        self.tight = tight;
        self
    }

    pub fn hide_chat_label(mut self, hide: bool) -> Self {
        self.hide_chat_label = hide;
        self
    }
}

/// The library button, where downloads land.
const LIBRARY_ITEM_ID: &str = "builtin.library";
/// Side of the library button's animated icon.
const EXTENSIONS_ITEM_ID: &str = "builtin.extensions";
const CREATE_NEW_ITEM_ID: &str = "builtin.new_tab";

/// The icon of `item`, mirrored where the fork mirrors it for a sidebar on the right.
fn sided_icon(item: &ToolbarItem, sidebar_side: SidebarSide) -> String {
    match item.command.as_str() {
        "layout.toggle_compact_mode" if sidebar_side == SidebarSide::Right => "panel-right".to_string(),
        _ => item.icon.clone(),
    }
}

/// One row of the sidebar top row's `»` menu: an overflowed button's icon and name, as the fork lists them.
#[derive(Clone, PartialEq)]
pub struct OverflowMenuRow {
    pub item: ToolbarItem,
    /// Whether the menu holding this row is open.
    pub menu_open: State<bool>,
}

impl Component for OverflowMenuRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let sidebar_state = try_use_sidebar_state();
        let feedback = use_interactive_feedback(true);
        let feedback_liquid = use_liquid_press(true);
        let sidebar_side = core
            .read_slices(crate::ui::core_view::SliceMask::LAYOUT)
            .layout
            .sidebar_side;
        let icon = sided_icon(&self.item, sidebar_side);
        let item = self.item.clone();
        let mut menu_open = self.menu_open;

        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Fixed(0.0), Gaps::new(0.0, 16.0, 0.0, 16.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.item.title.clone())
                .width(Size::fill())
                .height(Size::px(34.0))
                .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .background(feedback.background(Color::TRANSPARENT, palette.surface_pill, palette.surface_pill_hover))
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    menu_open.set(false);
                    // The fork leaves the sidebar out under the pointer after Compact Mode is picked from this menu.
                    if item.command == "layout.toggle_compact_mode"
                        && !core.model().peek().layout.compact_mode
                        && let Some(state) = sidebar_state
                    {
                        let mut revealed = state.compact_revealed;
                        revealed.set_if_modified(true);
                    }
                    match Command::from_name_and_args(&item.command, &item.command_args) {
                        Ok(command) => {
                            core.invoke_or_log(command);
                        }
                        Err(error) => eprintln!("zendia: invalid toolbar command `{}`: {error}", item.command),
                    }
                })
                .child(Icon::new(icon).size(IconSize::Regular).role(ThemeRole::Text))
                .child(
                    label()
                        .text(self.item.title.clone())
                        .font_size(13.5)
                        .color(palette.text),
                ),
            Some(feedback),
        )
    }
}

fn is_profile_mark(item: &ToolbarItem) -> bool {
    item.id.as_str() == zendia_browser_core::profiles::MARK_ITEM_ID
}

/// Partitions single-toolbar sidebar top-row buttons into `(visible_start, visible_end, overflow)` so `Single + Right`
/// never crams 8 buttons into a narrow sidebar (`TB-02`).
pub fn partition_sidebar_top_row(
    start: &[ToolbarItem],
    end: &[ToolbarItem],
    has_window_controls: bool,
    sidebar_width: f32,
) -> (Vec<ToolbarItem>, Vec<ToolbarItem>, Vec<ToolbarItem>) {
    let inner_w = (sidebar_width - 14.0).max(80.0);
    let btn_step = 28.0;
    let controls_w = if has_window_controls {
        OVERFLOW_WINDOW_CONTROLS_RESERVE
    } else {
        0.0
    };
    let total_buttons = start.len() + end.len();
    if (total_buttons as f32 * btn_step + controls_w) <= inner_w {
        return (start.to_vec(), end.to_vec(), Vec::new());
    }

    // Reserve space for the `>>` overflow button (`24px`) plus window controls; keep app menu + back/forward visible
    // first and spill extra buttons (`sidebar_toggle`, `reload`, etc.) into the overflow popover like the fork.
    let budget = (inner_w - controls_w - 24.0).max(btn_step);
    let max_visible = (budget / btn_step).floor().max(1.0) as usize;

    let mut vis_start = Vec::new();
    let mut vis_end = Vec::new();
    let mut overflow = Vec::new();

    // Always keep the first start button (App Menu `...`) if present, and the mark that says whose window it is.
    let stays = |index: usize, item: &ToolbarItem| index == 0 || is_profile_mark(item);
    for (index, item) in start.iter().enumerate() {
        if stays(index, item) {
            vis_start.push(item.clone());
        }
    }
    let mut remaining = max_visible.saturating_sub(vis_start.len());

    // Prefer keeping back/forward navigation before secondary buttons.
    for item in end {
        if remaining > 0 {
            vis_end.push(item.clone());
            remaining -= 1;
        } else {
            overflow.push(item.clone());
        }
    }
    for (index, item) in start.iter().enumerate() {
        if stays(index, item) {
            continue;
        }
        if remaining > 0 {
            vis_start.push(item.clone());
            remaining -= 1;
        } else {
            overflow.push(item.clone());
        }
    }
    vis_start.sort_by_key(|item| start.iter().position(|other| other.id == item.id));

    (vis_start, vis_end, overflow)
}

impl Component for ToolbarItemView {
    fn render(&self) -> impl IntoElement {
        // The account item is the avatar button. Where it shows is the contribution's placement, like any item.
        if self.item.id.as_str() == "builtin.account" {
            return crate::ui::sync::AccountToolbarButton::new()
                .dense(self.dense)
                .tight(self.tight)
                .circular(self.floating_bar)
                .into_element();
        }
        if self.item.kind == ToolbarItemKind::UrlBar {
            return LocationBar {
                location: self.location,
                location_a11y_id: self.location_a11y_id,
                compact_sidebar: self.compact_urlbar,
                floating: self.floating_bar,
            }
            .into_element();
        }
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let menu_state = try_use_menu_state();
        let download_arc = try_use_download_arc();
        let dock_state = try_use_dock_state();
        let key_table = KeyTable::standard_shared();
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let landing_seq = if self.item.id.as_str() == LIBRARY_ITEM_ID {
            download_arc.map(|arc| *arc.landing_seq.read()).unwrap_or(0)
        } else {
            0
        };
        let landing_anim = use_animation_with_dependencies(&landing_seq, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(280))
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let landing_t = landing_anim.get().value().clamp(0.0, 1.0);
        let landing_scale = if landing_seq > 0 {
            1.0 + 0.22 * (4.0 * landing_t * (1.0 - landing_t))
        } else {
            1.0
        };

        let is_create_new = self.item.id.as_str() == CREATE_NEW_ITEM_ID;
        let create_new_open = is_create_new && menu_state.is_some_and(|state| *state.create_new_open.read());
        let create_rotate = use_animation_with_dependencies(&create_new_open, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 45.0) } else { (45.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::CREATE_NEW_ROTATE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let create_angle = if is_create_new {
            create_rotate.get().value()
        } else {
            0.0
        };

        let is_profile_item = is_profile_mark(&self.item);
        let is_chat_button = self.item.id.as_str() == "zendia.chat";
        let is_agents_button = self.item.id.as_str() == "zendia.agents";
        let is_webchat_button = self.item.id.as_str() == "zendia.webchat";
        let is_nav_command = matches!(
            self.item.command.as_str(),
            "navigation.back" | "navigation.forward" | "navigation.reload"
        );
        let is_compact_toggle = self.item.command == "layout.toggle_compact_mode";
        let extension_source_id = match &self.item.source {
            ContributionSource::Extension { extension_id } => Some(extension_id.clone()),
            _ => None,
        };
        let agent_open = dock_state.is_some_and(|ds| ds.is_agent_open());
        let agents_open = dock_state.is_some_and(|ds| ds.is_agents_open());
        let webchat_open = dock_state.is_some_and(|ds| ds.is_webchat_open());
        let static_snapshot = dock_state.is_some_and(|ds| *ds.freeze_motion.read());

        let footer_target = FocusTarget::SidebarFooter(self.item.id.clone());
        let toolbar_target = FocusTarget::ToolbarItem(self.item.id.clone());

        let (
            profile,
            active_tab_id,
            can_back,
            can_forward,
            is_loading,
            sidebar_side,
            chat_status_dot,
            webchat_status_dot,
            dynamic_tooltip,
            extension_paused,
            ext_info,
            off_here,
            agents_badge,
            focus_border,
            explorer_footer_focused,
            key_pointed,
            toolbar_cursor_here,
            footer_hint_badge,
        ) = {
            use crate::ui::core_view::SliceMask;
            let mut mask = SliceMask::VIM;
            if is_profile_item {
                mask |= SliceMask::PROFILES;
            }
            if is_chat_button || is_agents_button {
                mask |= SliceMask::PANELS | SliceMask::TABS;
            }
            if is_webchat_button {
                mask |= SliceMask::PANELS;
            }
            if is_nav_command {
                mask |= SliceMask::TABS;
            }
            if is_compact_toggle {
                mask |= SliceMask::LAYOUT;
            }
            if extension_source_id.is_some() {
                mask |= SliceMask::EXTENSIONS | SliceMask::PANELS | SliceMask::TABS;
            }
            let model = core.read_slices(mask);
            let profile = is_profile_item
                .then(|| model.profile_manager.active().cloned())
                .flatten();
            let active = (is_nav_command || is_chat_button).then(|| model.active_tab()).flatten();
            let ext_paused = extension_source_id.is_some()
                && !matches!(
                    service_status_in(&model.services, ServiceId::ExtensionServer),
                    ServiceStatus::Running
                );
            let ext_info = extension_source_id.as_ref().and_then(|id| {
                model
                    .extension(&zendia_browser_core::modules::ExtensionId::new(id.clone()))
                    .cloned()
            });
            let off_here = ext_info
                .as_ref()
                .and_then(|ext| crate::ui::extensions::sites::off_here(&model, ext));

            // TB-01: Scope Chat status dot strictly to the active tab's conversation while closed.
            let (chat_dot, chat_tip) = if is_chat_button {
                let server_running = model
                    .services
                    .iter()
                    .any(|s| s.service == ServiceId::AgentServer && matches!(s.status, ServiceStatus::Running));
                let tab_conv = active.and_then(|t| model.active_conversation_for_tab(t.id));
                let running = tab_conv.is_some_and(|c| {
                    matches!(
                        c.status,
                        ConversationStatus::Working | ConversationStatus::WaitingForUser
                    )
                });
                let unseen = tab_conv.is_some_and(|c| c.unseen);
                let agent_name = tab_conv
                    .and_then(|c| model.agent(&c.agent_id).map(|a| a.name.clone()))
                    .or_else(|| model.default_agent().map(|a| a.name.clone()))
                    .unwrap_or_else(|| "Your agent".to_string());
                let dot = if agent_open || !server_running || (!running && !unseen) {
                    None
                } else {
                    Some((active_agent_accent(&model, &theme), running))
                };
                let tip = if agent_open {
                    "Close chat".to_string()
                } else if running {
                    format!("{agent_name} is working. Open chat")
                } else if unseen {
                    format!("{agent_name} finished. Open chat")
                } else {
                    "Chat with your agent about this tab".to_string()
                };
                (dot, Some(tip))
            } else {
                (None, None)
            };

            // TB-02: Dynamic Agents tooltip & badge.
            let agents_tip =
                is_agents_button.then(|| zendia_browser_core::agent::agents_button_tooltip(&model, agents_open));
            let agents_badge = is_agents_button
                .then(|| zendia_browser_core::agent::agents_button_badge_for_state(&model, agents_open))
                .flatten();

            // TB-03: Site-colored Web chat status dot & dynamic tooltip while closed.
            let (wc_dot, wc_tip) = if is_webchat_button {
                let site = model.active_chat_site();
                let replying_site = model
                    .chat_sites
                    .iter()
                    .find(|s| model.webchat_site_status.get(&s.id).is_some_and(|st| st.replying));
                let unseen_site = model
                    .chat_sites
                    .iter()
                    .find(|s| model.webchat_site_status.get(&s.id).is_some_and(|st| st.unseen));
                let badge_site = replying_site.or(unseen_site).or(site);
                let site_color = badge_site
                    .map(|s| parse_hex_color(&s.accent_hex, theme.color(ThemeRole::Accent)))
                    .unwrap_or_else(|| theme.color(ThemeRole::Accent));
                let wc_replying = replying_site.is_some();
                let wc_unseen = unseen_site.is_some();
                let wc_pending = model.webchat_pending_prompt.is_some();
                let dot = if webchat_open || (!wc_replying && !wc_unseen && !wc_pending) {
                    None
                } else {
                    Some((site_color, wc_replying || (wc_pending && !wc_unseen)))
                };
                let tip = if webchat_open {
                    "Close web chat".to_string()
                } else if let Some(s) = replying_site {
                    format!("{} is replying…", s.name)
                } else if let Some(s) = unseen_site {
                    format!("{} replied", s.name)
                } else if let Some(s) = site {
                    format!("Chat with {} on the web", s.name)
                } else {
                    "Chat with ChatGPT, Claude, Gemini and more on the web".to_string()
                };
                (dot, Some(tip))
            } else {
                (None, None)
            };

            let profile_tip = profile.as_ref().map(|profile| format!("Profile: {}", profile.name));
            let base = if focus() == Focus::Keyboard {
                Border::new()
                    .width(1.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::FocusRing))
            } else {
                Border::new().width(0.0).fill(Color::TRANSPARENT)
            };
            let tb_border = apply_toolbar_cursor_border(base, &model, self.item.id.as_str(), &theme);
            let is_ex_foot = is_explorer_active(&model) && model.focus.is_cursor(&footer_target);
            let final_border = if is_ex_foot {
                Border::new()
                    .width(2.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.color(ThemeRole::ModeExplorer))
            } else {
                tb_border
            };
            let hint = hint_badge_for_corner(&model, &toolbar_target, &theme)
                .or_else(|| hint_badge_for_corner(&model, &footer_target, &theme));
            let tb_cursor = is_toolbar_cursor(&model, self.item.id.as_str());
            let key_pointed = is_ex_foot || tb_cursor;
            let sidebar_side = if is_compact_toggle {
                model.layout.sidebar_side
            } else {
                SidebarSide::Left
            };

            (
                profile,
                active.map(|tab| tab.id),
                active.is_some_and(|tab| tab.can_navigate_back),
                active.is_some_and(|tab| tab.can_navigate_forward),
                active.is_some_and(|tab| tab.is_loading),
                sidebar_side,
                chat_dot,
                wc_dot,
                chat_tip.or(agents_tip).or(wc_tip).or(profile_tip),
                ext_paused,
                ext_info,
                off_here,
                agents_badge,
                final_border,
                is_ex_foot,
                key_pointed,
                tb_cursor,
                hint,
            )
        };

        // The agent is at work (the chat button's dot says so): the agent icon's activity loop plays.
        let agent_working = chat_status_dot.as_ref().is_some_and(|(_, running)| *running);

        let effective_enabled = if extension_paused {
            true
        } else if !self.item.enabled {
            false
        } else {
            match self.item.command.as_str() {
                "navigation.back" => can_back,
                "navigation.forward" => can_forward,
                "navigation.reload" => active_tab_id.is_some(),
                _ => true,
            }
        };

        let feedback = use_interactive_feedback(effective_enabled);
        let feedback_liquid = use_liquid_press(effective_enabled);

        let effective_icon = match self.item.command.as_str() {
            // Reload becomes stop while the page loads, and morphs between them (IconGuide.md, section 6).
            "navigation.reload" if is_loading => "stop".to_string(),
            _ => sided_icon(&self.item, sidebar_side),
        };

        let is_app_menu = self.item.kind == ToolbarItemKind::AppMenu;
        let is_extensions_menu = self.item.id.as_str() == EXTENSIONS_ITEM_ID;
        let popup_open = (is_app_menu && menu_state.is_some_and(|state| *state.app_menu_open.read()))
            || (is_extensions_menu && menu_state.is_some_and(|state| *state.extensions_menu_open.read()))
            || (profile.is_some() && menu_state.is_some_and(|state| *state.profiles_open.read()))
            || create_new_open;
        let is_pressed = popup_open
            || (is_chat_button && agent_open)
            || (is_agents_button && agents_open)
            || (is_webchat_button && webchat_open);
        let is_zendia_capsule = self.item.id.as_str().starts_with("zendia.");

        let item = self.item.clone();
        let press_core = core.clone();
        let on_press = move |_: Event<PressEventData>| {
            if !effective_enabled {
                return;
            }
            // TB-03: Bottom `+` opens the Create New popup (New Space / Folder / Split / Tab) with 45° rotation.
            if is_create_new && let Some(state) = menu_state {
                state.toggle_create_new(None);
                return;
            }
            if item.command == "navigation.reload" && is_loading {
                press_core.invoke_or_log(Command::NavigationStop { tab_id: active_tab_id });
                return;
            }
            match Command::from_name_and_args(&item.command, &item.command_args) {
                Ok(command) => {
                    press_core.invoke_or_log(command);
                }
                Err(error) => {
                    eprintln!("zendia: invalid toolbar command `{}`: {error}", item.command);
                }
            }
        };

        let a11y_label = dynamic_tooltip
            .or_else(|| {
                off_here
                    .as_ref()
                    .map(|site| format!("{} is off on {site}", self.item.title))
            })
            .or_else(|| self.item.tooltip.clone())
            .unwrap_or_else(|| self.item.title.clone());
        let tooltip_shortcut = key_table
            .shortcut_for_command(&self.item.command)
            .map(|seq| seq.display_human());
        // Side-panel toggle buttons keep their dynamic "Close ..." tooltip while pressed, matching the fork;
        // popup-menu buttons hide their tooltip while the popup is open.
        let tooltip_enabled = effective_enabled && !popup_open;
        let active_press_fill = theme.rgba(ThemeRole::Text).with_alpha(0.26).to_color();

        if self.item.kind == ToolbarItemKind::PillButton {
            let (rest_bg, hover_bg) = if explorer_footer_focused {
                let focus_fill = theme.rgba(ThemeRole::ModeExplorer).with_alpha(0.30).to_color();
                (focus_fill, focus_fill)
            } else if is_pressed {
                (active_press_fill, active_press_fill)
            } else if self.floating_bar {
                (Color::TRANSPARENT, palette.surface_pill)
            } else {
                (palette.surface_pill, palette.surface_pill_hover)
            };
            let base_bg = feedback.background(rest_bg, hover_bg, active_press_fill);
            let bg = if toolbar_cursor_here {
                theme.rgba(ThemeRole::ModeToolbar).with_alpha(0.30).to_color()
            } else {
                base_bg
            };
            let pill_h = if self.tight {
                24.0
            } else if self.floating_bar {
                28.0
            } else {
                26.0
            };
            let hide_label = is_chat_button && self.hide_chat_label;
            let pill_pad = if hide_label {
                Gaps::new(0.0, 6.0, 0.0, 6.0)
            } else if self.tight {
                Gaps::new(0.0, 7.0, 0.0, 6.0)
            } else if self.floating_bar {
                Gaps::new(0.0, 8.0, 0.0, 7.0)
            } else {
                Gaps::new(0.0, 11.0, 0.0, 8.0)
            };
            let pill_item_id = self.item.id.as_str().to_string();
            let pill = feedback_liquid.attach(
                rect()
                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                    .child(feedback_liquid.lift_in(Corners::Capsule, pill_pad))
                    .a11y_id(a11y_id)
                    .a11y_focusable(effective_enabled)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(a11y_label.clone())
                    .height(Size::px(pill_h))
                    .padding(pill_pad)
                    .on_sized(move |e: Event<SizedEventData>| {
                        if let Some(state) = menu_state {
                            state.set_toolbar_item_anchor(&pill_item_id, AnchorRect::from_area(e.area));
                        }
                    })
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::center())
                    .spacing(if hide_label {
                        0.0
                    } else if self.tight {
                        3.5
                    } else {
                        6.0
                    })
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .border(focus_border)
                    .opacity(if effective_enabled { 1.0 } else { 0.4 })
                    .cursor(if effective_enabled {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(on_press)
                    .child(Icon::new(effective_icon).size(IconSize::Regular).role(ThemeRole::Text))
                    .maybe_child((!hide_label).then(|| {
                        label()
                            .text(self.item.title.clone())
                            .font_size(if self.tight { 11.0 } else { 12.0 })
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(palette.text)
                            .max_lines(1)
                            .max_width(Size::px(130.0))
                            .text_overflow(TextOverflow::Ellipsis)
                    }))
                    .maybe_child(footer_hint_badge),
                Some(feedback),
            );
            let pill_with_dot: Element = if let Some((dot_col, pulsing)) = chat_status_dot {
                // Anchor the 8px status dot at `top: -1px, right: -1px` of the pill via a 0-width trailing box so
                // Torin resolves its offset from the pill's own right edge rather than the toolbar row's width.
                rect()
                    .direction(Direction::Horizontal)
                    .height(Size::px(pill_h))
                    .cross_align(Alignment::center())
                    .child(pill)
                    .child(
                        rect()
                            .width(Size::px(0.0))
                            .height(Size::px(pill_h))
                            .interactive(Interactive::No)
                            .child(ToolbarPulseDot {
                                color: dot_col,
                                pulsing: pulsing && !static_snapshot,
                                left_offset: Some(-7.0),
                                key: DiffKey::from(&"chat-status-dot"),
                            }),
                    )
                    .into_element()
            } else {
                pill.into_element()
            };
            return KitTooltip::new(a11y_label)
                .beside(self.beside_tooltip)
                .maybe_shortcut(tooltip_shortcut)
                .enabled(tooltip_enabled)
                .pointed(key_pointed)
                .child(pill_with_dot)
                .into_element();
        }

        let button_width = if self.tight {
            20.0
        } else if self.dense {
            26.0
        } else {
            28.0
        };
        let button_height = if self.tight {
            24.0
        } else if self.dense {
            26.0
        } else {
            28.0
        };
        let icon_size = IconSize::Regular;
        let is_round = is_zendia_capsule || profile.is_some();
        let radius = if self.floating_bar || is_round { 999.0 } else { 6.0 };
        let lift_corners = if self.floating_bar || is_round {
            Corners::Capsule
        } else {
            Corners::Fixed(radius)
        };

        let bg = {
            let (rest, hover) = if explorer_footer_focused {
                let focus_fill = theme.rgba(ThemeRole::ModeExplorer).with_alpha(0.30).to_color();
                (focus_fill, focus_fill)
            } else if is_pressed {
                (active_press_fill, active_press_fill)
            } else if is_zendia_capsule && !self.floating_bar {
                (palette.surface_pill, palette.surface_pill_hover)
            } else {
                (Color::TRANSPARENT, palette.surface_pill)
            };
            let base = feedback.background(rest, hover, active_press_fill);
            if toolbar_cursor_here {
                theme.rgba(ThemeRole::ModeToolbar).with_alpha(0.30).to_color()
            } else {
                base
            }
        };

        let icon_role = if extension_paused {
            ThemeRole::Warning
        } else if effective_enabled {
            if self.floating_bar || is_zendia_capsule || feedback.is_hovered() || is_pressed {
                ThemeRole::Text
            } else {
                ThemeRole::TextMuted
            }
        } else {
            ThemeRole::TextMuted
        };

        let effective_badge = if is_agents_button {
            agents_badge
        } else if extension_paused {
            Some(ToolbarBadge {
                text: "II".to_string(),
                tone: BadgeTone::Warning,
            })
        } else {
            self.item.badge.clone()
        };

        let is_extension_item = ext_info.is_some();

        let badge: Option<Element> = effective_badge.map(|badge| {
            let (badge_bg, badge_fg) = if !extension_paused
                && let Some(ext) = &ext_info
                && let Some([r, g, b, a]) = ext.badge_bg
            {
                let bg = Color::from_argb(a, r, g, b);
                let fg = ext
                    .badge_fg
                    .map(|[fr, fg, fb, fa]| Color::from_argb(fa, fr, fg, fb))
                    .unwrap_or(Color::WHITE);
                (bg, fg)
            } else {
                match badge.tone {
                    BadgeTone::Neutral => (theme.color(ThemeRole::SurfaceRaised), theme.color(ThemeRole::Text)),
                    BadgeTone::Accent => (theme.color(ThemeRole::Accent), theme.color(ThemeRole::TextOnAccent)),
                    BadgeTone::Warning => (theme.color(ThemeRole::Warning), theme.color(ThemeRole::Ink)),
                    BadgeTone::Error => (theme.color(ThemeRole::Danger), Color::WHITE),
                }
            };
            if is_extension_item {
                // Compact Firefox/Zen `.toolbarbutton-badge` tucked cleanly inside the top-right corner of the button.
                rect()
                    .position(Position::new_absolute().top(1.0).right(1.0))
                    .min_width(Size::px(14.0))
                    .height(Size::px(13.0))
                    .padding(Gaps::new(0.0, 3.0, 0.0, 3.0))
                    .corner_radius(CornerRadius::new_all(3.0))
                    .background(badge_bg)
                    .center()
                    .interactive(Interactive::No)
                    .child(
                        label()
                            .text(badge.text)
                            .font_size(8.5)
                            .font_weight(FontWeight::BOLD)
                            .color(badge_fg),
                    )
                    .into_element()
            } else {
                ToolbarPulseBadge {
                    text: badge.text,
                    bg: badge_bg,
                    fg: badge_fg,
                    pulsing: is_agents_button && badge.tone == BadgeTone::Warning && !static_snapshot,
                    key: DiffKey::from(&format!("tb-badge-{}", self.item.id.as_str())),
                }
                .into_element()
            }
        });

        let icon_status_dot = webchat_status_dot.map(|(dot_col, pulsing)| ToolbarPulseDot {
            color: dot_col,
            pulsing: pulsing && !static_snapshot,
            left_offset: None,
            key: DiffKey::from(&"webchat-status-dot"),
        });

        let ext_ctx_id = match &self.item.source {
            ContributionSource::Extension { extension_id } => Some(extension_id.clone()),
            _ => None,
        };
        let ext_ctx_core = core.clone();
        let history_item_id = self.item.id.clone();
        let has_history_menu =
            effective_enabled && matches!(history_item_id.as_str(), "builtin.back" | "builtin.forward");
        let on_mouse_down_ext = move |e: Event<MouseEventData>| {
            if e.button == Some(MouseButton::Right)
                && let Some(ext_id) = &ext_ctx_id
                && let Some(ms) = &menu_state
            {
                e.stop_propagation();
                let model = ext_ctx_core.model().peek().clone();
                let pos = (e.global_location.x as f32, e.global_location.y as f32);
                open_extension_context_menu(ms, &model, ext_id, pos);
            } else if e.button == Some(MouseButton::Right) && has_history_menu {
                e.stop_propagation();
                ext_ctx_core.invoke_or_log(Command::Chrome(ChromeAction::ToolbarMenu {
                    item_id: Some(history_item_id.clone()),
                }));
            }
        };

        let button = feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift(lift_corners))
                .a11y_id(a11y_id)
                .a11y_focusable(effective_enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(a11y_label.clone())
                .width(Size::px(if is_zendia_capsule && !self.floating_bar {
                    if self.tight { 26.0 } else { 30.0 }
                } else {
                    button_width
                }))
                .height(Size::px(if is_zendia_capsule && !self.floating_bar {
                    if self.tight { 24.0 } else { 26.0 }
                } else {
                    button_height
                }))
                .corner_radius(CornerRadius::new_all(radius))
                .background(bg)
                .border(focus_border)
                // A download landing on the button bounces it (the press's own scale takes over while it's held).
                .scale(landing_scale)
                .opacity(if extension_paused {
                    0.58
                } else if effective_enabled {
                    1.0
                } else {
                    0.36
                })
                .center()
                .cursor(if effective_enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_mouse_down(on_mouse_down_ext)
                .on_press(on_press)
                .child(
                    rect()
                        .rotate(create_angle)
                        .center()
                        .child(if self.item.id.as_str() == LIBRARY_ITEM_ID {
                            // The library's signature hover (IconGuide.md, section 6): its books lean while the pointer is over it.
                            AnimatedIcon::new("library")
                                .size(icon_size)
                                .role(icon_role)
                                .animation(IconAnimation::Hover(feedback.is_hovered()))
                                .into_element()
                        } else if let Some(ext) = &ext_info {
                            rect()
                                .opacity(if off_here.is_some() { 0.4 } else { 1.0 })
                                .child(crate::ui::extensions::ExtensionIconView::new(
                                    format!("tb-ext-{}", ext.id.as_str()),
                                    effective_icon,
                                    ext.icon_data.clone(),
                                    16.0,
                                    icon_role,
                                ))
                                .into_element()
                        } else if let Some(profile) = &profile {
                            crate::ui::profiles::ProfileMark::of(profile)
                                .size(if self.tight { 18.0 } else { 22.0 })
                                .lands()
                                .into_element()
                        } else {
                            // Toolbar icons change state by morphing; the agent's eyes move while it works.
                            AnimatedIcon::new(effective_icon)
                                .size(icon_size)
                                .role(icon_role)
                                .active(agent_working)
                                .into_element()
                        }),
                )
                .maybe_child(badge)
                .maybe_child(icon_status_dot)
                .maybe_child(footer_hint_badge),
            Some(feedback),
        );

        let item_anchor_id = self.item.id.as_str().to_string();
        let wrapped = button
            .on_sized(move |e: Event<SizedEventData>| {
                let rect = AnchorRect::from_area(e.area);
                if let Some(state) = menu_state {
                    state.set_toolbar_item_anchor(&item_anchor_id, rect);
                    if is_app_menu {
                        let mut anchor = state.app_menu_anchor;
                        anchor.set_if_modified(rect);
                    } else if is_extensions_menu {
                        let mut anchor = state.extensions_menu_anchor;
                        anchor.set_if_modified(rect);
                    } else if is_create_new {
                        let mut anchor = state.create_new_anchor;
                        anchor.set_if_modified(rect);
                    }
                }
                if item_anchor_id == LIBRARY_ITEM_ID
                    && let Some(arc) = download_arc
                {
                    let mut anchor = arc.anchor;
                    let center = (e.area.center().x, e.area.center().y);
                    anchor.set_if_modified(Some(center));
                }
            })
            .into_element();

        KitTooltip::new(a11y_label)
            .beside(self.beside_tooltip)
            .maybe_shortcut(tooltip_shortcut)
            .enabled(tooltip_enabled)
            .pointed(key_pointed)
            .child(wrapped)
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Address bar slot styled for either the compact single-toolbar sidebar or the centered top bar.
#[derive(Clone, PartialEq)]
pub struct LocationBar {
    pub location: State<String>,
    pub location_a11y_id: AccessibilityId,
    pub compact_sidebar: bool,
    /// Floats directly over the web page as an elevated Liquid Glass capsule inside [`FloatingTopBar`].
    pub floating: bool,
}

impl Component for LocationBar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let raw_or_adapted_theme = use_theme();
        let field_tokens = use_glass_tokens();
        let glass_appearance = crate::ui::liquid_glass::use_glass_appearance();
        // When floating inside `FloatingTopBar`, `LocationBar` builds its URL text and icon buttons before entering
        // `floating_bar_glass(...)`, so solve its own theme against that glass's steady ink.
        let theme = if self.floating && crate::ui::liquid_glass::ink::ink_enabled() {
            let tokens = if glass_appearance.increase_contrast {
                field_tokens.contrasted()
            } else {
                field_tokens
            };
            let ink = floating_bar_glass(Corners::Capsule).steady_ink(&tokens, &glass_appearance);
            crate::ui::theme::ink::adapted_for(&raw_or_adapted_theme, &ink)
        } else {
            raw_or_adapted_theme
        };
        let palette = ChromePalette::for_theme(&theme);
        let addr_state = try_use_address_bar_state();
        let drag_ctx = crate::ui::dnd::try_use_drag_context();
        let page_ctx = try_consume_context::<crate::ui::page::surface_store::PageSurfaceContext>();
        let mut hovered = use_state(|| false);
        let mut copy_hovered = use_state(|| false);
        let mut site_btn_hovered = use_state(|| false);
        let perm_btn_hovered_fb = use_interactive_feedback(true);
        let perm_btn_hovered_lp = use_liquid_press(true);
        let sharing_btn_hovered_fb = use_interactive_feedback(true);
        let sharing_btn_hovered_lp = use_liquid_press(true);
        let pip_btn_hovered_fb = use_interactive_feedback(true);
        let pip_btn_hovered_lp = use_liquid_press(true);
        let reader_btn_hovered_fb = use_interactive_feedback(true);
        let reader_btn_hovered_lp = use_liquid_press(true);
        let translate_btn_hovered_fb = use_interactive_feedback(true);
        let translate_btn_hovered_lp = use_liquid_press(true);
        let mut link_drag_origin = use_state(|| None::<(f32, f32)>);
        let mut link_did_drag = use_state(|| false);
        let focus = use_focus(self.location_a11y_id);
        let is_focused = focus() != Focus::Not;

        let menu_state = try_use_menu_state();
        let (
            active_url,
            active_title,
            site_info,
            toolbar_cursor_on_urlbar,
            urlbar_hint_badge,
            active_permission_prompt,
            active_sharing,
        ) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(
                SliceMask::TABS
                    | SliceMask::PAGE
                    | SliceMask::VIM
                    | SliceMask::OVERLAYS
                    | SliceMask::MEDIA
                    | SliceMask::SETTINGS,
            );
            let active_tab_ref = model.active_tab();
            let url = active_tab_ref
                .map(|tab| tab.url.clone())
                .unwrap_or_else(|| self.location.read().clone());
            let title = active_tab_ref.map(|tab| tab.title.clone()).unwrap_or_default();
            let info = model.active_site_info();
            let hint = hint_badge_for_corner(
                &model,
                &FocusTarget::ToolbarItem(zendia_browser_core::contributions::ContributionId::new(
                    "builtin.url_bar",
                )),
                &theme,
            );
            let active_tab = model.active_tab;
            let perm_prompt = model
                .permission_prompts
                .iter()
                .find(|p| p.is_dictation || p.tab_id == active_tab)
                .cloned();
            let sharing = active_tab
                .and_then(|tab_id| model.tab_sharing.get(&tab_id).cloned())
                .filter(|s| s.is_any_in_use());
            (
                url,
                title,
                info,
                is_toolbar_cursor(&model, "builtin.url_bar"),
                hint,
                perm_prompt,
                sharing,
            )
        };

        let floating_open = addr_state.is_some_and(|s| *s.open.read());
        let site_panel_open = addr_state.is_some_and(|s| *s.site_panel_open.read());
        let sharing_popover_open = addr_state.is_some_and(|s| *s.sharing_popover_open.read());
        let identity_open = addr_state.is_some_and(|s| s.identity_popup.read().is_some());
        let is_web_page = site_info.security.is_web_page();

        let shown_text = if floating_open {
            String::new()
        } else if self.compact_sidebar {
            display_url_for_sidebar(&active_url)
        } else {
            active_url.clone()
        };
        let is_placeholder = shown_text.is_empty();
        let display_label = if floating_open {
            String::new()
        } else if is_placeholder {
            if self.compact_sidebar {
                "Search or enter URL".to_string()
            } else {
                "Search or enter an address".to_string()
            }
        } else {
            shown_text
        };

        let height = if self.compact_sidebar {
            URL_BAR_HEIGHT_SINGLE
        } else if self.floating {
            FLOATING_TOP_BAR_HEIGHT
        } else {
            URL_BAR_HEIGHT_TOP
        };
        // Fully rounded in every layout, so the round hover pills of its buttons sit concentric inside it.
        let radius = 999.0;

        let is_dnd_drop_target = drag_ctx.as_ref().is_some_and(|d| d.is_address_bar_hovered());
        // The field is glass with its own rim; a border shows for drag hover, keyboard focus, or vim toolbar cursor.
        let focus_border = if is_dnd_drop_target {
            Some((2.0, theme.color(ThemeRole::Accent)))
        } else if toolbar_cursor_on_urlbar {
            Some((2.0, theme.color(ThemeRole::ModeToolbar)))
        } else if focus() == Focus::Keyboard {
            Some((1.5, theme.color(ThemeRole::FocusRing)))
        } else {
            None
        };
        // Focused or hovered, the glass lightens a little under the URL.
        let field_wash = if is_dnd_drop_target {
            theme.rgba(ThemeRole::Accent).with_alpha(0.14).to_color()
        } else if is_focused {
            palette.urlbar_focus_bg.with_a(palette.urlbar_focus_bg.a() / 3)
        } else if hovered() {
            palette.surface_pill_hover.with_a(palette.surface_pill_hover.a() / 2)
        } else {
            Color::TRANSPARENT
        };

        let open_bar_core = core.clone();
        let open_bar_url = active_url.clone();
        let open_bar = move || {
            let initial = if open_bar_url.is_empty() || open_bar_url == "about:blank" || open_bar_url == "about:newtab"
            {
                None
            } else {
                Some(open_bar_url.clone())
            };
            open_bar_core.invoke_or_log(Command::AddressBarOpen {
                new_tab: false,
                initial_query: initial,
                filter: zendia_browser_core::address_bar::AddressBarFilter::All,
            });
        };
        let open_bar_click = open_bar.clone();
        let open_bar_key = open_bar;

        let copy_core = core.clone();
        let show_copy = !floating_open && is_web_page && (!self.compact_sidebar || hovered() || site_panel_open);
        let copy_button = show_copy.then(|| {
            rect()
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Copy Current URL")
                .width(Size::px(22.0))
                .height(Size::px(22.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(if copy_hovered() {
                    palette.surface_pill_hover
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(move |_| copy_hovered.set_if_modified(true))
                .on_pointer_out(move |_| copy_hovered.set_if_modified(false))
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    copy_core.invoke_or_log(Command::AddressBarCopyCurrentUrl);
                })
                .child(Icon::new("link").size(IconSize::Regular).role(ThemeRole::TextMuted))
        });

        let site_core = core.clone();
        let site_btn_bg = if site_panel_open || identity_open || site_btn_hovered() {
            palette.surface_pill_hover
        } else {
            Color::TRANSPARENT
        };
        // Matches Zen's `#zen-site-data-icon-button`: present at the right end of the URL bar in both single-toolbar
        // and multiple-toolbar layouts so the user always has a direct button for Site Data and Extensions. Like the
        // fork's, it is hidden on the empty tab (`:root[zen-has-empty-tab]`) and while the floating bar is open.
        let on_empty_tab = active_url.is_empty() || active_url == "about:newtab";
        let site_button = (!floating_open && !on_empty_tab).then(|| {
            rect()
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Site Data and Extensions")
                .width(Size::px(22.0))
                .height(Size::px(22.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(site_btn_bg)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_sized(move |e: Event<SizedEventData>| {
                    if let Some(state) = addr_state {
                        let mut anchor = state.site_panel_anchor;
                        anchor.set_if_modified(AnchorRect::from_area(e.area));
                    }
                })
                .on_pointer_over(move |_| site_btn_hovered.set_if_modified(true))
                .on_pointer_out(move |_| site_btn_hovered.set_if_modified(false))
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    site_core.invoke_or_log(Command::SitePanelToggle);
                })
                // While the identity popup is open the identity icon takes the button's place, as in the fork.
                .child(if identity_open {
                    Icon::new(site_info.security.toolbar_icon())
                        .size(IconSize::Regular)
                        .role(if site_info.security.is_warning() {
                            ThemeRole::Danger
                        } else {
                            ThemeRole::Text
                        })
                } else {
                    Icon::new("sliders").size(IconSize::Regular).role(if site_panel_open {
                        ThemeRole::Text
                    } else {
                        ThemeRole::TextMuted
                    })
                })
        });

        // The key of a page's password prompt (or the card of its address or card prompt): it opens the prompt
        // again after it was folded away, and the Picture-in-Picture toggle shown while a video plays on this tab.
        let passkey_prompt = {
            let model =
                core.read_slices(crate::ui::core_view::SliceMask::OVERLAYS | crate::ui::core_view::SliceMask::TABS);
            model
                .active_tab
                .and_then(|tab| model.passkey_prompts.get(&tab))
                .map(|prompt| (prompt.open, prompt.is_message()))
        };
        let (password_prompt_open, autofill_prompt, show_pip_btn, pip_active, active_tab_id, tr_enabled, tab_tr) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(
                SliceMask::TABS | SliceMask::OVERLAYS | SliceMask::MEDIA | SliceMask::SETTINGS | SliceMask::PAGE,
            );
            let tab = model.active_tab;
            let active_in_pip = model
                .pip
                .as_ref()
                .is_some_and(|p| !p.hidden && Some(p.owner_tab_id) == tab);
            let has_video = tab
                .and_then(|t| model.tab_videos.get(&t))
                .is_some_and(|v| v.shows_urlbar_pip_button(model.settings.pip_respect_disable_pip));
            let tab_tr = tab.and_then(|t| model.tab_translations.get(&t).cloned());
            (
                tab.and_then(|tab| model.password_prompts.get(&tab))
                    .map(|prompt| prompt.open),
                tab.and_then(|tab| model.autofill_prompts.get(&tab))
                    .map(|prompt| (prompt.open, prompt.card.is_some())),
                active_in_pip || has_video,
                active_in_pip,
                tab,
                model.translation.enabled,
                tab_tr,
            )
        };
        let tr_panel_open = addr_state.is_some_and(|s| s.translation_panel.read().is_some());
        let tr_active = tab_tr.as_ref().is_some_and(|t| t.is_translated());
        let tr_busy = tab_tr.as_ref().is_some_and(|t| t.is_busy());
        let show_translate_btn = is_web_page
            && tr_enabled
            && (tr_active || tr_busy || tr_panel_open || tab_tr.as_ref().is_some_and(|t| t.offered));
        let tr_badge = tab_tr
            .as_ref()
            .filter(|t| t.is_translated())
            .and_then(|t| t.active_target_language.as_deref())
            .map(zendia_browser_core::translation::language_badge_code);
        let translate_core = core.clone();
        let translate_button = (!floating_open && show_translate_btn).then(|| {
            let tip = if let Some(badge) = &tr_badge {
                format!("Translated to {badge} — click to manage translation")
            } else if tr_busy {
                "Translating page…".to_string()
            } else {
                "Translate this page".to_string()
            };
            let is_pill = tr_badge.is_some() || tr_busy;
            let btn_bg = if tr_active || tr_busy || tr_panel_open {
                theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color()
            } else if translate_btn_hovered_fb.is_hovered() {
                palette.surface_pill_hover
            } else {
                Color::TRANSPARENT
            };
            let pad = if is_pill {
                Gaps::new(0.0, 6.0, 0.0, 5.0)
            } else {
                Gaps::new_all(0.0)
            };
            KitTooltip::new(tip.clone()).child(
                translate_btn_hovered_lp.attach(
                    rect()
                        .child(translate_btn_hovered_lp.lift_in(Corners::Capsule, pad))
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(tip)
                        .width(if is_pill { Size::auto() } else { Size::px(22.0) })
                        .height(Size::px(22.0))
                        .padding(pad)
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(btn_bg)
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .main_align(Alignment::center())
                        .spacing(3.0)
                        .cursor(CursorIcon::Pointer)
                        .on_sized(move |e: Event<SizedEventData>| {
                            if let Some(state) = addr_state {
                                let mut anchor = state.translation_anchor;
                                anchor.set_if_modified(AnchorRect::from_area(e.area));
                            }
                        })
                        .on_pointer_over(translate_btn_hovered_fb.on_pointer_over())
                        .on_pointer_out(translate_btn_hovered_fb.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            if let Some(state) = addr_state
                                && state.translation_panel.peek().is_some()
                            {
                                state.close_translation_panel();
                                return;
                            }
                            translate_core.invoke_or_log(Command::Translation(
                                zendia_browser_core::translation::TranslationAction::PanelOpen {
                                    tab_id: active_tab_id,
                                },
                            ));
                        })
                        .child(Icon::new("translate").size(IconSize::Regular).role(
                            if tr_active || tr_busy || tr_panel_open {
                                ThemeRole::Accent
                            } else {
                                ThemeRole::TextMuted
                            },
                        ))
                        .maybe_child(
                            tr_busy.then(|| crate::ui::kit::Spinner::new(11.0, theme.color(ThemeRole::Accent))),
                        )
                        .maybe_child(tr_badge.map(|badge| {
                            label()
                                .text(badge)
                                .font_size(10.5)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Accent))
                        })),
                    Some(translate_btn_hovered_fb),
                ),
            )
        });
        let reader_active = site_info.reader_mode_active;
        let show_reader_btn = (is_web_page || reader_active) && (site_info.reader_mode_available || reader_active);
        let reader_core = core.clone();
        let reader_button = (!floating_open && show_reader_btn).then(|| {
            let tip = if reader_active {
                "Close Reader View (F9)"
            } else {
                "Enter Reader View (F9)"
            };
            KitTooltip::new(tip).child(
                reader_btn_hovered_lp.attach(
                    rect()
                        .child(reader_btn_hovered_lp.lift(Corners::Fixed(999.0)))
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(tip)
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(if reader_active || reader_btn_hovered_fb.is_hovered() {
                            palette.surface_pill_hover
                        } else {
                            Color::TRANSPARENT
                        })
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(reader_btn_hovered_fb.on_pointer_over())
                        .on_pointer_out(reader_btn_hovered_fb.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            reader_core.invoke_or_log(Command::SiteReaderModeToggle { tab_id: None });
                        })
                        .child(Icon::new("reader-mode").size(IconSize::Regular).role(if reader_active {
                            ThemeRole::Accent
                        } else {
                            ThemeRole::TextMuted
                        })),
                    Some(reader_btn_hovered_fb),
                ),
            )
        });
        let pip_core = core.clone();
        let pip_button = (!floating_open && show_pip_btn).then(|| {
            let tip = if pip_active {
                "Close Picture-in-Picture (Ctrl+Shift+])"
            } else {
                "Open Picture-in-Picture (Ctrl+Shift+])"
            };
            let icon = if pip_active {
                "picture-in-picture-exit"
            } else {
                "picture-in-picture"
            };
            KitTooltip::new(tip).child(
                pip_btn_hovered_lp.attach(
                    rect()
                        .child(pip_btn_hovered_lp.lift(Corners::Fixed(999.0)))
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(tip)
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(if pip_active || pip_btn_hovered_fb.is_hovered() {
                            palette.surface_pill_hover
                        } else {
                            Color::TRANSPARENT
                        })
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(pip_btn_hovered_fb.on_pointer_over())
                        .on_pointer_out(pip_btn_hovered_fb.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            pip_core.invoke_or_log(Command::PipToggle {
                                tab_id: None,
                                video_ref: None,
                            });
                        })
                        .child(Icon::new(icon).size(IconSize::Regular).role(if pip_active {
                            ThemeRole::Accent
                        } else {
                            ThemeRole::TextMuted
                        })),
                    Some(pip_btn_hovered_fb),
                ),
            )
        });
        let prompt_icon = if password_prompt_open.is_some() {
            "passwords"
        } else if autofill_prompt.is_some_and(|(_, card)| card) {
            "payment-card"
        } else {
            "address-card"
        };
        let is_password_prompt = password_prompt_open.is_some();
        let password_prompt_open = password_prompt_open.or(autofill_prompt.map(|(open, _)| open));
        let key_core = core.clone();
        let password_key = (!floating_open).then_some(password_prompt_open).flatten().map(|open| {
            Pressable::new(999.0).hover(palette.surface_pill_hover).child(
                rect()
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Open the password prompt")
                    .width(Size::px(22.0))
                    .height(Size::px(22.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(if open {
                        palette.surface_pill_hover
                    } else {
                        Color::TRANSPARENT
                    })
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_sized(move |e: Event<SizedEventData>| {
                        if let Some(state) = addr_state {
                            let mut anchor = state.password_anchor;
                            anchor.set_if_modified(AnchorRect::from_area(e.area));
                        }
                    })
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        key_core.invoke_or_log(if is_password_prompt {
                            Command::PasswordPromptShow {
                                tab_id: None,
                                open: !open,
                            }
                        } else {
                            Command::AutofillPromptShow {
                                tab_id: None,
                                open: !open,
                            }
                        });
                    })
                    .child(Icon::new(prompt_icon).size(IconSize::Regular).role(if open {
                        ThemeRole::Accent
                    } else {
                        ThemeRole::TextMuted
                    })),
            )
        });

        // The passkey prompt of a ceremony the page started: it opens the prompt again after it was folded away.
        let passkey_core = core.clone();
        let passkey_button = (!floating_open)
            .then_some(passkey_prompt)
            .flatten()
            .map(|(open, is_message)| {
                let tip = if open {
                    "Hide the passkey prompt"
                } else {
                    "Show the passkey prompt"
                };
                KitTooltip::new(tip).child(
                    Pressable::new(999.0).hover(palette.surface_pill_hover).child(
                        rect()
                            .a11y_focusable(true)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(tip)
                            .width(Size::px(22.0))
                            .height(Size::px(22.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(if open {
                                palette.surface_pill_hover
                            } else {
                                theme.rgba(ThemeRole::Accent).with_alpha(0.11).to_color()
                            })
                            .center()
                            .cursor(CursorIcon::Pointer)
                            .on_sized(move |e: Event<SizedEventData>| {
                                if let Some(state) = addr_state {
                                    let mut anchor = state.passkey_anchor;
                                    anchor.set_if_modified(AnchorRect::from_area(e.area));
                                }
                            })
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                passkey_core.invoke_or_log(Command::PasskeyPromptShow {
                                    tab_id: None,
                                    open: !open,
                                });
                            })
                            .child(
                                Icon::new(if is_message { "warning" } else { "passkey" })
                                    .size(IconSize::Regular)
                                    .role(ThemeRole::Accent),
                            ),
                    ),
                )
            });

        let perm_core = core.clone();
        let permission_anchor_icon = (!floating_open)
            .then_some(active_permission_prompt)
            .flatten()
            .map(|prompt| {
                let view_id = prompt.view_id;
                let answer_id = prompt.answer_id;
                let is_open = prompt.open;
                let is_waiting_quiet = !is_open;
                let icon_name = prompt.kind.icon();
                let tip = prompt.kind.waiting_tooltip();
                let bg = if is_open || perm_btn_hovered_fb.is_hovered() {
                    theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color()
                } else if is_waiting_quiet {
                    theme.rgba(ThemeRole::Accent).with_alpha(0.11).to_color()
                } else {
                    Color::TRANSPARENT
                };
                let waiting_dot = is_waiting_quiet.then(|| {
                    rect()
                        .position(Position::new_absolute().top(2.0).right(2.0))
                        .width(Size::px(5.0))
                        .height(Size::px(5.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(theme.color(ThemeRole::Accent))
                });
                KitTooltip::new(tip).child(
                    perm_btn_hovered_lp.attach(
                        rect()
                            .child(perm_btn_hovered_lp.lift(Corners::Fixed(999.0)))
                            .a11y_focusable(true)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(tip)
                            .width(Size::px(22.0))
                            .height(Size::px(22.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(bg)
                            .center()
                            .cursor(CursorIcon::Pointer)
                            .on_sized(move |e: Event<SizedEventData>| {
                                if let Some(state) = addr_state {
                                    let mut anchor = state.permission_anchor;
                                    anchor.set_if_modified(AnchorRect::from_area(e.area));
                                }
                            })
                            .on_pointer_over(perm_btn_hovered_fb.on_pointer_over())
                            .on_pointer_out(perm_btn_hovered_fb.on_pointer_out())
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                perm_core.invoke_or_log(Command::PermissionPromptShow {
                                    view_id,
                                    answer_id,
                                    open: !is_open,
                                });
                            })
                            .child(Icon::new(icon_name).size(IconSize::Regular).role(ThemeRole::Accent))
                            .maybe_child(waiting_dot),
                        Some(perm_btn_hovered_fb),
                    ),
                )
            });

        // Steady "in use" privacy indicator (IconGuide.md §6: never pulsing).
        let sharing_in_use_icon = (!floating_open)
            .then_some(active_sharing)
            .flatten()
            .and_then(|sharing| {
                let icon_name = sharing.primary_icon()?;
                let tip = sharing.tooltip();
                let is_live = sharing.is_live_capture();
                let role = if is_live {
                    ThemeRole::Danger
                } else if sharing.location && !sharing.is_sharing_devices() {
                    ThemeRole::Accent
                } else {
                    ThemeRole::TextMuted
                };
                let bg = theme
                    .rgba(role)
                    .with_alpha(if sharing_popover_open || sharing_btn_hovered_fb.is_hovered() {
                        0.24
                    } else {
                        0.15
                    })
                    .to_color();
                Some(
                    KitTooltip::new(tip.clone()).child(
                        sharing_btn_hovered_lp.attach(
                            rect()
                                .child(sharing_btn_hovered_lp.lift(Corners::Fixed(999.0)))
                                .a11y_focusable(true)
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt(tip)
                                .width(Size::px(22.0))
                                .height(Size::px(22.0))
                                .corner_radius(CornerRadius::new_all(999.0))
                                .background(bg)
                                .center()
                                .cursor(CursorIcon::Pointer)
                                .on_sized(move |e: Event<SizedEventData>| {
                                    if let Some(state) = addr_state {
                                        let mut anchor = state.sharing_anchor;
                                        anchor.set_if_modified(AnchorRect::from_area(e.area));
                                    }
                                })
                                .on_pointer_over(sharing_btn_hovered_fb.on_pointer_over())
                                .on_pointer_out(sharing_btn_hovered_fb.on_pointer_out())
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    if let Some(state) = addr_state {
                                        let mut open = state.sharing_popover_open;
                                        let next = !*open.peek();
                                        if next {
                                            state.close_site_panel();
                                        }
                                        open.set(next);
                                    }
                                })
                                .child(Icon::new(icon_name).size(IconSize::Regular).role(role)),
                            Some(sharing_btn_hovered_fb),
                        ),
                    ),
                )
            });

        let shield_core = core.clone();
        let shield_button = (!floating_open && !on_empty_tab)
            .then_some(site_info.content_blocking.as_ref())
            .flatten()
            .filter(|cb| !cb.status.is_enabled() || !cb.blocked_resources.is_empty())
            .map(|cb| {
                let active = cb.status.is_enabled();
                let count = cb.blocked_resources.len();
                let alt = if !active {
                    "Tracking protection disabled for this site".to_string()
                } else {
                    format!("Tracking protection active ({count} blocked)")
                };
                Pressable::new(999.0).hover(palette.surface_pill_hover).child(
                    rect()
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .a11y_alt(alt)
                        .width(Size::px(22.0))
                        .height(Size::px(22.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_sized(move |e: Event<SizedEventData>| {
                            if let Some(state) = addr_state {
                                let mut place = state.site_panel_shield;
                                place.set_if_modified(Some(AnchorRect::from_area(e.area)));
                            }
                        })
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            shield_core.invoke_or_log(Command::SitePanelToggle);
                        })
                        .child(
                            Icon::new(if active {
                                "tracking-protection"
                            } else {
                                "tracking-protection-off"
                            })
                            .size(IconSize::Regular)
                            .role(if active {
                                ThemeRole::Accent
                            } else {
                                ThemeRole::Warning
                            }),
                        ),
                )
            });

        let id_core = core.clone();
        let has_perm_icon = permission_anchor_icon.is_some();
        let identity_icon = (!floating_open).then(|| {
            let role = if site_info.security.is_warning() {
                ThemeRole::Danger
            } else {
                ThemeRole::TextMuted
            };
            rect()
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Site Identity: {}", site_info.security.label()))
                .width(Size::px(20.0))
                .height(Size::px(20.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_sized(move |e: Event<SizedEventData>| {
                    let Some(state) = addr_state else {
                        return;
                    };
                    let area = AnchorRect::from_area(e.area);
                    let mut place = state.site_panel_lock;
                    place.set_if_modified(Some(area));
                    if !has_perm_icon {
                        let mut anchor = state.permission_anchor;
                        anchor.set_if_modified(area);
                    }
                })
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    id_core.invoke_or_log(Command::SitePanelToggle);
                })
                .child(
                    Icon::new(site_info.security.toolbar_icon())
                        .size(IconSize::Regular)
                        .role(role),
                )
        });

        let left_copy_button = (!self.compact_sidebar).then_some(copy_button.clone()).flatten();
        let right_copy_button = self.compact_sidebar.then_some(copy_button).flatten();
        let url_font_size = if self.compact_sidebar { 12.0 } else { 12.5 };
        let url_text_color = if is_placeholder {
            palette.text_muted
        } else {
            palette.text
        };

        // The URL field is glass: elevated regular floating glass when hovering over the page in compact mode, or
        // glisse's non-elevated field glass when docked inside the window chrome.
        let glass_shell = if self.floating {
            floating_bar_glass(Corners::Capsule).width(Size::fill())
        } else {
            surface_glass(radius)
                .pops_in(false)
                .elevated(false)
                .adaptive(false)
                .material(GlassMaterial::field(&field_tokens))
                .width(Size::fill())
        };
        let container = glass_shell.child(
            rect()
                .a11y_id(self.location_a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::TextInput)
                .a11y_alt("Address bar")
                .width(Size::fill())
                .height(Size::px(height))
                .padding(if self.floating {
                    Gaps::new(0.0, 9.0, 0.0, 9.0)
                } else {
                    Gaps::new(0.0, 6.0, 0.0, 6.0)
                })
                .spacing(4.0)
                .font_size(url_font_size)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .corner_radius(CornerRadius::new_all(radius))
                .background(field_wash)
                .maybe(focus_border.is_some(), |el| {
                    let (width, fill) = focus_border.unwrap_or((0.0, Color::TRANSPARENT));
                    el.border(Border::new().width(width).alignment(BorderAlignment::Inner).fill(fill))
                })
                .cursor(CursorIcon::Text)
                .on_sized({
                    let drag_ctx = drag_ctx.clone();
                    move |e: Event<SizedEventData>| {
                        if let Some(state) = menu_state {
                            state.set_toolbar_item_anchor("builtin.url_bar", AnchorRect::from_area(e.area));
                        }
                        if let Some(ref dnd) = drag_ctx {
                            dnd.register_address_bar(crate::ui::dnd::RectBounds::from_area(e.area));
                        }
                    }
                })
                .on_pointer_down(move |e: Event<PointerEventData>| {
                    if e.button() == Some(MouseButton::Left) && is_web_page && !floating_open {
                        link_did_drag.set(false);
                        link_drag_origin.set(Some((e.global_location().x as f32, e.global_location().y as f32)));
                    }
                })
                .on_global_pointer_move({
                    let drag_ctx = drag_ctx.clone();
                    let drag_core = core.clone();
                    let drag_page = page_ctx.clone();
                    let drag_url = active_url.clone();
                    let drag_title = active_title.clone();
                    move |e: Event<PointerEventData>| {
                        let Some((ox, oy)) = *link_drag_origin.peek() else {
                            return;
                        };
                        let px = e.global_location().x as f32;
                        let py = e.global_location().y as f32;
                        let dist = ((px - ox).powi(2) + (py - oy).powi(2)).sqrt();
                        if dist >= crate::ui::dnd::ITEM_DRAG_THRESHOLD_PX {
                            link_drag_origin.set(None);
                            link_did_drag.set(true);
                            if let Some(ref dnd) = drag_ctx {
                                let wid = drag_core.window_id();
                                let title = (!drag_title.trim().is_empty()).then_some(drag_title.clone());
                                dnd.start_internal_drag(
                                    wid,
                                    zendia_browser_core::dnd::DragPayload::Link {
                                        url: drag_url.clone(),
                                        title,
                                    },
                                    px,
                                    py,
                                    &drag_core,
                                    drag_page.as_ref(),
                                );
                            }
                        }
                    }
                })
                .on_global_pointer_up(move |_: Event<PointerEventData>| {
                    if link_drag_origin.peek().is_some() {
                        link_drag_origin.set(None);
                    }
                })
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| {
                    hovered.set_if_modified(false);
                    // The copy button unmounts with the bar's hover and never sees its own pointer-out.
                    copy_hovered.set_if_modified(false);
                    site_btn_hovered.set_if_modified(false);
                    {
                        let mut h = perm_btn_hovered_fb.hovered;
                        h.set_if_modified(false);
                    }
                    {
                        let mut h = sharing_btn_hovered_fb.hovered;
                        h.set_if_modified(false);
                    }
                    {
                        let mut h = pip_btn_hovered_fb.hovered;
                        h.set_if_modified(false);
                    }
                    {
                        let mut h = reader_btn_hovered_fb.hovered;
                        h.set_if_modified(false);
                    }
                    {
                        let mut h = translate_btn_hovered_fb.hovered;
                        h.set_if_modified(false);
                    }
                })
                .on_press(move |_| {
                    if *link_did_drag.peek() {
                        link_did_drag.set(false);
                        return;
                    }
                    open_bar_click();
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    let is_space = matches!(&e.key, Key::Character(ch) if ch == " ");
                    if matches!(e.key, Key::Named(NamedKey::Enter)) || is_space {
                        e.stop_propagation();
                        open_bar_key();
                    }
                })
                .maybe_child(left_copy_button)
                .maybe_child(identity_icon)
                .maybe_child(permission_anchor_icon)
                .maybe_child(sharing_in_use_icon)
                .child(
                    crate::ui::chrome::fade_text::FadeText::new(
                        display_label,
                        url_font_size,
                        FontWeight::MEDIUM,
                        url_text_color,
                    )
                    .fade_px(22.0),
                )
                .maybe_child(right_copy_button)
                .maybe_child(translate_button)
                .maybe_child(reader_button)
                .maybe_child(pip_button)
                .maybe_child(password_key)
                .maybe_child(passkey_button)
                .maybe_child(shield_button)
                .maybe_child(site_button)
                .maybe_child(urlbar_hint_badge),
        );

        if self.compact_sidebar {
            container.into_element()
        } else {
            rect()
                .width(Size::fill())
                .max_width(Size::px(if self.floating { 600.0 } else { 640.0 }))
                .child(container)
                .into_element()
        }
    }
}

/// Width of the three compact window buttons in the sidebar's top row, with the space between them.
pub const COMPACT_WINDOW_CONTROLS_WIDTH: f32 = 3.0 * 19.0 + 2.0;
/// Room the sidebar's top row reserves for the window buttons when deciding what moves into its `»` menu. It is what
/// the fork's buttons take, so the same buttons overflow at the same widths.
const OVERFLOW_WINDOW_CONTROLS_RESERVE: f32 = 98.0;

/// Minimize, maximize/restore, and close window buttons: macOS-style dots with no glyphs, in the theme's levels
/// (minimize the warning colour, maximize the success colour, close the danger colour, as fills: see [`crate::ui::theme::fill_roles`]).
#[derive(Clone, Copy, PartialEq)]
pub struct WindowControls {
    pub interactive: bool,
    pub compact: bool,
}

/// Diameter of a window button's dot.
const WINDOW_DOT_SIZE: f32 = 12.0;

impl Component for WindowControls {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        // The theme's warning, success and danger levels, as fills (`fill_roles`).
        let [minimize_level, maximize_level, close_level] = crate::ui::theme::fill_roles(
            &core.read_slices(crate::ui::core_view::SliceMask::THEME).theme,
            theme.scheme,
            [ThemeRole::Warning, ThemeRole::Success, ThemeRole::Danger],
        );
        let interactive = self.interactive;
        // The hit area stays wider than the dot so the buttons are easy to reach; the dots sit 20px apart, as on macOS.
        let btn_w = if self.compact { 19.0 } else { 20.0 };
        let btn_h = if self.compact { 24.0 } else { 26.0 };

        rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(if self.compact { 1.0 } else { 0.0 })
            .child(WindowControlButton {
                item_id: "builtin.window_minimize",
                label: "Minimize window",
                level: minimize_level,
                width: btn_w,
                height: btn_h,
                on_press: EventHandler::new(move |_| {
                    if interactive {
                        Platform::get().with_window(Platform::window_id(), |window| {
                            window.set_minimized(true);
                        });
                    }
                }),
            })
            .child(WindowControlButton {
                item_id: "builtin.window_maximize",
                label: "Maximize or restore window",
                level: maximize_level,
                width: btn_w,
                height: btn_h,
                on_press: EventHandler::new(move |_| {
                    if interactive {
                        Platform::get().with_window(Platform::window_id(), |window| {
                            window.set_maximized(!window.is_maximized());
                        });
                    }
                }),
            })
            .child(WindowControlButton {
                item_id: "builtin.window_close",
                label: "Close window",
                level: close_level,
                width: btn_w,
                height: btn_h,
                on_press: EventHandler::new({
                    let core = core.clone();
                    move |_| {
                        if interactive {
                            if core.window_id().is_some() {
                                core.invoke_or_log(Command::Tabs(
                                    zendia_browser_core::tab_actions::TabAction::WindowClose,
                                ));
                            } else {
                                Platform::get().close_window(Platform::window_id());
                            }
                        }
                    }
                }),
            })
    }
}

#[derive(Clone, PartialEq)]
struct WindowControlButton {
    item_id: &'static str,
    label: &'static str,
    /// The theme level the dot is filled with.
    level: Rgba,
    width: f32,
    height: f32,
    on_press: EventHandler<Event<PressEventData>>,
}

impl Component for WindowControlButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let feedback = use_interactive_feedback(true);
        let feedback_liquid = use_liquid_press(true);
        let on_press = self.on_press.clone();
        let item_id = self.item_id;
        let (bg, focus_border, hint_badge) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::VIM);
            let target = FocusTarget::ToolbarItem(zendia_browser_core::contributions::ContributionId::new(item_id));
            (
                apply_toolbar_cursor_bg(Color::TRANSPARENT, &model, item_id, &theme),
                apply_toolbar_cursor_border(
                    Border::new().width(0.0).fill(Color::TRANSPARENT),
                    &model,
                    item_id,
                    &theme,
                ),
                hint_badge_for_corner(&model, &target, &theme),
            )
        };

        let level = self.level;
        let black = Rgba::rgb(0, 0, 0);
        let fill = level.to_color();
        // Pressing darkens the dot, as macOS's do.
        let dot_fill = feedback.background(fill, fill, level.mix(black, 0.22).to_color());
        // A hairline a shade deeper keeps the dot crisp over light glass.
        let edge = level
            .mix(black, 0.3)
            .with_alpha(if theme.scheme == ResolvedScheme::Light {
                0.55
            } else {
                0.45
            })
            .to_color();
        // Hovering grows a soft halo of the dot's own colour in place of the glyph macOS would show.
        let halo = mix_color(
            Color::TRANSPARENT,
            level.with_alpha(0.32).to_color(),
            feedback.hover_progress(),
        );
        let dot_radius = WINDOW_DOT_SIZE / 2.0;

        KitTooltip::new(self.label).child(
            feedback_liquid.attach(
                rect()
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(self.label)
                    .width(Size::px(self.width))
                    .height(Size::px(self.height))
                    .corner_radius(CornerRadius::new_all(6.0))
                    .background(bg)
                    .border(focus_border)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_sized(move |e: Event<SizedEventData>| {
                        if let Some(state) = menu_state {
                            state.set_toolbar_item_anchor(item_id, AnchorRect::from_area(e.area));
                        }
                    })
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |e| on_press.call(e))
                    .child(
                        rect()
                            .width(Size::px(WINDOW_DOT_SIZE))
                            .height(Size::px(WINDOW_DOT_SIZE))
                            .corner_radius(CornerRadius::new_all(dot_radius))
                            .background(dot_fill)
                            .border(Border::new().width(0.5).alignment(BorderAlignment::Inner).fill(edge))
                            .border(Border::new().width(3.0).alignment(BorderAlignment::Outer).fill(halo)),
                    )
                    .maybe_child(hint_badge),
                Some(feedback),
            ),
        )
    }
}

/// Full-width top toolbar rendered in multiple-toolbar and collapsed-sidebar layouts.
#[derive(Clone, PartialEq)]
pub struct TopToolbar {
    pub slots: ToolbarSlots,
    pub location: State<String>,
    pub location_a11y_id: AccessibilityId,
    pub interactive_window_controls: bool,
}

impl Component for TopToolbar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let mut bar_width = use_state(|| 1200.0f32);
        let (layout, is_private_window) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::LAYOUT);
            (model.layout.clone(), model.is_private_window())
        };
        let show_controls = show_window_controls_in_top_bar(&layout);
        let location = self.location;
        let location_a11y_id = self.location_a11y_id;
        let narrow_top_bar = *bar_width.read() < 720.0;

        let render_item = move |item: zendia_browser_core::contributions::ToolbarItem| {
            ToolbarItemView::new(item.clone(), location, location_a11y_id)
                .hide_chat_label(narrow_top_bar)
                .key(item.id.as_str().to_string())
                .into_element()
        };

        // Over a collapsed left sidebar the Compact Mode button is centered above the icon rail; everywhere else the
        // bar's leading buttons start at its left edge, whichever side the sidebar is on.
        let over_rail =
            layout.sidebar_side == SidebarSide::Left && !layout.sidebar_expanded && !layout.compact_hides_sidebar();
        let (rail_items, start_items): (Vec<_>, Vec<_>) = self.slots.top_bar_start.iter().cloned().partition(|item| {
            over_rail && item.placement == zendia_browser_core::contributions::ToolbarPlacement::SidebarTop
        });
        let left_cluster = rect()
            .height(Size::fill())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .maybe_child((!rail_items.is_empty()).then(|| {
                rect()
                    .width(Size::px(layout.effective_sidebar_width() + RESIZE_HANDLE_WIDTH))
                    .height(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .children(rail_items.into_iter().map(render_item))
            }))
            .child(
                rect()
                    .padding(Gaps::new(0.0, 0.0, 0.0, if over_rail { 0.0 } else { 8.0 }))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(2.0)
                    .children(start_items.into_iter().map(render_item)),
            );

        let center_items = self.slots.top_bar_center.iter().cloned().map(render_item);
        let end_items = self.slots.top_bar_end.iter().cloned().map(render_item);

        let bar = rect()
            .width(Size::fill())
            .height(Size::px(TOP_TOOLBAR_HEIGHT))
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.size.width;
                if w > 0.0 && (w - *bar_width.peek()).abs() > 1.0 {
                    bar_width.set(w);
                }
            })
            .padding(Gaps::new(0.0, 8.0, 0.0, 0.0))
            .spacing(8.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(left_cluster)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(0.0, 12.0, 0.0, 12.0))
                    .children(center_items),
            )
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(4.0)
                    .maybe_child(
                        is_private_window.then(|| crate::ui::chrome::PrivateWindowBadge::new().compact(narrow_top_bar)),
                    )
                    .children(end_items)
                    .maybe_child(show_controls.then(|| {
                        rect().padding(Gaps::new(0.0, 0.0, 0.0, 4.0)).child(WindowControls {
                            interactive: self.interactive_window_controls,
                            compact: false,
                        })
                    })),
            );

        if self.interactive_window_controls {
            bar.window_drag()
        } else {
            bar
        }
    }
}

/// Elevated Liquid Glass shell for floating compact top bar islands: crisp specular rim, subtle frost, and
/// floating elevation shadow so edges remain clear over light or dark web pages. Inherits [`GlassPresence`] from
/// [`FloatingTopBar`] instead of using ancestor opacity.
pub(crate) fn floating_bar_glass(corners: Corners) -> Glass {
    Glass::new()
        .variant(GlassVariant::Regular)
        .corners(corners)
        .flips(false)
        .elevated(true)
        .pops_in(false)
        .clarity(0.48)
        .tune(GlassTune {
            blur: Some(12.0),
            saturate: Some(1.9),
            rim_shine: Some(0.55),
            ..GlassTune::default()
        })
}

/// Joins one or more floating segments into a cohesive segmented split-pill cluster: outer ends are full capsules
/// (`height / 2`), inner facing corners soften to [`FLOATING_SPLIT_INNER_RADIUS`] (`6 px`), separated by a crisp
/// [`FLOATING_SPLIT_GAP`] (`3 px`) air gap.
fn render_split_pill_cluster(segments: Vec<Element>) -> Element {
    let count = segments.len();
    let wrapped = segments.into_iter().enumerate().map(|(idx, body)| {
        let corners = if count <= 1 {
            Corners::Capsule
        } else if idx == 0 {
            Corners::split_left(FLOATING_SPLIT_INNER_RADIUS)
        } else if idx + 1 == count {
            Corners::split_right(FLOATING_SPLIT_INNER_RADIUS)
        } else {
            Corners::split_middle(FLOATING_SPLIT_INNER_RADIUS)
        };
        floating_bar_glass(corners)
            .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
            .child(body)
            .into_element()
    });
    rect()
        .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(FLOATING_SPLIT_GAP)
        .children(wrapped)
        .into_element()
}

/// Floating Liquid Glass top bar revealed on top-edge hover in compact mode and browser fullscreen autohide.
///
/// Floats directly over the page card without shifting page layout:
/// - In multiple-toolbar / collapsed compact layouts (`single_toolbar == false`): a standalone floating circular
///   sidebar toggle button + navigation capsule on the left, an elevated floating URL capsule in the center, and a
///   segmented split-pill cluster (AI tools · Account/Menu · Window controls) on the right.
/// - In single-toolbar compact layouts (`single_toolbar == true`): a compact top-right segmented split-pill cluster
///   (AI tools · Account · Window controls).
#[derive(Clone, PartialEq)]
pub struct FloatingTopBar {
    pub slots: ToolbarSlots,
    pub location: State<String>,
    pub location_a11y_id: AccessibilityId,
    pub interactive_window_controls: bool,
    /// When true, renders only the compact top-right split-pill cluster (single-toolbar compact mode).
    pub single_toolbar: bool,
    /// Liquid Glass materialization progress in `0.0..=1.0`, propagated via [`use_provide_glass_presence`].
    pub presence: f32,
}

impl Component for FloatingTopBar {
    fn render(&self) -> impl IntoElement {
        let _ = crate::ui::theme::ink::use_raw_theme_surface();
        let presence = self.presence.clamp(0.0, 1.0);
        use_provide_glass_presence(presence);

        let core = use_core();
        let mut bar_width = use_state(|| 1200.0f32);
        let (layout, is_private_window) = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::LAYOUT);
            (model.layout.clone(), model.is_private_window())
        };
        let show_controls = show_window_controls_in_top_bar(&layout);
        let location = self.location;
        let location_a11y_id = self.location_a11y_id;
        let narrow_top_bar = !self.single_toolbar && *bar_width.read() < 720.0;
        let interactive = if presence > 0.1 {
            Interactive::Yes
        } else {
            Interactive::No
        };

        let render_item = move |item: zendia_browser_core::contributions::ToolbarItem| {
            ToolbarItemView::new(item.clone(), location, location_a11y_id)
                .floating_bar(true)
                .hide_chat_label(narrow_top_bar)
                .key(format!("floating-topbar:{}", item.id.as_str()))
                .into_element()
        };

        // Partition right-side end items into distinct floating Liquid Glass groups (8px gap between groups,
        // 3px gap inside each split-pill pair):
        // 1) Optional Private badge pill
        // 2) Agent split-pill pair (`Agents` rounded left · `Chat` rounded right)
        // 3) Standalone circular `Webchat` button
        // 4) Utility + Window controls split-pill pair (`Extensions / Account / Menu` rounded left · Window controls rounded right)
        let mut agent_items = Vec::new();
        let mut webchat_items = Vec::new();
        let mut util_items = Vec::new();
        for item in self.slots.top_bar_end.iter().cloned() {
            match item.id.as_str() {
                "zendia.webchat" => webchat_items.push(item),
                id if id.starts_with("zendia.") => agent_items.push(item),
                _ => util_items.push(item),
            }
        }

        let private_pill = is_private_window.then(|| {
            floating_bar_glass(Corners::Capsule)
                .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                .child(
                    rect()
                        .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                        .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .child(crate::ui::chrome::PrivateWindowBadge::new().compact(narrow_top_bar)),
                )
                .into_element()
        });

        let agent_count = agent_items.len();
        let agent_segments: Vec<Element> = agent_items
            .into_iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_first = idx == 0;
                let is_last = idx + 1 == agent_count;
                let pad = if is_first && is_last {
                    Gaps::new(0.0, 4.0, 0.0, 4.0)
                } else if is_first && item.kind != ToolbarItemKind::PillButton {
                    Gaps::new(0.0, 4.0, 0.0, 6.0)
                } else if is_last {
                    Gaps::new(0.0, 6.0, 0.0, 4.0)
                } else {
                    Gaps::new(0.0, 4.0, 0.0, 4.0)
                };
                rect()
                    .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                    .padding(pad)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .child(render_item(item))
                    .into_element()
            })
            .collect();
        let agent_cluster = (!agent_segments.is_empty()).then(|| render_split_pill_cluster(agent_segments));

        let webchat_circles: Vec<Element> = webchat_items
            .into_iter()
            .map(|item| {
                floating_bar_glass(Corners::Capsule)
                    .size(FLOATING_TOP_BAR_HEIGHT, FLOATING_TOP_BAR_HEIGHT)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::fill())
                            .center()
                            .child(render_item(item)),
                    )
                    .into_element()
            })
            .collect();

        let mut browser_segments: Vec<Element> = Vec::new();
        if !util_items.is_empty() {
            let pad = if util_items.len() == 1 {
                Gaps::new(0.0, 4.0, 0.0, 6.0)
            } else {
                Gaps::new(0.0, 5.0, 0.0, 6.0)
            };
            let util_body = rect()
                .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                .padding(pad)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(2.0)
                .children(util_items.into_iter().map(render_item))
                .into_element();
            browser_segments.push(util_body);
        }
        if show_controls {
            let controls_body = rect()
                .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                .padding(Gaps::new(0.0, 9.0, 0.0, 7.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .child(WindowControls {
                    interactive: self.interactive_window_controls,
                    compact: false,
                })
                .into_element();
            browser_segments.push(controls_body);
        }
        let browser_cluster = (!browser_segments.is_empty()).then(|| render_split_pill_cluster(browser_segments));

        let right_cluster = rect()
            .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .maybe_child(private_pill)
            .maybe_child(agent_cluster)
            .children(webchat_circles)
            .maybe_child(browser_cluster);

        if self.single_toolbar {
            return rect()
                .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .interactive(interactive)
                .child(right_cluster);
        }

        // Left side: standalone floating circular sidebar toggle (when present) + floating navigation capsule.
        let (toggle_items, nav_items): (Vec<_>, Vec<_>) = self
            .slots
            .top_bar_start
            .iter()
            .cloned()
            .partition(|item| item.id.as_str() == "builtin.sidebar_toggle");

        let left_toggle_pill = (!toggle_items.is_empty()).then(|| {
            floating_bar_glass(Corners::Capsule)
                .size(FLOATING_TOP_BAR_HEIGHT, FLOATING_TOP_BAR_HEIGHT)
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .center()
                        .children(toggle_items.into_iter().map(render_item)),
                )
        });
        let left_nav_pill = (!nav_items.is_empty()).then(|| {
            let pad = if nav_items.len() == 1 {
                Gaps::new(0.0, 4.0, 0.0, 4.0)
            } else {
                Gaps::new(0.0, 5.0, 0.0, 5.0)
            };
            floating_bar_glass(Corners::Capsule)
                .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                .child(
                    rect()
                        .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                        .padding(pad)
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(2.0)
                        .children(nav_items.into_iter().map(render_item)),
                )
        });

        let left_cluster = rect()
            .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .maybe_child(left_toggle_pill)
            .maybe_child(left_nav_pill);

        let center_items = self.slots.top_bar_center.iter().cloned().map(render_item);

        let bar = rect()
            .width(Size::fill())
            .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
            .padding(Gaps::new(
                0.0,
                FLOATING_TOP_BAR_SIDE_INSET,
                0.0,
                FLOATING_TOP_BAR_SIDE_INSET,
            ))
            .spacing(10.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .interactive(interactive)
            .on_sized(move |e: Event<SizedEventData>| {
                let w = e.area.size.width;
                if w > 0.0 && (w - *bar_width.peek()).abs() > 1.0 {
                    bar_width.set(w);
                }
            })
            .child(left_cluster)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
                    .children(center_items),
            )
            .child(right_cluster);

        if self.interactive_window_controls {
            bar.window_drag()
        } else {
            bar
        }
    }
}

/// Top-right `8×8` status dot for Chat (`TB-01`) and Web chat (`TB-03`) buttons (`1.2 s` pulse while working/loading).
#[derive(Clone, PartialEq)]
struct ToolbarPulseDot {
    color: Color,
    pulsing: bool,
    left_offset: Option<f32>,
    key: DiffKey,
}

impl KeyExt for ToolbarPulseDot {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ToolbarPulseDot {
    fn render(&self) -> impl IntoElement {
        let pulse = use_animation_with_dependencies(&self.pulsing, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::reverse());
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.38, 1.0)
                .duration(motion::TOOLBAR_DOT_PULSE)
                .ease(Ease::InOut)
                .function(Function::Sine)
        });
        let alpha = if self.pulsing {
            pulse.get().value().clamp(0.38, 1.0)
        } else {
            1.0
        };
        let pos = match self.left_offset {
            Some(left) => Position::new_absolute().top(-1.0).left(left),
            None => Position::new_absolute().top(-1.0).right(-1.0),
        };
        rect()
            .position(pos)
            .width(Size::px(8.0))
            .height(Size::px(8.0))
            .corner_radius(CornerRadius::new_all(999.0))
            .opacity(alpha)
            .background(self.color)
            .interactive(Interactive::No)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Top-right `15 px` count badge for the Agents button (`TB-02`), pulsing (`1.4 s`) when amber (`Warning`).
#[derive(Clone, PartialEq)]
struct ToolbarPulseBadge {
    text: String,
    bg: Color,
    fg: Color,
    pulsing: bool,
    key: DiffKey,
}

impl KeyExt for ToolbarPulseBadge {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ToolbarPulseBadge {
    fn render(&self) -> impl IntoElement {
        let pulse = use_animation_with_dependencies(&self.pulsing, |conf, active| {
            if *active {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::reverse());
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.45, 1.0)
                .duration(motion::AGENTS_ATTENTION_PULSE)
                .ease(Ease::InOut)
                .function(Function::Sine)
        });
        let alpha = if self.pulsing {
            pulse.get().value().clamp(0.45, 1.0)
        } else {
            1.0
        };
        rect()
            .position(Position::new_absolute().top(-4.0).right(-4.0))
            .min_width(Size::px(15.0))
            .height(Size::px(15.0))
            .padding(Gaps::new(0.0, 4.0, 0.0, 4.0))
            .corner_radius(CornerRadius::new_all(999.0))
            .opacity(alpha)
            .background(self.bg)
            .shadow(Shadow::new().y(1.0).blur(2.0).color(Color::from_argb(64, 0, 0, 0)))
            .center()
            .interactive(Interactive::No)
            .child(
                label()
                    .text(self.text.clone())
                    .font_size(9.0)
                    .font_weight(FontWeight::BOLD)
                    .font_family("monospace")
                    .color(self.fg),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::contributions::{ContributionId, ToolbarPlacement, ToolbarPlacementRules};

    fn make_item(id: &str) -> ToolbarItem {
        ToolbarItem {
            id: ContributionId::new(id),
            title: id.to_string(),
            icon: "add".to_string(),
            command: "tab.new".to_string(),
            command_args: Vec::new(),
            tooltip: None,
            badge: None,
            placement: ToolbarPlacement::SidebarTop,
            placement_rules: ToolbarPlacementRules::from_placement(ToolbarPlacement::SidebarTop),
            kind: ToolbarItemKind::Button,
            order: 0,
            visible: true,
            enabled: true,
            source: ContributionSource::BuiltIn,
        }
    }

    #[test]
    fn single_right_narrow_sidebar_overflows_excess_top_buttons() {
        let start = vec![make_item("builtin.app_menu"), make_item("builtin.sidebar_toggle")];
        let end = vec![
            make_item("builtin.back"),
            make_item("builtin.forward"),
            make_item("builtin.reload"),
        ];
        // At 186px with window controls (Single + Right), 5 buttons + 3 caption buttons overflow into `>>`.
        let (vis_start, vis_end, overflow) = partition_sidebar_top_row(&start, &end, true, 186.0);
        assert!(!overflow.is_empty());
        assert_eq!(vis_start[0].id.as_str(), "builtin.app_menu");
        assert_eq!(vis_start.len() + vis_end.len() + overflow.len(), 5);

        // At the fork's narrowest right sidebar, its menu holds Reload and then Compact Mode.
        let (_, _, narrow) = partition_sidebar_top_row(&start, &end, true, 231.5);
        let narrow: Vec<_> = narrow.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(narrow, ["builtin.reload", "builtin.sidebar_toggle"]);

        // Wide sidebar (280px) keeps every button inline with zero overflow.
        let (w_start, w_end, w_overflow) = partition_sidebar_top_row(&start, &end, true, 280.0);
        assert!(w_overflow.is_empty());
        assert_eq!(w_start.len(), 2);
        assert_eq!(w_end.len(), 3);
    }
}
