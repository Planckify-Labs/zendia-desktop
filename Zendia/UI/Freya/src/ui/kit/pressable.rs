/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`Pressable`]: Zendia's hover and press for a clickable built by hand (a row, link, header, card or tab).

use crate::ui::kit::interactive::use_interactive_feedback;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;

/// Wraps a clickable built from plain rects in the kit's feedback, as [`crate::ui::kit::ListRow`] and
/// [`crate::ui::kit::IconButton`] have it: the hover wash fading in over `motion::HOVER`, the pressed tint, and the
/// press lifting into glass with its squash and spring. The control keeps its own press handler; the wrapper only
/// draws. The wash lies over the control, so it shows on a control with its own (even opaque) background. Give the
/// wrapper the control's size when the control fills or flexes.
#[derive(Clone, PartialEq)]
pub struct Pressable {
    radius: f32,
    width: Size,
    height: Size,
    enabled: bool,
    hover: Option<Color>,
    children: Vec<Element>,
    key: DiffKey,
}

impl KeyExt for Pressable {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ChildrenExt for Pressable {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl Pressable {
    /// A wrapper with `radius` corners, sized to its content.
    pub fn new(radius: f32) -> Self {
        Self {
            radius,
            width: Size::auto(),
            height: Size::auto(),
            enabled: true,
            hover: None,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// The control's width when it fills or flexes (the control inside then fills the wrapper).
    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    /// The control's height when it fills or flexes.
    pub fn height(mut self, height: Size) -> Self {
        self.height = height;
        self
    }

    /// The wash while hovered, when the surface has its own (the address bar's pill hover, say); the theme's hover
    /// otherwise.
    pub fn hover(mut self, hover: Color) -> Self {
        self.hover = Some(hover);
        self
    }

    /// A disabled control shows no hover and doesn't lift.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl Component for Pressable {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(self.enabled);
        let liquid = use_liquid_press(self.enabled);
        let (wash_w, wash_h) = liquid.press().size();
        let wash = feedback.background(
            Color::TRANSPARENT,
            self.hover.unwrap_or_else(|| theme.color(ThemeRole::Hover)),
            theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color(),
        );
        liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md); first, so it lies under the control.
                .child(liquid.lift(Corners::Fixed(self.radius)))
                .width(self.width.clone())
                .height(self.height.clone())
                .corner_radius(CornerRadius::new_all(self.radius))
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .children(self.children.clone())
                // Last, so it lies over the control; it takes no pointer events.
                .child(
                    rect()
                        .position(Position::new_absolute().top(0.0).left(0.0))
                        // The control's measured size: a percentage of an auto-sized wrapper resolves wrong in Freya.
                        .width(Size::px(wash_w))
                        .height(Size::px(wash_h))
                        .corner_radius(CornerRadius::new_all(self.radius))
                        .interactive(Interactive::No)
                        .background(wash),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
