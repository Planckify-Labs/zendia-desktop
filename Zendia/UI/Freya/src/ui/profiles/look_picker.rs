/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`LookPicker`]: the avatars, symbols and colours a profile's mark can have.

use super::mark::{ProfileMark, mark_color};
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, plate_color};
use crate::ui::kit::{Icon, IconSize, SpaceIcon, Tile, use_interactive_feedback, use_vivid};
use crate::ui::liquid_glass::Corners;
use crate::ui::spaces::try_use_space_editing_state;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::profiles::avatar::Avatar;
use zendia_browser_core::profiles::look::{ProfileColour, ProfileLook, ProfileSymbol, letter_of};

const PER_ROW: usize = 6;
const CELL_HEIGHT: f32 = 40.0;
const AVATAR_SIZE: f32 = 32.0;
/// How tall the picker is: a row of avatars, two of symbols and one of colours in their tile.
pub const LOOK_PICKER_HEIGHT: f32 = 4.0 * CELL_HEIGHT + 3.0 * 6.0 + 2.0 * 8.0;

/// One part of a mark, as somebody picked it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookPart {
    Symbol(ProfileSymbol),
    Colour(ProfileColour),
}

impl LookPart {
    pub fn symbol(self) -> Option<ProfileSymbol> {
        match self {
            Self::Symbol(symbol) => Some(symbol),
            Self::Colour(_) => None,
        }
    }

    pub fn colour(self) -> Option<ProfileColour> {
        match self {
            Self::Symbol(_) => None,
            Self::Colour(colour) => Some(colour),
        }
    }
}

/// What a cell is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    Avatar(Avatar),
    OtherAvatars,
    Part(LookPart),
}

#[derive(Clone, PartialEq)]
pub struct LookPicker {
    look: ProfileLook,
    letter: String,
    colours_window: bool,
    on_pick: EventHandler<LookPart>,
}

impl LookPicker {
    pub fn new(look: ProfileLook, name: &str, on_pick: impl Into<EventHandler<LookPart>>) -> Self {
        let letter = letter_of(name);
        Self {
            look,
            letter: if letter.is_empty() { "A".to_string() } else { letter },
            colours_window: false,
            on_pick: on_pick.into(),
        }
    }

    /// Whether a colour picked here is this window's too. It shows the space's meanwhile, not vim mode's.
    pub fn colours_window(mut self, colours_window: bool) -> Self {
        self.colours_window = colours_window;
        self
    }
}

impl Component for LookPicker {
    fn render(&self) -> impl IntoElement {
        let pickers = try_use_space_editing_state()
            .filter(|_| self.colours_window)
            .map(|spaces| spaces.profile_colour_pickers);
        use_hook(move || {
            if let Some(mut pickers) = pickers {
                *pickers.write() += 1;
            }
        });
        use_drop(move || {
            if let Some(mut pickers) = pickers {
                let left = pickers.peek().saturating_sub(1);
                pickers.set(left);
            }
        });
        // The avatar the others are offered beside. One that comes from elsewhere takes its place.
        let mut first = use_state(|| None::<Avatar>);
        let mut turn = use_state(|| 0usize);
        let worn = self.look.symbol.avatar();
        let mut offers = {
            let first = first
                .peek()
                .or(worn)
                .unwrap_or_else(|| Avatar::for_name(&self.letter, &[]));
            first.offers(*turn.read())
        };
        if let Some(worn) = worn.filter(|worn| !offers.contains(worn)) {
            offers = worn.offers(*turn.peek());
        }
        first.set_if_modified(Some(offers[0]));
        let (on_pick, look) = (self.on_pick.clone(), self.look);
        let on_press = EventHandler::new(move |cell: Cell| match cell {
            Cell::Avatar(avatar) => on_pick.call(LookPart::Symbol(ProfileSymbol::Avatar(avatar))),
            Cell::Part(part) => on_pick.call(part),
            Cell::OtherAvatars => {
                // The one it has stays, so it can be taken back.
                if let Some(worn) = worn {
                    first.set(Some(worn));
                }
                *turn.write() += 1;
            }
        });
        let row = |cells: Vec<Cell>| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .children(cells.into_iter().enumerate().map(|(place, cell)| {
                    LookCell {
                        cell,
                        place,
                        chosen: match cell {
                            Cell::Avatar(avatar) => worn == Some(avatar),
                            Cell::OtherAvatars => false,
                            Cell::Part(LookPart::Symbol(symbol)) => symbol == look.symbol,
                            Cell::Part(LookPart::Colour(colour)) => colour == look.colour,
                        },
                        colour: look.colour,
                        letter: self.letter.clone(),
                        on_press: on_press.clone(),
                    }
                    .into_element()
                }))
        };
        Tile::new()
            .radius(18.0)
            .padding(Gaps::new_all(8.0))
            .spacing(6.0)
            .child(row(offers
                .into_iter()
                .map(Cell::Avatar)
                .chain([Cell::OtherAvatars])
                .collect()))
            .children(ProfileSymbol::ALL.chunks(PER_ROW).map(|symbols| {
                let symbols = symbols.iter().copied().map(LookPart::Symbol);
                row(symbols.map(Cell::Part).collect()).into_element()
            }))
            .child(row(ProfileColour::ALL
                .into_iter()
                .map(|colour| Cell::Part(LookPart::Colour(colour)))
                .collect()))
    }
}

