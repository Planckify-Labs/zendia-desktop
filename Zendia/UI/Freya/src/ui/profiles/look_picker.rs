/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`LookPicker`]: the symbols and colours a profile's mark can have.

use super::mark::mark_color;
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, plate_color};
use crate::ui::kit::{IconSize, SpaceIcon, Tile, use_interactive_feedback, use_vivid};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::profiles::look::{ProfileColour, ProfileLook, ProfileSymbol, letter_of};

const PER_ROW: usize = 6;
const CELL_HEIGHT: f32 = 40.0;
/// How tall the picker is: two rows of symbols and one of colours in their tile.
pub const LOOK_PICKER_HEIGHT: f32 = 3.0 * CELL_HEIGHT + 2.0 * 6.0 + 2.0 * 8.0;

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

#[derive(Clone, PartialEq)]
pub struct LookPicker {
    look: ProfileLook,
    letter: String,
    on_pick: EventHandler<LookPart>,
}

impl LookPicker {
    pub fn new(look: ProfileLook, name: &str, on_pick: impl Into<EventHandler<LookPart>>) -> Self {
        let letter = letter_of(name);
        Self {
            look,
            letter: if letter.is_empty() { "A".to_string() } else { letter },
            on_pick: on_pick.into(),
        }
    }
}

impl Component for LookPicker {
    fn render(&self) -> impl IntoElement {
        let row = |parts: Vec<LookPart>| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .children(parts.into_iter().map(|part| {
                    LookCell {
                        part,
                        chosen: match part {
                            LookPart::Symbol(symbol) => symbol == self.look.symbol,
                            LookPart::Colour(colour) => colour == self.look.colour,
                        },
                        letter: self.letter.clone(),
                        on_pick: self.on_pick.clone(),
                    }
                    .into_element()
                }))
        };
        Tile::new()
            .radius(18.0)
            .padding(Gaps::new_all(8.0))
            .spacing(6.0)
            .children(
                ProfileSymbol::ALL
                    .chunks(PER_ROW)
                    .map(|symbols| row(symbols.iter().copied().map(LookPart::Symbol).collect()).into_element()),
            )
            .child(row(ProfileColour::ALL.into_iter().map(LookPart::Colour).collect()))
    }
}

#[derive(Clone, PartialEq)]
struct LookCell {
    part: LookPart,
    chosen: bool,
    letter: String,
    on_pick: EventHandler<LookPart>,
}

impl Component for LookCell {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let part = self.part;
        let text = theme.color(ThemeRole::Text);
        let (name, lit, face): (String, bool, Element) = match part {
            LookPart::Symbol(symbol) => {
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
                (symbol.label().to_string(), self.chosen, face)
            }
            LookPart::Colour(colour) => {
                let disc = rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(13.0))
                    .background(mark_color(colour));
                let face = rect()
                    .width(Size::px(36.0))
                    .height(Size::px(36.0))
                    .corner_radius(CornerRadius::new_all(18.0))
                    .center()
                    .maybe(self.chosen, |ring| {
                        ring.border(Border::new().width(2.5).alignment(BorderAlignment::Inner).fill(text))
                    })
                    .child(disc)
                    .into_element();
                (colour.label().to_string(), false, face)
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
        let on_pick = self.on_pick.clone();
        liquid.attach(
            rect()
                .child(liquid.lift(Corners::Fixed(13.0)))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::RadioButton)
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
                    on_pick.call(part);
                })
                .child(face),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        let place = match self.part {
            LookPart::Symbol(symbol) => symbol.as_str(),
            LookPart::Colour(colour) => colour.as_str(),
        };
        DiffKey::from(&place)
    }
}
