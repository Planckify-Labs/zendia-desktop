/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Tab Management, Spaces, and Glance settings groups.

use crate::ui::core_view::use_core;
use crate::ui::kit::{ControlTile, IconSize, SpaceIcon, TILE_GAP, use_interactive_feedback};
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsPalette, section_heading,
    section_heading_with_action, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::settings::tiles::{SettingTile, state_tag, tile_grid, use_page_width};
use crate::ui::theme::{Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::library::LibrarySection;
use zendia_browser_core::model::Space;
use zendia_browser_core::settings::{GlanceTrigger, PinnedTabCloseBehavior, SettingsGroupId};
use zendia_module_api::ui::UiTone;

/// Tab Management group (Workspaces tab behavior + Pinned Tabs & Essentials), matching `settings-tab-management-*.png`.
#[derive(Clone, PartialEq)]
pub struct TabManagementGroup;

impl Component for TabManagementGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let width = use_page_width();
        let settings = core.model().read().settings.clone();

        let close_core = core.clone();
        let reset_core = core.clone();
        let close_options: Vec<(String, String)> = PinnedTabCloseBehavior::ALL
            .iter()
            .map(|opt| (opt.as_str().to_string(), opt.label().to_string()))
            .collect();

        let tile =
            |setting, icon, title, detail: &str| SettingTile::new(setting, icon, title).detail(detail).into_element();

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading_with_action(
                "Tab Management",
                Some("How tabs belong to spaces, what Ctrl+Tab goes through, and what pinned tabs do."),
                Some(
                    SettingsButton::new("Reset", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::TabManagement,
                        });
                    })
                    .icon("reset")
                    .key("reset-tab-mgmt")
                    .into_element(),
                ),
            ))
            .child(settings_group_section(vec![
                subsection_heading("Ctrl+Tab", None),
                tile_grid(
                    width,
                    vec![
                        tile(
                            "tabs.ctrl_tab_switches_recent",
                            "recent-tabs",
                            "Last two tabs",
                            "Switches between the two tabs you used last",
                        ),
                        tile(
                            "tabs.ctrl_tab_ignore_pending",
                            "sleeping-tab",
                            "Skip pending tabs",
                            "Passes over tabs that have not loaded yet",
                        ),
                        tile(
                            "tabs.ctrl_tab_cycle_by_attribute",
                            "tabs",
                            "Stay in the group",
                            "Goes through the Essentials only, or this space's tabs only",
                        ),
                    ],
                ),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Closing a tab", None),
                tile_grid(
                    width,
                    vec![
                        tile(
                            "tabs.select_recently_used_on_close",
                            "history",
                            "Show the last used tab",
                            "The tab you used before comes back, not the next one in the list",
                        ),
                        tile(
                            "tabs.close_on_back_with_no_history",
                            "back",
                            "Back closes the tab",
                            "With nothing to go back to, it closes and shows the tab that opened it",
                        ),
                    ],
                ),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Spaces and containers", None),
                tile_grid(
                    width,
                    vec![
                        tile(
                            "workspaces.force_container_workspace",
                            "space-routing",
                            "Follow the container",
                            "A container's tab opens in the space that has it as its default",
                        ),
                        tile(
                            "workspaces.hide_default_container_indicator",
                            "container",
                            "Hide the default mark",
                            "No mark in the tab bar for the default container",
                        ),
                        tile(
                            "workspaces.sync_only_pinned_tabs",
                            "sync",
                            "Sync pinned tabs only",
                            "Other tabs of a space stay on this device",
                        ),
                    ],
                ),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Pinned tabs and Essentials", None),
                tile_grid(
                    width,
                    vec![
                        tile(
                            "pinned.restore_url_on_startup",
                            "pin",
                            "Restore at startup",
                            "Pinned tabs go back to the page they were pinned at",
                        ),
                        tile(
                            "pinned.separate_essentials",
                            "essentials",
                            "Essentials per container",
                            "Each container keeps Essentials of its own",
                        ),
                    ],
                ),
                settings_card(vec![
                    SettingsDropdownRow::new(
                        "Ctrl+W on a pinned tab",
                        settings.pinned_tab_close_behavior.as_str(),
                        close_options,
                        move |val: String| {
                            close_core.invoke_or_log(Command::SettingsSet {
                                key: "pinned.close_shortcut_behavior".to_string(),
                                value: val,
                            });
                        },
                    )
                    .description("What the close shortcut does there.")
                    .key("pinned-close-behavior")
                    .into_element(),
                ]),
            ]))
    }
}

/// Spaces group: session continuity, active spaces overview, and a button that opens the space creation form.
#[derive(Clone, PartialEq)]
pub struct SpacesGroup;

