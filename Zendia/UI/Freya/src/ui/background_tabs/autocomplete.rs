/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! URL inline autofill and floating Liquid Glass autocomplete dropdown for Background Tabs URL inputs.
//!
//! Reuses `BrowserCore`'s address bar ranking, history/bookmark/tab inline autofill, and debounced search suggestions
//! so typing into the Background Tabs top URL bar, centered empty-state URL bar, or inline new-tab composer feels as
//! fast and responsive as Zendia's primary address bar.

use crate::ui::background_tabs::overlay::floating_card_glass;
use crate::ui::kit::icons::favicon_glyph;
use crate::ui::kit::tile::{Plate, plate_color, plate_edge, use_vivid, well_color};
use crate::ui::kit::{Icon, IconSize, use_interactive_feedback, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use zendia_browser_core::address_bar::{
    AddressBarFilter, AddressBarResult, AddressBarResultKind, InlineAutofill, query_address_bar_with_autofill,
};
use zendia_browser_core::model::{BrowserModel, TabId};

/// Debounce delay before fetching live search engine suggestions (matches the primary floating address bar).
pub const BG_SUGGESTIONS_DEBOUNCE_MS: u64 = 100;
/// Maximum number of navigable suggestion rows displayed in the floating autocomplete dropdown.
pub const BG_MAX_AUTOCOMPLETE_ROWS: usize = 6;

/// Resolved navigation action when a user activates an autocomplete suggestion inside Background Tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutocompleteAction {
    NavigateUrl(String),
    SelectBackgroundTab(TabId),
}

/// Ranked navigable suggestions plus optional inline URL autofill suffix for a Background Tabs URL field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutocompleteOutput {
    pub results: Vec<AddressBarResult>,
    pub autofill: Option<InlineAutofill>,
}

/// Queries `BrowserCore`'s address bar engine and filters to navigable destinations (URLs, history, bookmarks, open
/// tabs, synced tabs, and search queries/suggestions).
pub fn query_background_autocomplete(
    model: &BrowserModel,
    raw_query: &str,
    allow_autofill: bool,
    limit: usize,
) -> AutocompleteOutput {
    if raw_query.trim().is_empty() {
        return AutocompleteOutput::default();
    }
    let out = query_address_bar_with_autofill(
        model,
        raw_query,
        AddressBarFilter::All,
        None,
        limit.saturating_add(4),
        allow_autofill,
    );
    let results = out
        .results
        .into_iter()
        .filter(|r| {
            !matches!(
                r.kind,
                AddressBarResultKind::Action { .. } | AddressBarResultKind::Folder { .. }
            )
        })
        .take(limit)
        .collect();
    AutocompleteOutput {
        results,
        autofill: out.autofill,
    }
}

/// Converts a chosen [`AddressBarResult`] into a Background Tabs navigation or selection action.
pub fn action_for_result(model: &BrowserModel, result: &AddressBarResult) -> Option<AutocompleteAction> {
    match &result.kind {
        AddressBarResultKind::NavigateUrl { url, .. }
        | AddressBarResultKind::History { url, .. }
        | AddressBarResultKind::Bookmark { url, .. }
        | AddressBarResultKind::SyncedTab { url, .. } => Some(AutocompleteAction::NavigateUrl(url.clone())),
        AddressBarResultKind::Search { search_url, .. } => Some(AutocompleteAction::NavigateUrl(search_url.clone())),
        AddressBarResultKind::SwitchToTab { tab_id, url, .. } => {
            if model.is_background_tab(*tab_id) {
                Some(AutocompleteAction::SelectBackgroundTab(*tab_id))
            } else {
                Some(AutocompleteAction::NavigateUrl(url.clone()))
            }
        }
        AddressBarResultKind::Action { .. } | AddressBarResultKind::Folder { .. } => None,
    }
}

/// Steps the keyboard highlight index over `count` suggestion rows with wrap-around.
pub fn step_highlight(current: Option<usize>, count: usize, delta: isize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let next = match current {
        Some(idx) => (idx as isize + delta).rem_euclid(count as isize) as usize,
        None if delta >= 0 => 0,
        None => count - 1,
    };
    Some(next)
}

/// Floating Liquid Glass autocomplete suggestions card anchored directly below a Background Tabs URL capsule.
#[derive(Clone, PartialEq)]
pub struct AutocompleteDropdown {
    pub results: Vec<AddressBarResult>,
    pub highlighted: Option<usize>,
    pub top_offset: f32,
    pub on_select: EventHandler<usize>,
    pub on_hover: EventHandler<usize>,
    pub key: DiffKey,
}

impl KeyExt for AutocompleteDropdown {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AutocompleteDropdown {
    fn render(&self) -> impl IntoElement {
        if self.results.is_empty() {
            return rect().into_element();
        }

        let mut list = rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 6.0, 6.0, 6.0))
            .spacing(2.0)
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_pointer_down(|e: Event<PointerEventData>| e.stop_propagation());

        for (idx, result) in self.results.iter().enumerate() {
            let on_select = self.on_select.clone();
            let on_hover = self.on_hover.clone();
            list = list.child(AutocompleteRow {
                result: result.clone(),
                selected: self.highlighted == Some(idx),
                on_select: EventHandler::new(move |_| on_select.call(idx)),
                on_hover: EventHandler::new(move |_| on_hover.call(idx)),
                key: DiffKey::from(&format!("bg-ac-row-{}-{}", idx, result.id)),
            });
        }

