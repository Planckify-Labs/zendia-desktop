/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the download panels are made of, beyond the tiles of `kit::tile`: the panel itself in the window's middle, its
//! head and its foot, a note, the outline shown while something is asked, and a list of addresses.

use crate::ui::chrome::menus::try_use_menu_state;
use crate::ui::kit::tile::{Plate, TILE_RADIUS, plate_color};
use crate::ui::kit::{
    DiscTone, GlassPanel, IconButton, IconDisc, IconSize, PopupPresence, SteadyCenter, TILE_GAP, Tile,
};
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedTheme, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use zendia_browser_core::downloads::display_host;

/// Between a panel's edge and its tiles.
pub const SHEET_PADDING: f32 = 12.0;
/// The panel's corners, concentric with the tiles in it.
pub const SHEET_RADIUS: f32 = 30.0;
/// The foot: a row of capsules and the room round them.
const FOOT_HEIGHT: f32 = 56.0;

/// A panel in the window's middle.
pub struct Sheet {
    pub open: bool,
    /// Counts the panel's openings, each of which plays it in.
    pub opening: u64,
    /// What a screen reader calls it.
    pub name: &'static str,
    pub width: f32,
    /// A press beside the panel closes it. Not for a panel with things typed or ticked in it.
    pub closes_beside: bool,
    pub on_close: EventHandler<()>,
}

impl Sheet {
    /// The most height a panel may take.
    pub fn room() -> f32 {
        (Platform::get().current_window().root_size.read().height - 40.0).max(320.0)
    }

    /// The panel with `inside` in its glass.
    pub fn show(self, inside: impl IntoElement) -> Element {
        let (beside, escape) = (self.on_close.clone(), self.on_close);
        let closes_beside = self.closes_beside;
        PopupPresence::centered(self.open)
            .open_seq(self.opening)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(70, 0, 0, 0))
            .on_backdrop_mouse_down(move |e: Event<MouseEventData>| {
                e.stop_propagation();
                if closes_beside {
                    beside.call(());
                }
            })
            .on_escape(move |_| escape.call(()))
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt(self.name)
                    .max_width(Size::percent(92.0))
                    .child(
                        SteadyCenter::new(self.opening).child(
                            GlassPanel::new()
                                .width(Size::px(self.width))
                                .padding(Gaps::new_all(0.0))
                                .spacing(0.0)
                                .corner_radius(SHEET_RADIUS)
                                .child(inside),
                        ),
                    ),
            )
            .into_element()
    }
}

/// Gives the keyboard to a panel while it is `open`: Enter would open the row behind it, and Escape close the library.
pub fn use_takes_keys(open: bool) {
    let panels = try_use_menu_state().map(|menus| menus.panels);
    let counted = use_hook(|| Rc::new(Cell::new(false)));
    let count = move |counted: &Cell<bool>, open: bool| {
        if let Some(mut panels) = panels
            && counted.replace(open) != open
        {
            let others = *panels.peek();
            panels.set(if open { others + 1 } else { others.saturating_sub(1) });
        }
    };
    count(&counted, open);
    use_drop(move || count(&counted, false));
}

/// Counts how often a panel opened: `open` going from no to yes.
pub fn use_openings(open: bool) -> u64 {
    use_takes_keys(open);
    let mut openings = use_state(|| 0u64);
    let mut was_open = use_state(|| false);
    if *was_open.peek() != open {
        was_open.set(open);
        if open {
            let next = *openings.peek() + 1;
            openings.set(next);
        }
    }
    *openings.read()
}

/// A panel's tiles, which scroll when the window is short, over its foot, which stays.
pub fn sheet_inside(room: f32, tiles: Rect, foot: impl IntoElement) -> Rect {
    rect()
        .width(Size::fill())
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::auto())
                .max_height(Size::px(room - FOOT_HEIGHT))
                .child(
                    tiles
                        .width(Size::fill())
                        .padding(Gaps::new(SHEET_PADDING, SHEET_PADDING, 8.0, SHEET_PADDING)),
                ),
        )
        .child(foot)
}

/// A panel's foot: something to know at the left, the capsules at the right.
pub fn sheet_foot(theme: &ResolvedTheme, note: impl Into<String>, buttons: Vec<Element>) -> Rect {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .padding(Gaps::new(4.0, SHEET_PADDING, SHEET_PADDING, SHEET_PADDING + 4.0))
        .child(
            label()
                .width(Size::flex(1.0))
                .text(note.into())
                .font_size(12.0)
                .max_lines(2)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .children(buttons)
}

/// Room between two tiles of a column whose parts open and close.
pub fn gap() -> Rect {
    rect().height(Size::px(TILE_GAP))
}

/// What a tile opens, in a tile of its own under it.
pub fn drawer_tile(inside: impl IntoElement) -> Rect {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(TILE_GAP, 0.0, 0.0, 0.0))
        .child(Tile::new().spacing(9.0).child(inside.into_element()))
}

/// Tiles side by side.
pub fn tile_row() -> Rect {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(TILE_GAP)
}

/// The top of a panel: a disc, what the panel is about, a line of facts, and the way out.
#[derive(Clone, PartialEq)]
pub struct SheetHead {
    icon: String,
    /// Shown in place of the icon's disc.
    mark: Option<Element>,
    tone: DiscTone,
    active: bool,
    title: String,
    facts: String,
    on_close: EventHandler<()>,
}

impl SheetHead {
    pub fn new(
        icon: impl Into<String>,
        title: impl Into<String>,
        facts: impl Into<String>,
        on_close: impl Into<EventHandler<()>>,
    ) -> Self {
        Self {
            icon: icon.into(),
            mark: None,
            tone: DiscTone::Off,
            active: false,
            title: title.into(),
            facts: facts.into(),
            on_close: on_close.into(),
        }
    }

