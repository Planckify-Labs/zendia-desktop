/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Choosing in a panel of control tiles (`kit::tile`): [`PickTiles`], a row of tiles of which one is chosen, and
//! [`PickRow`], a line in a list with a round tick.

use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::icon_set::IconSize;
use crate::ui::kit::icons::Icon;
use crate::ui::kit::interactive::{mix_color, use_interactive_feedback};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::selection_plate::SelectionPlate;
use crate::ui::kit::tile::{Plate, TILE_GAP, TILE_RADIUS, plate_color, plate_edge, use_vivid};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;

/// One tile of a [`PickTiles`].
#[derive(Clone, Debug, PartialEq)]
pub struct Pickable {
    pub icon: String,
    pub label: String,
    /// What comes with it, such as its size.
    pub detail: String,
}

/// How tall a tile is in a row, and in a list ([`PickTiles::list_below`]).
const ROW_HEIGHT: f32 = 84.0;
const LIST_HEIGHT: f32 = 54.0;

/// A row of tiles of which one is chosen: green glides to the choice.
#[derive(Clone, PartialEq)]
pub struct PickTiles {
    items: Vec<Pickable>,
    selected: Option<usize>,
    width: f32,
    list: bool,
    on_select: EventHandler<usize>,
}

impl PickTiles {
    /// `width` is the row's own: the tiles share it.
    pub fn new(
        items: Vec<Pickable>,
        selected: Option<usize>,
        width: f32,
        on_select: impl Into<EventHandler<usize>>,
    ) -> Self {
        Self {
            items,
            selected,
            width,
            list: false,
            on_select: on_select.into(),
        }
    }

    /// Puts the tiles one under the other, with their icons beside the words, where each would be narrower than
    /// `width` in a row.
    pub fn list_below(mut self, width: f32) -> Self {
        self.list = self.each() < width;
        self
    }

    /// The width of a tile in a row.
    fn each(&self) -> f32 {
        let count = self.items.len().max(1) as f32;
        ((self.width - TILE_GAP * (count - 1.0)) / count).max(1.0)
    }
}

impl Component for PickTiles {
    fn render(&self) -> impl IntoElement {
        let vivid = use_vivid();
        let list = self.list;
        let (width, height) = if list {
            (self.width, LIST_HEIGHT)
        } else {
            (self.each(), ROW_HEIGHT)
        };
        let along = if list { height } else { width };
        let target = self
            .selected
            .filter(|index| *index < self.items.len())
            .map(|index| (index as f32 * (along + TILE_GAP), along));
        let plate = SelectionPlate::new(target, vivid.on.to_color())
            .corner_radius(TILE_RADIUS)
            .inset(0.0);
        let rows = if list { self.items.len() as f32 } else { 1.0 };
        rect()
            .a11y_role(AccessibilityRole::RadioGroup)
            .width(Size::px(self.width))
            .height(Size::px(rows * (height + TILE_GAP) - TILE_GAP))
            .child(if list { plate } else { plate.horizontal() })
            .child(
                rect()
                    .direction(if list {
                        Direction::Vertical
                    } else {
                        Direction::Horizontal
                    })
                    .spacing(TILE_GAP)
                    .children(self.items.iter().enumerate().map(|(index, item)| {
                        let on_select = self.on_select.clone();
                        PickTile {
                            item: item.clone(),
                            selected: self.selected == Some(index),
                            width,
                            height,
                            list,
                            on_press: EventHandler::new(move |()| on_select.call(index)),
                            key: DiffKey::from(&item.label),
                        }
                        .into_element()
                    })),
            )
    }
}