impl Component for SpacesGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (spaces, active_space, routing_rules_count) = {
            let model = core.model().read();
            (
                model.spaces.clone(),
                model.active_space,
                model.space_routing.rules.len(),
            )
        };

        let core_create = core.clone();
        let core_routing = core.clone();

        let space_rows: Vec<Element> = spaces
            .iter()
            .map(|space| {
                let sw_core = core.clone();
                let sid = space.id;
                SpaceSummaryRow {
                    space: space.clone(),
                    active: active_space == Some(space.id),
                    on_switch: EventHandler::new(move |_| {
                        sw_core.invoke_or_log(Command::SpaceSwitch { space_id: sid });
                    }),
                    key: DiffKey::from(&space.id.0),
                }
                .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading(
                "Spaces",
                Some("Tabs, pinned items and colours, kept apart. A space's colours and icon are in its header in the sidebar."),
            ))
            .child(settings_group_section(vec![
                subsection_heading("Your spaces", None),
                settings_card(space_rows),
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .spacing(TILE_GAP)
                    .child(
                        SettingsButton::new("New Space…", move |_| {
                            core_create.invoke_or_log(Command::SpaceCreateFormOpen);
                        })
                        .icon("add")
                        .primary(true)
                        .key("create-space-btn"),
                    )
                    .into_element(),
            ]))
            .child(settings_group_section(vec![
                subsection_heading("Startup and routing", None),
                tile_grid(
                    use_page_width(),
                    vec![
                        SettingTile::new("spaces.continue_where_left_off", "restart", "Continue where you left off")
                            .detail("Your spaces and tabs come back when Zendia starts")
                            .into_element(),
                        ControlTile::new(
                            "space-routing",
                            "Space routing",
                            match routing_rules_count {
                                0 => "No rules".to_string(),
                                1 => "1 rule".to_string(),
                                count => format!("{count} rules"),
                            },
                        )
                        .detail("Websites that always open in a space of your choice")
                        .on_press(move |()| {
                            core_routing.invoke_or_log(Command::LibraryOpen {
                                section: Some(LibrarySection::SpaceRouting),
                            });
                        })
                        .into_element(),
                    ],
                ),
            ]))
    }
}

#[derive(Clone, PartialEq)]
struct SpaceSummaryRow {
    space: Space,
    active: bool,
    on_switch: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SpaceSummaryRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SpaceSummaryRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let feedback = use_interactive_feedback(true);
        let on_switch = self.on_switch.clone();
        let dot = self
            .space
            .gradient
            .stops
            .first()
            .map_or_else(|| theme.rgba(ThemeRole::Accent), |(r, g, b)| Rgba::rgb(*r, *g, *b));
        let dot_color = dot.to_color();
        let light = 0.299 * f32::from(dot.r) + 0.587 * f32::from(dot.g) + 0.114 * f32::from(dot.b);
        let on_dot = if light > 150.0 {
            Color::from_rgb(0x1f, 0x24, 0x30)
        } else {
            Color::WHITE
        };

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
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    // The space's own colour, with its icon in it.
                    .child(
                        rect()
                            .width(Size::px(32.0))
                            .height(Size::px(32.0))
                            .corner_radius(CornerRadius::new_all(16.0))
                            .background(dot_color)
                            .center()
                            .child(
                                SpaceIcon::new(if self.space.icon.is_empty() {
                                    "layers".to_string()
                                } else {
                                    self.space.icon.clone()
                                })
                                .size(IconSize::Regular)
                                .color(on_dot),
                            ),
                    )
                    .child(
                        label()
                            .text(self.space.name.clone())
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .maybe_child(self.active.then(|| state_tag("Current", UiTone::Success))),
            )
            .maybe_child(
                (!self.active).then(|| SettingsButton::new("Switch", move |_| on_switch.call(())).key("sw-btn")),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Glance group: enable toggle and link-click trigger modifier.
#[derive(Clone, PartialEq)]
pub struct GlanceGroup;

impl Component for GlanceGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let settings = core.model().read().settings.clone();

        let core_trigger = core.clone();
        let core_reset = core.clone();
        let trigger_options: Vec<(String, String)> = GlanceTrigger::ALL
            .iter()
            .map(|t| (t.as_str().to_string(), t.label().to_string()))
            .collect();

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading_with_action(
                "Glance",
                Some("Look at a link in a card over the page, without opening a tab."),
                Some(
                    SettingsButton::new("Reset", move |_| {
                        core_reset.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Glance,
                        });
                    })
                    .icon("reset")
                    .key("reset-glance")
                    .into_element(),
                ),
            ))
            .child(settings_group_section(vec![
                SettingTile::new("glance.enabled", "glance", "Glance")
                    .detail("A click with the key below held opens the link in a card")
                    .into_element(),
                settings_card(vec![
                    SettingsChoiceRow::new(
                        "Key to hold",
                        settings.glance_trigger.as_str(),
                        trigger_options,
                        move |val: String| {
                            core_trigger.invoke_or_log(Command::SettingsSet {
                                key: "glance.trigger".to_string(),
                                value: val,
                            });
                        },
                    )
                    .description("Hold it while you click a link.")
                    .key("glance-trigger")
                    .into_element(),
                ]),
            ]))
    }
}
