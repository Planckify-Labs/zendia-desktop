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

use std::cell::RefCell;
use std::collections::HashMap;

use freya::prelude::*;
use skia_safe::{Paint, PaintCap, PaintJoin, PaintStyle, Path};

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

/// The icon sizes (`IconGuide.md`): each its own grid and stroke. Glass bars use Large, or Regular.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IconSize {
    /// 12px: badges and inline status. Not on glass.
    Small,
    /// 16px: lists, menus, toolbar buttons.
    #[default]
    Regular,
    /// 20px: buttons on glass bars, primary actions.
    Large,
}

impl IconSize {
    pub fn px(self) -> f32 {
        match self {
            IconSize::Small => 12.0,
            IconSize::Regular => 16.0,
            IconSize::Large => 20.0,
        }
    }

    /// The stroke at this size; on glass a quarter px heavier (thin lines are lost first over a bent backdrop).
    pub fn stroke(self, on_glass: bool) -> f32 {
        let base = match self {
            IconSize::Small => 1.25,
            IconSize::Regular => 1.5,
            IconSize::Large => 1.75,
        };
        if on_glass { base + 0.25 } else { base }
    }
}

/// An icon on glass: an SVG path drawn on a 24px grid, stroked in the glass's colour, so it flips with the glass.
#[derive(Clone, PartialEq)]
pub struct GlassIcon {
    path: String,
    size: IconSize,
    emphasis: Emphasis,
    /// Filled rather than stroked (the Fill variant: selected, or on).
    filled: bool,
}

impl GlassIcon {
    /// `path` is SVG path data on a 24px grid.
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            size: IconSize::Large,
            emphasis: Emphasis::Primary,
            filled: false,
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

    pub fn filled(mut self, filled: bool) -> Self {
        self.filled = filled;
        self
    }
}

thread_local! {
    static PATHS: RefCell<HashMap<String, Path>> = RefCell::new(HashMap::new());
}

fn path_of(d: &str) -> Option<Path> {
    PATHS.with(|paths| {
        if let Some(path) = paths.borrow().get(d) {
            return Some(path.clone());
        }
        let path = Path::from_svg(d)?;
        paths.borrow_mut().insert(d.to_string(), path.clone());
        Some(path)
    })
}

impl Component for GlassIcon {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let appearance = use_glass_appearance();
        let colour = self.emphasis.colour(&tokens, appearance.increase_contrast);
        let size = self.size.px();
        // The stroke is set in px at the icon's size; the path is drawn on a 24px grid.
        let stroke = self.size.stroke(true) * 24.0 / size;
        let filled = self.filled;
        let d = self.path.clone();
        let callback = RenderCallback::new(move |ctx| {
            let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                return;
            };
            let Some(path) = path_of(&d) else {
                return;
            };
            let count = canvas.save();
            canvas.scale((ctx.size.width / 24.0, ctx.size.height / 24.0));
            let mut paint = Paint::default();
            paint.set_anti_alias(true);
            paint.set_color(colour.sk());
            if filled {
                paint.set_style(PaintStyle::Fill);
            } else {
                paint.set_style(PaintStyle::Stroke);
                paint.set_stroke_width(stroke);
                paint.set_stroke_cap(PaintCap::Round);
                paint.set_stroke_join(PaintJoin::Round);
            }
            canvas.draw_path(&path, &paint);
            canvas.restore_to_count(count);
        });
        rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .background(Fill::Callback(callback))
    }
}

/// A few icons for demos and bars, drawn on a 24px grid as one-colour strokes.
pub mod paths {
    pub const BACK: &str = "M15 5l-7 7 7 7";
    pub const FORWARD: &str = "M9 5l7 7-7 7";
    pub const RELOAD: &str = "M20 11a8 8 0 1 0-2.3 5.7M20 5v6h-6";
    pub const SHARE: &str = "M12 3v12M8 7l4-4 4 4M5 12v7a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-7";
    pub const MORE: &str = "M5 12h.01M12 12h.01M19 12h.01";
    pub const SIDEBAR: &str = "M4 5h16v14H4zM9 5v14";
    pub const SEARCH: &str = "M11 18a7 7 0 1 1 0-14 7 7 0 0 1 0 14zm5-2 4 4";
    pub const UP: &str = "M6 15l6-6 6 6";
    pub const DOWN: &str = "M6 9l6 6 6-6";
    pub const CLOSE: &str = "M6 6l12 12M18 6 6 18";
    pub const PLAY: &str = "M8 5.5v13l10.5-6.5z";
    pub const PAUSE: &str = "M8 5v14M16 5v14";
    pub const PLUS: &str = "M12 5v14M5 12h14";
    pub const STAR: &str = "m12 4 2.4 5 5.6.8-4 3.9.9 5.5L12 16.6 7.1 19.2l.9-5.5-4-3.9 5.6-.8z";
    pub const HOME: &str = "M4 11 12 4l8 7v8a1 1 0 0 1-1 1h-4v-6H9v6H5a1 1 0 0 1-1-1z";
    pub const LIBRARY: &str = "m12 3 9 5-9 5-9-5zM3 12l9 5 9-5M3 16l9 5 9-5";
}
