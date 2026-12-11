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

use super::ink::{BLACK, Backdrop, Ink, InkLevel, InkStarts, Polarity, Rgb, WHITE, choose_polarity, solve_ink};
use super::text::{TextLook, css_text};
use super::tokens::{GlassTokens, Rgba, use_glass_tokens};

/// How strongly something on glass shows: an ink level (InkSystem.md section 4).
pub use super::ink::InkLevel as Emphasis;

/// The ink of everything inside a surface: what's behind it (its [`Backdrop`]) and the polarity ink takes there, so
/// every level on one surface agrees (InkSystem.md section 5). Glass provides one to its children; the nearest wins.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkContext {
    pub backdrop: Backdrop,
    pub polarity: Polarity,
    pub increase_contrast: bool,
}

impl InkContext {
    /// Ink over `backdrop`, in the polarity its tint asks for, `preferred` winning when close.
    pub fn new(backdrop: Backdrop, preferred: Polarity, increase_contrast: bool) -> Self {
        Self {
            backdrop,
            polarity: choose_polarity(&backdrop, preferred),
            increase_contrast,
        }
    }

    /// Ink over a fill Zendia painted itself (a plate, a chip).
    pub fn on_fill(&self, fill: Rgb, alpha: f32) -> Self {
        let backdrop = self.backdrop.under(fill, alpha);
        Self::new(backdrop, self.polarity, self.increase_contrast)
    }

    /// The ink for `level`, starting from `starts`.
    pub fn solve(&self, level: InkLevel, starts: InkStarts) -> Ink {
        solve_ink(
            level,
            &self.backdrop,
            starts,
            self.polarity,
            self.increase_contrast,
            Some(self.polarity),
        )
    }
}

/// Provides `ink` to everything inside; `None` makes the inside a place without one (as off glass).
pub fn use_provide_ink(ink: Option<InkContext>) {
    let mut state = use_provide_context(|| State::create(ink));
    if *state.peek() != ink {
        state.set(ink);
    }
}

/// The nearest surface's ink, if any.
pub fn try_use_ink() -> Option<InkContext> {
    try_consume_context::<State<Option<InkContext>>>().and_then(|state| *state.read())
}

/// The glass tokens' foreground as ink starts: black for dark ink, white for light.
fn token_starts(tokens: &GlassTokens) -> InkStarts {
    let [r, g, b, _] = tokens.foreground.unit();
    let own = Rgb::new(r, g, b);
    if tokens.is_light() {
        InkStarts::neutral(own, WHITE)
    } else {
        InkStarts::neutral(BLACK.mix(WHITE, 0.12), own)
    }
}

/// The colour for `level` on glass of `tokens`: solved against the nearest surface's ink, or the tokens' foreground
/// when nothing provides one.
pub fn level_colour(level: InkLevel, tokens: &GlassTokens, ink: Option<InkContext>) -> Rgba {
    match ink {
        Some(ink) => {
            let [r, g, b] = ink.solve(level, token_starts(tokens)).colour.to_u8();
            Rgba {
                r: r as f32,
                g: g as f32,
                b: b as f32,
                a: 1.0,
            }
        }
        None => tokens.foreground,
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
        let colour = level_colour(self.emphasis, &tokens, try_use_ink());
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
        let ink = try_use_ink();
        let [r, g, b, a] = level_colour(self.emphasis, &tokens, ink).unit();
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
