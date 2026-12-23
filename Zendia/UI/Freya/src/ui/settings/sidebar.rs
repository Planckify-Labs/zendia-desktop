/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The settings' pages: a tile beside them with the search field and a disc for each page. The disc of the page being
//! shown is lit, a lens glides to it, and a page that is one choice says it at the row's end ("Vim Mode, On").

use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, lens_color, plate_color};
use crate::ui::kit::{
    Icon, IconDisc, IconSize, SelectionPlate, Tile, focus_ring_border, mix_color, use_interactive_feedback,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{BrowserModel, ThemeScheme};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::sync::SyncAccountStatus;

/// The tile's distance from the window's edge.
pub const SIDEBAR_EDGE: f32 = 10.0;
/// The tile's corners.
const SIDEBAR_RADIUS: f32 = 26.0;
const SIDEBAR_PADDING: f32 = 10.0;
const ROW: f32 = 36.0;
/// The room between two sections.
const SECTION_GAP: f32 = 10.0;

/// The pages, by section.
const SECTIONS: [&[SettingsGroupId]; 4] = [
    SettingsGroupId::BROWSER_GROUPS,
    SettingsGroupId::ZEN_GROUPS,
    SettingsGroupId::ZENDIA_GROUPS,
    SettingsGroupId::MODULE_GROUPS,
];

/// How far down the list `group`'s row is.
fn row_top(group: SettingsGroupId) -> Option<f32> {
    let mut top = 0.0;
    for section in SECTIONS {
        if let Some(index) = section.iter().position(|other| *other == group) {
            return Some(top + ROW * index as f32);
        }
        top += ROW * section.len() as f32 + SECTION_GAP;
    }
    None
}

/// What a page is set to, for the pages that are one choice.
fn page_state(model: &BrowserModel, group: SettingsGroupId) -> Option<String> {
    let on = |on: bool| if on { "On" } else { "Off" }.to_string();
    match group {
        SettingsGroupId::Search => Some(model.search_engine.name.clone()),
        SettingsGroupId::LookAndFeel => Some(
            match model.theme.scheme {
                ThemeScheme::System => "System",
                ThemeScheme::Light => "Light",
                ThemeScheme::Dark => "Dark",
            }
            .to_string(),
        ),
        SettingsGroupId::Glance => Some(on(model.settings.glance_enabled)),
        SettingsGroupId::Vim => Some(on(model.vim_mode_enabled)),
        SettingsGroupId::Sync => Some(on(model.sync.status == SyncAccountStatus::SignedIn)),
        SettingsGroupId::Agents => {
            let id = model.default_agent_id.as_ref()?;
            model
                .agents
                .iter()
                .find(|agent| agent.id == *id)
                .map(|agent| agent.name.clone())
        }
        SettingsGroupId::WebChat => {
            let id = model.active_chat_site_id.as_ref()?;
            model
                .chat_sites
                .iter()
                .find(|site| site.id == *id)
                .map(|site| site.name.clone())
        }
        _ => None,
    }
}

#[derive(Clone, PartialEq)]
pub struct SettingsSidebar {
    pub active_group: SettingsGroupId,
    pub searching: bool,
    pub compact: bool,
    /// The search field, over the pages.
    pub search: Element,
    pub on_select_group: EventHandler<SettingsGroupId>,
}

impl SettingsSidebar {
    pub fn width(compact: bool) -> f32 {
        if compact { 204.0 } else { 252.0 }
    }
}

impl Component for SettingsSidebar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let on_select = self.on_select_group.clone();
        let states: Vec<(SettingsGroupId, String)> = {
            let model = core.model().read();
            SettingsGroupId::ALL
                .iter()
                .filter_map(|group| page_state(&model, *group).map(|state| (*group, state)))
                .collect()
        };
        let open_ladybird_core = core.clone();
        let about_core = core.clone();
        let compact = self.compact;

        let nav_item = |group: SettingsGroupId| {
            let handler = on_select.clone();
            SettingsNavRow {
                label: group.label().to_string(),
                icon: group.icon().to_string(),
                active: !self.searching && self.active_group == group,
                state: states
                    .iter()
                    .find(|(other, _)| *other == group)
                    .filter(|_| !compact)
                    .map(|(_, state)| state.clone()),
                leaves: false,
                hint_badge: crate::ui::settings::settings_vim_hint_for_group(group),
                on_press: EventHandler::new(move |_| handler.call(group)),
                key: DiffKey::from(&group.as_str()),
            }
        };
        let gap = || rect().width(Size::fill()).height(Size::px(SECTION_GAP));

        let mut rows = rect().width(Size::fill());
        for section in SECTIONS {
            rows = rows.children(section.iter().copied().map(nav_item)).child(gap());
        }
        let rows = rows
            .child(SettingsNavRow {
                label: "Ladybird Settings".to_string(),
                icon: "engine-settings".to_string(),
                active: false,
                state: None,
                leaves: true,
                hint_badge: crate::ui::settings::settings_vim_hint_for_link("ladybird"),
                on_press: EventHandler::new(move |_| {
                    open_ladybird_core.invoke_or_log(Command::TabNew {
                        url: Some("about:settings".to_string()),
                        after: None,
                        activate: true,
                    });
                }),
                key: DiffKey::from(&"about-settings-link"),
            })
            .child(SettingsNavRow {
                label: "About Zendia".to_string(),
                icon: "info".to_string(),
                active: false,
                state: None,
                leaves: true,
                hint_badge: crate::ui::settings::settings_vim_hint_for_link("about"),
                on_press: EventHandler::new(move |_| {
                    about_core.invoke_or_log(Command::AppAbout);
                }),
                key: DiffKey::from(&"about-zendia-link"),
            });
        let target = (!self.searching)
            .then(|| row_top(self.active_group))
            .flatten()
            .map(|top| (top, ROW));

        rect()
            .width(Size::px(Self::width(compact)))
            .height(Size::fill())
            .padding(Gaps::new(SIDEBAR_EDGE, 0.0, SIDEBAR_EDGE, SIDEBAR_EDGE))
            .child(
                Tile::new()
                    .radius(SIDEBAR_RADIUS)
                    .padding(Gaps::new(SIDEBAR_PADDING, SIDEBAR_PADDING, 0.0, SIDEBAR_PADDING))
                    .spacing(SIDEBAR_PADDING)
                    .height(Size::fill())
                    .child(self.search.clone())
                    .child(
                        ScrollView::new()
                            .width(Size::fill())
                            .height(Size::fill())
                            .show_scrollbar(false)
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(0.0, 0.0, SIDEBAR_PADDING, 0.0))
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            // First, so it lies under the rows.
                                            .child(
                                                SelectionPlate::new(target, lens_color(&theme))
                                                    .corner_radius(ROW / 2.0),
                                            )
                                            .child(rows),
                                    ),
                            ),
                    ),
            )
    }
}

