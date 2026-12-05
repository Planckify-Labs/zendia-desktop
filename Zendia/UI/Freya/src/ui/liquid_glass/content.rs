/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What goes on glass: text and icons that take the glass's own colours, so they flip with it when small glass turns
//! light or dark, and stay legible under Increase Contrast.
//!
//! Apple's rules: text on glass is bolder; labels use vibrancy levels (primary, secondary, tertiary), never thin lines;
//! icons are plain one-colour masks, heavier on glass (`IconGuide.md`).

use freya::prelude::*;
use skia_safe::Color4f;

use crate::ui::kit::icon_set::{GLASS_EXTRA_WEIGHT, IconStyle, drawing, icon_entry, paint_icon};

use super::appearance::use_glass_appearance;
use super::text::{TextLook, css_text};
use super::tokens::{GlassTokens, Rgba, use_glass_tokens};

/// How strongly something on glass shows: Apple's vibrancy levels, as the theme's text colours at full, 70% and 50%
/// until the glass blends glyphs itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Emphasis {
    #[default]
    Primary,
    Secondary,
    Tertiary,
}

impl Emphasis {
    /// The colour for this level on glass of `tokens`. Increase Contrast keeps secondary text strong.
    pub fn colour(self, tokens: &GlassTokens, contrast: bool) -> Rgba {
        let share = match (self, contrast) {
            (Emphasis::Primary, _) => 1.0,
            (Emphasis::Secondary, false) => 0.7,
            (Emphasis::Tertiary, false) => 0.5,
            (Emphasis::Secondary, true) => 0.9,
            (Emphasis::Tertiary, true) => 0.8,
        };
        tokens.foreground.fade(share)
    }
}

/// A line of text on glass, in the glass's colour.
#[derive(Clone, PartialEq)]
pub struct GlassText {
    text: String,
    size: f32,
    weight: i32,
    emphasis: Emphasis,
    features: Vec<&'static str>,
}

impl GlassText {
    /// Text on glass at `size` px. It's semibold by default: text on glass is bolder.
    pub fn new(text: impl Into<String>, size: f32) -> Self {
        Self {
            text: text.into(),
            size,
            weight: 600,
            emphasis: Emphasis::Primary,
            features: Vec::new(),
        }
    }

    pub fn weight(mut self, weight: i32) -> Self {
        self.weight = weight;
        self
    }

    pub fn emphasis(mut self, emphasis: Emphasis) -> Self {
        self.emphasis = emphasis;
        self
    }

    /// OpenType features, as `"tnum"` for figures that keep their width.
    pub fn features(mut self, features: Vec<&'static str>) -> Self {
        self.features = features;
        self
    }
}

impl Component for GlassText {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let appearance = use_glass_appearance();
        let colour = self.emphasis.colour(&tokens, appearance.increase_contrast);
        css_text(
            self.text.clone(),
            TextLook {
                features: self.features.clone(),
                ..TextLook::new(self.size, self.weight, colour)
            },
        )
    }
}

pub use crate::ui::kit::icon_set::IconSize;

/// An icon on glass: a meaning from Zendia's icon set, in the glass's own colour so it flips with the glass, a
/// quarter px heavier than off glass, and always mono (`IconGuide.md`, section 4).
#[derive(Clone, PartialEq)]
pub struct GlassIcon {
    name: String,
    size: IconSize,
    emphasis: Emphasis,
}

impl GlassIcon {
    /// The icon for a meaning (or a synonym of one).
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            size: IconSize::Large,
            emphasis: Emphasis::Primary,
        }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.size = size;
        self
    }

    pub fn emphasis(mut self, emphasis: Emphasis) -> Self {
        self.emphasis = emphasis;
        self
    }
}

impl Component for GlassIcon {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let appearance = use_glass_appearance();
        let [r, g, b, a] = self.emphasis.colour(&tokens, appearance.increase_contrast).unit();
        let size = self.size;
        let found = icon_entry(&self.name).and_then(|entry| drawing(entry, size));
        let callback = RenderCallback::new(move |ctx| {
            let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                return;
            };
            if let Some(found) = &found {
                let mut style = IconStyle::mono(Color4f::new(r, g, b, a));
                style.extra_weight = GLASS_EXTRA_WEIGHT;
                paint_icon(canvas, found, size.px(), &style, None);
            }
        });
        rect()
            .width(Size::px(size.px()))
            .height(Size::px(size.px()))
            .background(Fill::Callback(callback))
    }
}