    pub fn tone(mut self, tone: DiscTone) -> Self {
        self.tone = tone;
        self
    }

    /// The panel is about something with a picture of its own, 46 across.
    pub fn mark(mut self, mark: impl IntoElement) -> Self {
        self.mark = Some(mark.into_element());
        self
    }

    /// Its icon moves: what it stands for is going on.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

impl Component for SheetHead {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let on_close = self.on_close.clone();
        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .padding(Gaps::new(4.0, 4.0, 6.0, 4.0))
            .child(self.mark.clone().unwrap_or_else(|| {
                IconDisc::new(self.icon.clone())
                    .size(46.0)
                    .icon_size(IconSize::Large)
                    .tone(self.tone)
                    .active(self.active)
                    .into_element()
            }))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(2.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.title.clone())
                            .font_size(15.0)
                            .font_weight(FontWeight::BOLD)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .maybe_child((!self.facts.is_empty()).then(|| {
                        label()
                            .width(Size::fill())
                            .text(self.facts.clone())
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(theme.color(ThemeRole::TextMuted))
                    })),
            )
            .child(
                IconButton::new("close", "Close")
                    .size(28.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| on_close.call(())),
            )
    }
}

/// Something to know before going on: a disc, what it is, and the words that explain it.
#[derive(Clone, PartialEq)]
pub struct Notice {
    pub icon: &'static str,
    pub tone: DiscTone,
    pub title: String,
    pub words: String,
}

impl Component for Notice {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        Tile::new().child(
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .child(IconDisc::new(self.icon).size(36.0).tone(self.tone))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.title.clone())
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .max_lines(2)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.words.clone())
                                .font_size(12.0)
                                .max_lines(6)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                ),
        )
    }
}

/// Tiles still empty, where something is being asked for: rows of so many tiles, so tall.
#[derive(Clone, PartialEq)]
pub struct Ghosts(pub &'static [(usize, f32)]);

impl Component for Ghosts {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let breath = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            conf.on_finish(OnFinish::reverse());
            AnimNum::new(0.45, 1.0)
                .duration(motion::LOADING_BAR_PASS)
                .function(Function::Sine)
                .ease(Ease::InOut)
        });
        let breath = if use_glass_appearance().reduce_motion {
            1.0
        } else {
            breath.get().value()
        };
        rect()
            .width(Size::fill())
            .spacing(TILE_GAP)
            .children(self.0.iter().enumerate().map(|(index, (count, height))| {
                tile_row()
                    .key(index)
                    .children((0..*count).map(|tile| {
                        rect()
                            .key(tile)
                            .width(Size::flex(1.0))
                            .height(Size::px(*height))
                            .corner_radius(CornerRadius::new_all(TILE_RADIUS.min(height / 2.0)))
                            .background(plate_color(&theme, Plate::Rest))
                            .opacity(breath)
                            .into_element()
                    }))
                    .into_element()
            }))
    }
}

/// What an address is called in a list: the last part of its path, or its site when it has none.
fn link_name(address: &str) -> String {
    let path = address.split(['?', '#']).next().unwrap_or(address);
    let path = path.split_once("://").map_or(path, |(_, rest)| rest);
    match path.trim_end_matches('/').rsplit_once('/') {
        Some((_, name)) if !name.is_empty() => name.replace("%20", " "),
        _ => display_host(address),
    }
}

const ADDRESS_ROW: f32 = 30.0;

/// Addresses by name, with the site each is on.
#[derive(Clone, PartialEq)]
pub struct AddressList {
    pub addresses: Vec<String>,
    /// How many rows are seen before it scrolls.
    pub rows: f32,
}

impl Component for AddressList {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (text, muted) = (theme.color(ThemeRole::Text), theme.color(ThemeRole::TextMuted));
        let count = self.addresses.len();
        // Room for the longest number.
        let number_width = 8.0 * count.to_string().len() as f32 + 2.0;
        VirtualScrollView::new_with_data(
            self.addresses.clone(),
            move |VirtualItem { index, .. }: VirtualItem, addresses: &Vec<String>| {
                let address = addresses.get(index).cloned().unwrap_or_default();
                rect()
                    .key(index)
                    .width(Size::fill())
                    .height(Size::px(ADDRESS_ROW))
                    // Clear of the scrollbar.
                    .padding(Gaps::new(0.0, 14.0, 0.0, 6.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        label()
                            .width(Size::px(number_width))
                            .text((index + 1).to_string())
                            .text_align(TextAlign::Right)
                            .font_size(12.0)
                            .color(muted),
                    )
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(link_name(&address))
                            .font_size(13.0)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(text),
                    )
                    .child(
                        label()
                            .max_width(Size::px(180.0))
                            .text(display_host(&address))
                            .font_size(12.0)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(muted),
                    )
                    .into_element()
            },
        )
        .length(count)
        .item_size(ADDRESS_ROW)
        .width(Size::fill())
        .height(Size::px(
            (count as f32 * ADDRESS_ROW).clamp(ADDRESS_ROW, self.rows * ADDRESS_ROW),
        ))
    }
}

/// `1 address`, `120 addresses`.
pub fn counted(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_called_by_their_last_part() {
        assert_eq!(link_name("https://a.example.net/dir/x%20y.iso?key=1"), "x y.iso");
        assert_eq!(link_name("https://a.example.net/dir/"), "dir");
        assert_eq!(link_name("https://www.example.net/"), "example.net");
        assert_eq!(link_name("https://example.net"), "example.net");
        assert_eq!(counted(1, "link", "links"), "1 link");
        assert_eq!(counted(0, "link", "links"), "0 links");
    }
}