        rect()
            .layer(Layer::Relative(40))
            .position(Position::new_absolute().left(0.0).top(self.top_offset))
            .width(Size::percent(100.0))
            .child(
                floating_card_glass(Corners::Fixed(18.0))
                    .width(Size::fill())
                    .child(list),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// One interactive suggestion row inside [`AutocompleteDropdown`].
#[derive(Clone, PartialEq)]
struct AutocompleteRow {
    result: AddressBarResult,
    selected: bool,
    on_select: EventHandler<()>,
    on_hover: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for AutocompleteRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for AutocompleteRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let on_select = self.on_select.clone();
        let on_hover = self.on_hover.clone();

        let bg = if self.selected {
            plate_color(&theme, Plate::Open)
        } else {
            feedback.background(
                Color::TRANSPARENT,
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
            )
        };
        let border = if self.selected {
            plate_edge(&theme)
        } else {
            Border::new().width(0.0).fill(Color::TRANSPARENT)
        };

        let is_primary_accent = self.selected && self.result.heuristic;
        let (disc_bg, icon_color) = if is_primary_accent {
            (vivid.on.to_color(), vivid.ink.to_color())
        } else {
            (well_color(&theme), theme.color(ThemeRole::TextMuted))
        };

        let lead_icon: Element = match &self.result.kind {
            AddressBarResultKind::Search { .. } => Icon::new("search")
                .size(IconSize::Small)
                .color(icon_color)
                .into_element(),
            AddressBarResultKind::NavigateUrl { .. } => Icon::new("globe")
                .size(IconSize::Small)
                .color(icon_color)
                .into_element(),
            AddressBarResultKind::Bookmark { .. } => {
                if let Some(icon) = &self.result.icon {
                    favicon_glyph(icon, IconSize::Small, icon_color)
                } else {
                    Icon::new("bookmark")
                        .size(IconSize::Small)
                        .color(icon_color)
                        .into_element()
                }
            }
            AddressBarResultKind::History { .. } => {
                if let Some(icon) = &self.result.icon {
                    favicon_glyph(icon, IconSize::Small, icon_color)
                } else {
                    Icon::new("history")
                        .size(IconSize::Small)
                        .color(icon_color)
                        .into_element()
                }
            }
            AddressBarResultKind::SwitchToTab { .. } => Icon::new("background-tabs")
                .size(IconSize::Small)
                .color(icon_color)
                .into_element(),
            AddressBarResultKind::SyncedTab { .. } => Icon::new("synced-tabs")
                .size(IconSize::Small)
                .color(icon_color)
                .into_element(),
            AddressBarResultKind::Action { .. } | AddressBarResultKind::Folder { .. } => Icon::new("globe")
                .size(IconSize::Small)
                .color(icon_color)
                .into_element(),
        };

        let trailing_label: Option<&'static str> = match &self.result.kind {
            AddressBarResultKind::Search { .. } => Some("Search"),
            AddressBarResultKind::NavigateUrl { .. } => Some("Go"),
            AddressBarResultKind::SwitchToTab { .. } => Some("Tab"),
            AddressBarResultKind::Bookmark { .. } => Some("Bookmark"),
            AddressBarResultKind::History { .. } => None,
            AddressBarResultKind::SyncedTab { .. } => Some("Synced"),
            _ => None,
        };

        rect()
            .width(Size::fill())
            .height(Size::px(38.0))
            .padding(Gaps::new(0.0, 10.0, 0.0, 8.0))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(bg)
            .border(border)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(9.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |e: Event<PointerEventData>| {
                feedback.on_pointer_over()(e);
                on_hover.call(());
            })
            .on_pointer_out(feedback.on_pointer_out())
            // Execute immediately on primary pointer-down so `TextField`'s outside-click blur cannot unmount the row
            // before selection runs.
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_pointer_down(move |e: Event<PointerEventData>| {
                if e.button().is_none_or(|b| b == MouseButton::Left) {
                    e.stop_propagation();
                    on_select.call(());
                }
            })
            .child(
                rect()
                    .width(Size::px(24.0))
                    .height(Size::px(24.0))
                    .corner_radius(CornerRadius::new_all(12.0))
                    .background(disc_bg)
                    .center()
                    .child(lead_icon),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(7.0)
                    .child(
                        label()
                            .text(self.result.title.clone())
                            .font_size(12.5)
                            .font_weight(if self.selected {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .maybe_child(
                        self.result
                            .subtitle
                            .as_ref()
                            .filter(|s| !s.is_empty() && s.as_str() != self.result.title.as_str())
                            .map(|sub| {
                                label()
                                    .width(Size::flex(1.0))
                                    .text(sub.clone())
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                            }),
                    ),
            )
            .maybe_child(trailing_label.map(|chip| {
                rect()
                    .height(Size::px(20.0))
                    .padding(Gaps::new(0.0, 7.0, 0.0, 7.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .background(well_color(&theme))
                    .center()
                    .child(
                        label()
                            .text(chip)
                            .font_size(10.5)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1),
                    )
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