#[derive(Clone, PartialEq)]
struct PickTile {
    item: Pickable,
    selected: bool,
    width: f32,
    height: f32,
    list: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl Component for PickTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let target = if self.selected { 1.0 } else { 0.0 };
        let mut chosen = use_transition(target);
        if chosen.target() != target {
            chosen.set(target, 0.2, EASE);
        }
        let t = chosen.value();
        let ink = vivid.ink;
        let text = mix_color(theme.color(ThemeRole::Text), ink.to_color(), t);
        let quiet = mix_color(theme.color(ThemeRole::TextMuted), ink.with_alpha(0.82).to_color(), t);
        // Chosen, the tile clears so the green under it shows whole.
        let rest = mix_color(plate_color(&theme, Plate::Rest), Color::TRANSPARENT, t);
        let hover = mix_color(
            plate_color(&theme, Plate::Hover),
            Color::from_argb(26, 255, 255, 255),
            t,
        );
        let list = self.list;
        let padding = if list {
            Gaps::new(6.0, 14.0, 6.0, 16.0)
        } else {
            Gaps::new(11.0, 4.0, 10.0, 4.0)
        };
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(TILE_RADIUS), padding))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::RadioButton)
                .a11y_alt(format!("{} {}", self.item.label, self.item.detail))
                .width(Size::px(self.width))
                .height(Size::px(self.height))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(TILE_RADIUS))
                .background(feedback.background(rest, hover, hover))
                .border(focus_ring_border(
                    focus() == Focus::Keyboard,
                    &theme,
                    if self.selected {
                        Border::new()
                    } else {
                        plate_edge(&theme)
                    },
                ))
                .direction(if list {
                    Direction::Horizontal
                } else {
                    Direction::Vertical
                })
                .main_align(if list {
                    Alignment::Start
                } else {
                    Alignment::SpaceBetween
                })
                .cross_align(Alignment::center())
                .spacing(if list { 14.0 } else { 0.0 })
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(self.item.icon.clone()).size(IconSize::Large).color(text))
                .child(
                    rect()
                        .cross_align(if list { Alignment::Start } else { Alignment::center() })
                        .child(
                            label()
                                .text(self.item.label.clone())
                                .font_size(14.0)
                                .font_weight(FontWeight::BOLD)
                                .max_lines(1)
                                .color(text),
                        )
                        .child(
                            label()
                                .text(self.item.detail.clone())
                                .font_size(11.0)
                                .font_weight(FontWeight::MEDIUM)
                                .max_lines(1)
                                .color(quiet),
                        ),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone()
    }
}

/// A line in a list with a round tick, pressed anywhere along it. What it shows is its children, laid out in a row.
#[derive(Clone, PartialEq)]
pub struct PickRow {
    picked: bool,
    partly: bool,
    indent: f32,
    height: f32,
    name: String,
    width: Size,
    on_press: EventHandler<()>,
    children: Vec<Element>,
    key: DiffKey,
}

impl ChildrenExt for PickRow {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for PickRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl PickRow {
    pub fn new(name: impl Into<String>, picked: bool, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            picked,
            partly: false,
            indent: 0.0,
            height: 38.0,
            name: name.into(),
            width: Size::fill(),
            on_press: on_press.into(),
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// Stands for several things, of which some are picked: a dash in place of the tick.
    pub fn partly(mut self, partly: bool) -> Self {
        self.partly = partly;
        self
    }

    /// How far in the row starts, for a tree.
    pub fn indent(mut self, indent: f32) -> Self {
        self.indent = indent;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }
}

const TICK: f32 = 20.0;

impl Component for PickRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let marked = self.picked || self.partly;
        let target = if marked { 1.0 } else { 0.0 };
        let mut picked = use_transition(target);
        if picked.target() != target {
            picked.set(target, 0.16, EASE);
        }
        let t = picked.value();
        let ring = theme.rgba(ThemeRole::Text).with_alpha(0.42 * (1.0 - t)).to_color();
        let on = vivid.on.with_alpha(t).to_color();
        let padding = Gaps::new(0.0, 10.0, 0.0, 8.0 + self.indent);
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(12.0), padding))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::CheckBox)
                .a11y_alt(self.name.clone())
                .width(self.width.clone())
                .height(Size::px(self.height))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(12.0))
                .background(feedback.background(
                    Color::TRANSPARENT,
                    plate_color(&theme, Plate::Rest),
                    plate_color(&theme, Plate::Hover),
                ))
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(10.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(
                    rect()
                        .width(Size::px(TICK))
                        .height(Size::px(TICK))
                        .corner_radius(CornerRadius::new_all(TICK / 2.0))
                        .background(on)
                        .border(Border::new().width(1.5).alignment(BorderAlignment::Inner).fill(ring))
                        .center()
                        .child(
                            rect().scale(0.5 + 0.5 * t).child(
                                Icon::new(if self.partly && !self.picked { "remove" } else { "check" })
                                    .size(IconSize::Small)
                                    .color(vivid.ink.with_alpha(t).to_color()),
                            ),
                        ),
                )
                .children(self.children.clone()),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