#[derive(Clone, PartialEq)]
struct SettingsNavRow {
    label: String,
    icon: String,
    active: bool,
    /// What the page is set to.
    state: Option<String>,
    /// It opens something outside the settings.
    leaves: bool,
    hint_badge: Option<String>,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SettingsNavRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SettingsNavRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let feedback_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();
        // Under the lens the row draws no highlight of its own.
        let hover = if self.active {
            Color::TRANSPARENT
        } else {
            plate_color(&theme, Plate::Rest)
        };
        let padding = Gaps::new(0.0, 12.0, 0.0, 5.0);
        let quiet = mix_color(
            theme.color(ThemeRole::TextMuted),
            theme.color(ThemeRole::Text),
            if self.active { 0.6 } else { 0.0 },
        );

        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Capsule, padding))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(match &self.state {
                    Some(state) => format!("{}: {state}", self.label),
                    None => self.label.clone(),
                })
                .width(Size::fill())
                .height(Size::px(ROW))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(ROW / 2.0))
                .background(feedback.background(Color::TRANSPARENT, hover, hover))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(9.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_press.call(()))
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                        e.stop_propagation();
                    }
                })
                .child(
                    IconDisc::new(self.icon.clone())
                        .size(26.0)
                        .icon_size(IconSize::Regular)
                        .on(self.active),
                )
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(self.label.clone())
                        .font_size(13.0)
                        .font_weight(if self.active {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .maybe_child(self.state.as_ref().filter(|_| self.hint_badge.is_none()).map(|state| {
                    label()
                        .text(state.clone())
                        .font_size(12.0)
                        .color(quiet)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .max_width(Size::px(84.0))
                }))
                .maybe_child(
                    (self.leaves && self.hint_badge.is_none())
                        .then(|| Icon::new("pop-out").size(IconSize::Small).role(ThemeRole::TextMuted)),
                )
                .maybe_child(self.hint_badge.as_ref().map(|badge| {
                    rect()
                        .height(Size::px(16.0))
                        .padding(Gaps::new(0.0, 5.0, 0.0, 5.0))
                        .corner_radius(CornerRadius::new_all(4.0))
                        .background(theme.color(ThemeRole::Hint))
                        .center()
                        .child(
                            label()
                                .text(badge.clone())
                                .font_size(11.0)
                                .font_weight(FontWeight::BOLD)
                                .font_family("monospace")
                                .color(theme.color(ThemeRole::HintText)),
                        )
                })),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_has_a_row_and_the_lens_finds_it() {
        let mut tops: Vec<f32> = SettingsGroupId::ALL
            .iter()
            .map(|group| row_top(*group).unwrap_or_else(|| panic!("{group:?} has no row")))
            .collect();
        assert_eq!(tops[0], 0.0);
        tops.sort_by(f32::total_cmp);
        assert!(tops.windows(2).all(|pair| pair[1] - pair[0] >= ROW));
    }
}
