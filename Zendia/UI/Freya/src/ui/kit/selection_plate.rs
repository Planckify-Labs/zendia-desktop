/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A highlight that glides from row to row on glass's selection spring, as a glass menu's does: it stretches a little
//! along its travel with its speed and settles without jumping (LiquidGlassMotion.md, `SELECT` and `JELLY`). It
//! appears where it's first needed rather than flying in from far away, and fades when nothing is highlighted.
//!
//! Put it first among a list's children, inside the box the rows are laid out in; rows then draw no highlight of
//! their own.

use freya::prelude::*;

use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::{EASE, use_spring_spec, use_transition};

/// The gliding highlight (see the module's notes).
#[derive(Clone, PartialEq)]
pub struct SelectionPlate {
    /// The highlighted row: its top and height, px from the top of the box the rows are in (with
    /// [`SelectionPlate::horizontal`], the highlighted item's left and width).
    target: Option<(f32, f32)>,
    horizontal: bool,
    color: Color,
    radius: f32,
    inset: f32,
    glass: Option<crate::ui::liquid_glass::Rgba>,
    key: DiffKey,
}

impl KeyExt for SelectionPlate {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SelectionPlate {
    pub fn new(target: Option<(f32, f32)>, color: Color) -> Self {
        Self {
            target,
            horizontal: false,
            color,
            radius: 6.0,
            inset: 0.0,
            glass: None,
            key: DiffKey::None,
        }
    }

    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// A lens of liquid glass tinted `tint`, gliding under the rows, rather than a fill: for a list on glass that
    /// reads as a tab bar (the Library's rail).
    pub fn glass(mut self, tint: crate::ui::liquid_glass::Rgba) -> Self {
        self.glass = Some(tint);
        self
    }

    /// Glides along a row of items (a segmented control) instead of down a list: the target is then the item's left
    /// and width, and the inset is taken from the box's top and bottom.
    pub fn horizontal(mut self) -> Self {
        self.horizontal = true;
        self
    }

    /// Px in from the box's left and right edges (top and bottom when horizontal).
    pub fn inset(mut self, inset: f32) -> Self {
        self.inset = inset;
        self
    }
}

impl Component for SelectionPlate {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let (top, height) = self.target.unwrap_or((0.0, 0.0));
        let mut y = use_spring_spec(top, glass_motion::SELECT);
        let mut h = use_spring_spec(height, glass_motion::SELECT);
        let mut shown = use_transition(if self.target.is_some() { 1.0 } else { 0.0 });
        let mut was_shown = use_state(|| self.target.is_some());

        if let Some((top, height)) = self.target {
            let appearing = !*was_shown.peek() || shown.peek() <= 0.01;
            if appearing {
                // Appears where it's needed.
                y.set(top, true, None);
                h.set(height, true, None);
            } else {
                y.spec(glass_motion::SELECT.motion(reduce_motion));
                h.spec(glass_motion::SELECT.motion(reduce_motion));
                if !reduce_motion {
                    y.jelly(Some(glass_motion::JELLY), 1.0);
                }
                if y.peek().target != top {
                    y.set(top, reduce_motion, None);
                }
                if h.peek().target != height {
                    h.set(height, reduce_motion, None);
                }
            }
            if shown.target() != 1.0 {
                shown.set(1.0, 0.09, EASE);
            }
            if !*was_shown.peek() {
                was_shown.set(true);
            }
        } else {
            if shown.target() != 0.0 {
                shown.set(0.0, 0.14, EASE);
            }
            if *was_shown.peek() {
                was_shown.set(false);
            }
        }

        let opacity = shown.value();
        if opacity <= 0.0 {
            return rect().into_element();
        }
        // The gel stretches along its travel with its speed, keeping its area, and squashes as it stops.
        let stretch = y.stretch().clamp(-0.2, 0.35);
        let height = h.value().max(0.0) * (1.0 + stretch);
        let top = y.value() - (height - h.value().max(0.0)) / 2.0;
        let squeeze = self.inset + 2.0 * stretch.max(0.0);
        let color = {
            let alpha = (self.color.a() as f32 * opacity).round() as u8;
            Color::from_argb(alpha, self.color.r(), self.color.g(), self.color.b())
        };
        let across = Size::func_data(
            move |ctx| Some((ctx.parent - 2.0 * squeeze).max(0.0)),
            &((squeeze * 64.0) as i32),
        );
        let plate = if self.horizontal {
            rect()
                .position(Position::new_absolute().left(top).top(squeeze))
                .width(Size::px(height))
                .height(across)
        } else {
            rect()
                .position(Position::new_absolute().top(top).left(squeeze))
                .width(across)
                .height(Size::px(height))
        }
        .interactive(Interactive::No);
        match self.glass {
            None => plate
                .corner_radius(CornerRadius::new_all(self.radius))
                .background(color)
                .into_element(),
            Some(tint) => plate
                // Under the rows' content: the glass's face is drawn four levels below its holder.
                .layer(crate::ui::kit::liquid::UNDER_CONTENT)
                .child(
                    crate::ui::liquid_glass::Glass::new()
                        .variant(crate::ui::liquid_glass::GlassVariant::Default)
                        .corner_radius(self.radius)
                        .tint(tint)
                        .adaptive(false)
                        // A selection's glass keeps its own faint tint: the transparency setting, which thickens
                        // surfaces, would turn it into a slab.
                        .optical(true)
                        .presence(opacity)
                        .width(Size::percent(100.0))
                        .height(Size::percent(100.0)),
                )
                .into_element(),
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