#[derive(Clone, PartialEq)]
struct LookCell {
    cell: Cell,
    /// Where in its row it is.
    place: usize,
    chosen: bool,
    colour: ProfileColour,
    letter: String,
    on_press: EventHandler<Cell>,
}

impl Component for LookCell {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let cell = self.cell;
        let text = theme.color(ThemeRole::Text);
        let ring = |size: f32, face: Element| {
            rect()
                .width(Size::px(size))
                .height(Size::px(size))
                .corner_radius(CornerRadius::new_all(size / 2.0))
                .center()
                .maybe(self.chosen, |ring| {
                    ring.border(Border::new().width(2.5).alignment(BorderAlignment::Inner).fill(text))
                })
                .child(face)
                .into_element()
        };
        let (name, lit, face): (String, bool, Element) = match cell {
            Cell::Avatar(avatar) => {
                let look = ProfileLook {
                    symbol: ProfileSymbol::Avatar(avatar),
                    colour: self.colour,
                };
                let mark = ProfileMark::new(look, "").size(AVATAR_SIZE).into_element();
                (avatar.label(), false, ring(CELL_HEIGHT, mark))
            }
            Cell::OtherAvatars => {
                let face = Icon::new("reload").size(IconSize::Regular).color(text).into_element();
                ("Other avatars".to_string(), false, face)
            }
            Cell::Part(LookPart::Symbol(symbol)) => {
                let ink = if self.chosen { vivid.ink.to_color() } else { text };
                let face = match symbol.icon() {
                    Some(icon) => SpaceIcon::new(icon).size(IconSize::Large).color(ink).into_element(),
                    None => label()
                        .text(self.letter.clone())
                        .font_size(18.0)
                        .font_weight(FontWeight::BOLD)
                        .max_lines(1)
                        .color(ink)
                        .into_element(),
                };
                (symbol.label().into_owned(), self.chosen, face)
            }
            Cell::Part(LookPart::Colour(colour)) => {
                let disc = rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(13.0))
                    .background(mark_color(colour))
                    .into_element();
                (colour.label().to_string(), false, ring(36.0, disc))
            }
        };
        let (rest, hover, pressed) = if lit {
            let on = vivid.on;
            (
                on.to_color(),
                on.with_alpha(0.9).to_color(),
                on.with_alpha(0.8).to_color(),
            )
        } else {
            (
                Color::TRANSPARENT,
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
            )
        };
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(13.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(if cell == Cell::OtherAvatars {
                    AccessibilityRole::Button
                } else {
                    AccessibilityRole::RadioButton
                })
                .a11y_alt(if self.chosen { format!("{name}, chosen") } else { name })
                .width(Size::flex(1.0))
                .height(Size::px(CELL_HEIGHT))
                .corner_radius(CornerRadius::new_all(13.0))
                .background(feedback.background(rest, hover, pressed))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(cell);
                })
                .child(face),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        // The avatars change in their places.
        DiffKey::from(&self.place)
    }
}
