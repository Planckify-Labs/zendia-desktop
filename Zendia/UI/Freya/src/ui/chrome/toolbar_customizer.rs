/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Customize Toolbar (the app menu's More Tools): which buttons the toolbar shows, and their order in each of its
//! places, for the current layout. Zen customizes by dragging buttons between the toolbar and a palette; here each
//! button has a switch and can move up or down within its place. The address bar and the menu always stay.

use crate::ui::core_view::use_core;
use crate::ui::kit::{GlassPanel, Icon, IconButton, IconSize, KitSwitch, PopupPresence};
use crate::ui::settings::controls::SettingsButton;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::contributions::{ToolbarArea, ToolbarItem};
use zendia_browser_core::model::toolbar_item_is_fixed;

const PANEL_WIDTH: f32 = 460.0;

/// The toolbar's places, in the order the panel lists them, with the names it gives them.
const AREAS: [(ToolbarArea, &str); 7] = [
    (ToolbarArea::SidebarTopStart, "Sidebar, top left"),
    (ToolbarArea::SidebarTopEnd, "Sidebar, top right"),
    (ToolbarArea::SidebarUrlBar, "Beside the address bar"),
    (ToolbarArea::TopBarStart, "Top bar, start"),
    (ToolbarArea::TopBarCenter, "Top bar, middle"),
    (ToolbarArea::TopBarEnd, "Top bar, end"),
    (ToolbarArea::SidebarBottom, "Sidebar, bottom"),
];

#[derive(Clone, PartialEq)]
pub struct ToolbarCustomizerLayer;

impl Component for ToolbarCustomizerLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut ever_opened = use_state(|| false);
        let open = core
            .read_slices(crate::ui::core_view::SliceMask::LAYOUT)
            .toolbar_customizer_open;
        if open && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if !open && !*ever_opened.peek() {
            return rect().into_element();
        }
        let groups = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::LAYOUT | SliceMask::EXTENSIONS);
            let items = model.customized_toolbar_items();
            AREAS
                .iter()
                .filter_map(|(area, name)| {
                    let mut in_area: Vec<ToolbarItem> = items
                        .iter()
                        .filter(|item| model.layout.toolbar_area_of(item) == Some(*area))
                        .cloned()
                        .collect();
                    in_area.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
                    (!in_area.is_empty()).then_some((*name, in_area))
                })
                .collect::<Vec<(&'static str, Vec<ToolbarItem>)>>()
        };
        let root_size = *Platform::get().current_window().root_size.read();
        let max_list_height = (root_size.height - 220.0).max(240.0);
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let divider = theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color();

        let mut list = rect().width(Size::fill()).spacing(14.0);
        for (name, items) in groups {
            let count = items.len();
            let mut rows = rect().width(Size::fill()).spacing(2.0);
            for (index, item) in items.into_iter().enumerate() {
                let id = item.id.as_str().to_string();
                let fixed = toolbar_item_is_fixed(&id);
                let (core_up, core_down, core_toggle) = (core.clone(), core.clone(), core.clone());
                let (id_up, id_down, id_toggle) = (id.clone(), id.clone(), id.clone());
                rows = rows.child(
                    rect()
                        .key(&id)
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .content(Content::Flex)
                        .spacing(8.0)
                        .padding(Gaps::new(4.0, 4.0, 4.0, 6.0))
                        .child(
                            Icon::new(item.icon.clone())
                                .size(IconSize::Regular)
                                .color(if item.visible { text } else { muted }),
                        )
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .max_lines(1)
                                .text(item.title.clone())
                                .font_size(13.0)
                                .color(if item.visible { text } else { muted }),
                        )
                        .child(
                            IconButton::new("chevron-up", format!("Move {} up", item.title))
                                .size(26.0)
                                .icon_size(IconSize::Small)
                                .disabled(index == 0)
                                .on_press(move |_| {
                                    core_up.invoke_or_log(Command::ToolbarItemMove {
                                        item_id: id_up.clone(),
                                        delta: -1,
                                    });
                                }),
                        )
                        .child(
                            IconButton::new("chevron-down", format!("Move {} down", item.title))
                                .size(26.0)
                                .icon_size(IconSize::Small)
                                .disabled(index + 1 == count)
                                .on_press(move |_| {
                                    core_down.invoke_or_log(Command::ToolbarItemMove {
                                        item_id: id_down.clone(),
                                        delta: 1,
                                    });
                                }),
                        )
                        .child(KitSwitch::new(item.visible).disabled(fixed).on_toggle(move |next| {
                            core_toggle.invoke_or_log(Command::ToolbarItemSetVisible {
                                item_id: id_toggle.clone(),
                                visible: next,
                            });
                        })),
                );
            }
            list = list.child(
                rect()
                    .width(Size::fill())
                    .spacing(4.0)
                    .child(
                        label()
                            .text(name)
                            .font_size(11.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(muted),
                    )
                    .child(rows),
            );
        }

        let (core_reset, core_done, core_escape) = (core.clone(), core.clone(), core.clone());
        PopupPresence::centered(open)
            .animate_on_mount(true)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(70, 0, 0, 0))
            .on_backdrop_mouse_down({
                let core = core.clone();
                move |e: Event<MouseEventData>| {
                    e.stop_propagation();
                    core.invoke_or_log(Command::ToolbarCustomizeClose);
                }
            })
            .on_escape(move |_| {
                core_escape.invoke_or_log(Command::ToolbarCustomizeClose);
            })
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Customize Toolbar")
                    .child(
                        GlassPanel::new()
                            .width(Size::px(PANEL_WIDTH))
                            .padding(Gaps::new(18.0, 18.0, 14.0, 18.0))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .spacing(12.0)
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .spacing(2.0)
                                            .child(
                                                label()
                                                    .text("Customize Toolbar")
                                                    .font_size(16.0)
                                                    .font_weight(FontWeight::SEMI_BOLD)
                                                    .color(text),
                                            )
                                            .child(
                                                label()
                                                    .text("Choose the buttons this layout shows, and their order.")
                                                    .font_size(12.0)
                                                    .color(muted),
                                            ),
                                    )
                                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider))
                                    .child(
                                        ScrollView::new()
                                            .width(Size::fill())
                                            .height(Size::auto())
                                            .max_height(Size::px(max_list_height))
                                            .child(list),
                                    )
                                    .child(rect().width(Size::fill()).height(Size::px(1.0)).background(divider))
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .direction(Direction::Horizontal)
                                            .content(Content::Flex)
                                            .cross_align(Alignment::center())
                                            .spacing(8.0)
                                            .child(
                                                SettingsButton::new("Restore Defaults", move |_| {
                                                    core_reset.invoke_or_log(Command::ToolbarReset);
                                                })
                                                .icon("reload")
                                                .key("toolbar-reset"),
                                            )
                                            .child(rect().width(Size::flex(1.0)))
                                            .child(
                                                SettingsButton::new("Done", move |_| {
                                                    core_done.invoke_or_log(Command::ToolbarCustomizeClose);
                                                })
                                                .primary(true)
                                                .key("toolbar-done"),
                                            ),
                                    ),
                            ),
                    ),
            )
            .into_element()
    }
}
