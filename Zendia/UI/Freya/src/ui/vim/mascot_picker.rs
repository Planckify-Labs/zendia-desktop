/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Cards to choose the mascot from, each with the character alive in it.
//!
//! The picker knows nothing of where it stands: it shows `selected` and reports a choice, so Settings and onboarding can
//! use the same one.

use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, detail_color, plate_color, plate_edge, use_vivid};
use crate::ui::kit::{TILE_GAP, focus_ring_border, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use crate::ui::vim::mascot::VimMascot;
use freya::prelude::*;
use zendia_browser_core::input_state::Mascot;
use zendia_browser_core::model::InputMode;

const PORTRAIT_SIZE: f32 = 92.0;
const CARD_RADIUS: f32 = 20.0;

/// A row of one card per mascot.
#[derive(Clone, PartialEq)]
pub struct MascotPicker {
    selected: Mascot,
    on_select: EventHandler<Mascot>,
}

impl MascotPicker {
    pub fn new(selected: Mascot, on_select: impl Into<EventHandler<Mascot>>) -> Self {
        Self {
            selected,
            on_select: on_select.into(),
        }
    }
}

impl Component for MascotPicker {
    fn render(&self) -> impl IntoElement {
        rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(TILE_GAP)
            .a11y_role(AccessibilityRole::RadioGroup)
            .a11y_alt("Mascot")
            .children(Mascot::ALL.into_iter().map(|mascot| {
                MascotCard {
                    mascot,
                    selected: mascot == self.selected,
                    on_select: self.on_select.clone(),
                }
                .into_element()
            }))
    }
}

#[derive(Clone, PartialEq)]
struct MascotCard {
    mascot: Mascot,
    selected: bool,
    on_select: EventHandler<Mascot>,
}

impl Component for MascotCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let mut hops = use_state(|| 0u64);
        let mascot = self.mascot;
        let selected = self.selected;
        let on_select = self.on_select.clone();
        let padding = Gaps::new(12.0, 12.0, 14.0, 12.0);

        let background = feedback.background(
            plate_color(&theme, Plate::Rest),
            plate_color(&theme, Plate::Hover),
            plate_color(&theme, Plate::Open),
        );
        let border = focus_ring_border(
            focus() == Focus::Keyboard,
            &theme,
            if selected {
                Border::new()
                    .width(2.5)
                    .alignment(BorderAlignment::Inner)
                    .fill(use_vivid().on.to_color())
            } else {
                plate_edge(&theme)
            },
        );

        let card = rect()
            .child(liquid.lift_in(Corners::Fixed(CARD_RADIUS), padding))
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::RadioButton)
            .a11y_alt(format!(
                "{}: {}{}",
                mascot.name(),
                mascot.description(),
                if selected { " (selected)" } else { "" }
            ))
            .width(Size::flex(1.0))
            .padding(padding)
            .cross_align(Alignment::center())
            .spacing(4.0)
            .corner_radius(CornerRadius::new_all(CARD_RADIUS))
            .background(background)
            .border(border)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |_| {
                let next = *hops.peek() + 1;
                hops.set(next);
                on_select.call(mascot);
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                    e.stop_propagation();
                }
            })
            .child(
                VimMascot::new(mascot, InputMode::Normal)
                    .size(PORTRAIT_SIZE)
                    .portrait(true)
                    .awake(feedback.is_hovered())
                    .follow_pointer(true)
                    .hops(*hops.read()),
            )
            .child(
                label()
                    .text(mascot.name())
                    .font_size(13.5)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                label()
                    .width(Size::fill())
                    .text(mascot.description())
                    .font_size(11.5)
                    .text_align(TextAlign::Center)
                    .color(detail_color(&theme)),
            );
        liquid.attach(card, Some(feedback))
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.mascot.as_str())
    }
}
