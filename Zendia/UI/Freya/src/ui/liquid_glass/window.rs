/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glass as a window's own background, over the desktop.
//!
//! An app can't read the pixels under its window, so the window is made see-through and the compositor frosts what's
//! behind it (Hyprland's and KDE's blur). This draws the rest of the material over that: the glass's tint, at the
//! alpha the person's transparency setting gives regular glass ([`window_glass_alpha`]), is the window's background,
//! and [`WindowGlass`] lays the light on it: the rim along the window's edge, lit from the top left as every glass's
//! rim is, and a faint sheen under the top edge where the light enters. Glass this large doesn't bend (glisse's VAST),
//! so nothing is lost by the compositor doing the frost.

use std::sync::OnceLock;

use freya::prelude::*;
use skia_safe::{Canvas, Paint, Rect as SkRect};

use super::appearance::{GlassAppearance, use_glass_appearance};
use super::geometry::Shape;
use super::glass::{GlassMaterial, GlassVariant, paint_rim};
use super::skia::linear;
use super::tokens::GlassTokens;

/// The corners the desktop gives windows: their radius in logical px, and the exponent of their curve (2 for a
/// circle's, as [`Shape::exponent`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowCorner {
    pub radius: f32,
    pub exponent: f32,
}

impl WindowCorner {
    pub const SQUARE: WindowCorner = WindowCorner {
        radius: 0.0,
        exponent: 2.0,
    };

    /// What the desktop says, asked once per process; blocks for at most about a second the first time on Hyprland,
    /// so call it off the UI thread ([`Self::load_from_desktop`] does).
    pub fn from_desktop() -> Self {
        *WINDOW_CORNER_CACHE.get_or_init(|| super::appearance::desktop_window_corner().unwrap_or(Self::SQUARE))
    }

    /// Returns immediately when cached or when no subprocess probe is needed (Windows, or non-Hyprland Linux).
    pub fn cached_or_instant() -> Option<Self> {
        if let Some(&cached) = WINDOW_CORNER_CACHE.get() {
            return Some(cached);
        }
        #[cfg(target_os = "windows")]
        {
            return Some(Self::from_desktop());
        }
        #[cfg(not(target_os = "windows"))]
        {
            if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
                return Some(Self::from_desktop());
            }
            None
        }
    }

    /// Loads [`Self::from_desktop`] on a detached one-shot OS thread (avoiding the `blocking` crate thread pool).
    pub async fn load_from_desktop() -> Self {
        if let Some(cached) = Self::cached_or_instant() {
            return cached;
        }
        let (tx, rx) = async_channel::bounded(1);
        let spawned = std::thread::Builder::new()
            .name("zendia-corner-probe".into())
            .spawn(move || {
                let _ = tx.send_blocking(Self::from_desktop());
            });
        if spawned.is_err() {
            return Self::SQUARE;
        }
        rx.recv().await.unwrap_or(Self::SQUARE)
    }
}

static WINDOW_CORNER_CACHE: OnceLock<WindowCorner> = OnceLock::new();

/// How much a window's chrome lets the desktop through at the clearest setting. As macOS's sidebars: mostly the
/// frosted desktop with a light wash over it, so its colours carry, rather than a coat of grey.
/// On Windows, DWM Acrylic already adds its own frost veil underneath, so use a lighter tint wash.
#[cfg(target_os = "windows")]
const CHROME_CLEAR: f32 = 0.16;
#[cfg(not(target_os = "windows"))]
const CHROME_CLEAR: f32 = 0.3;
/// A content pane (an empty page) at the clearest setting: a whiter frost over the chrome, as a window's content area.
/// It's a material, not glass: no rim or light of its own.
const PANE_CLEAR: f32 = 0.5;

/// How opaque a window's chrome glass is under the person's settings: the transparency slider from [`CHROME_CLEAR`] to
/// fully tinted, Reduce Transparency and Increase Contrast near opaque, a window out of focus a little more tinted.
pub fn window_glass_alpha(_tokens: &GlassTokens, appearance: &GlassAppearance) -> f32 {
    alpha_from(CHROME_CLEAR, appearance)
}

/// How opaque a content pane on the window's glass is: whiter than the chrome around it, so it reads as a surface.
pub fn window_pane_alpha(appearance: &GlassAppearance) -> f32 {
    alpha_from(PANE_CLEAR, appearance)
}

fn alpha_from(clear: f32, appearance: &GlassAppearance) -> f32 {
    let t = appearance.effective_tinting();
    let mut alpha = clear + (0.92 - clear) * t;
    if appearance.reduces_transparency() {
        alpha = alpha.max(0.94);
    }
    // The window's glass looks the same focused or not (the user's choice); glass on it still recedes.
    alpha.clamp(0.0, 1.0)
}

/// The light on a window's glass: its rim and the sheen under its top edge. Lay it over the window's tinted
/// background, filling the window; it takes no input.
#[derive(Clone, PartialEq)]
pub struct WindowGlass {
    tokens: GlassTokens,
}

impl WindowGlass {
    pub fn new(tokens: GlassTokens) -> Self {
        Self { tokens }
    }
}

impl Component for WindowGlass {
    fn render(&self) -> impl IntoElement {
        // Focused or not, the window's rim and sheen stay as they are.
        let appearance = GlassAppearance {
            window_focused: true,
            ..use_glass_appearance()
        };
        let mut corner = use_state(WindowCorner::cached_or_instant);
        use_hook(move || {
            if corner.peek().is_some() {
                return;
            }
            spawn(async move {
                let read = WindowCorner::load_from_desktop().await;
                corner.set(Some(read));
            });
        });
        let corner = corner.read().unwrap_or(WindowCorner::SQUARE);

        let mut material = GlassMaterial::of(&self.tokens, GlassVariant::Regular, None).with_appearance(
            &appearance,
            &self.tokens,
            GlassVariant::Regular,
            false,
        );
        if appearance.increase_contrast {
            // A contrasting border carries the edge instead.
            material.rim_shine = 0.0;
        }
        let dark = self.tokens.lens_shine >= 0.0;
        let sheen = if appearance.reduces_transparency() {
            0.0
        } else if dark {
            0.07
        } else {
            0.22
        } * if appearance.window_focused { 1.0 } else { 0.5 };
        let border = appearance.increase_contrast.then_some(self.tokens.edge.with_alpha(0.6));

        let light = RenderCallback::new(move |ctx| {
            let (width, height) = (ctx.size.width, ctx.size.height);
            if width <= 0.0 || height <= 0.0 {
                return;
            }
            let shape = Shape {
                exponent: corner.exponent,
                ..Shape::new(width, height, corner.radius)
            };
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_sheen(canvas, width, height, sheen);
                paint_rim(
                    canvas,
                    &shape,
                    (width, height),
                    material.rim_shine,
                    material.rim_lit,
                    1.0,
                    ctx.scale_factor,
                );
                if let Some(border) = border {
                    paint_border(canvas, &shape, border.sk());
                }
            }
        });

        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            .background(Fill::Callback(light))
    }
}

/// Where light enters the glass: a soft glow under the top edge, strongest towards the top left, gone a little way in.
fn paint_sheen(canvas: &Canvas, width: f32, height: f32, strength: f32) {
    if strength <= 0.0 {
        return;
    }
    let white = |alpha: f32| skia_safe::Color4f::new(1.0, 1.0, 1.0, alpha);
    let depth = (height * 0.22).clamp(48.0, 180.0);
    let band = SkRect::from_wh(width, depth);
    let Some(down) = linear(
        (0.0, 0.0),
        (0.0, depth),
        &[white(strength), white(strength * 0.35), white(0.0)],
        &[0.0, 0.3, 1.0],
    ) else {
        return;
    };
    // Brighter towards the light, at the top left. Combine `down` and `across` via `shaders::blend(DstIn)`
    // in a single draw pass instead of allocating an offscreen `save_layer` FBO on every web frame.
    let Some(across) = linear((0.0, 0.0), (width, 0.0), &[white(1.0), white(0.45)], &[0.0, 1.0]) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_shader(skia_safe::shaders::blend(skia_safe::BlendMode::DstIn, down, across));
    canvas.draw_rect(band, &paint);
}

fn paint_border(canvas: &Canvas, shape: &Shape, colour: skia_safe::Color) {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(skia_safe::PaintStyle::Stroke);
    paint.set_stroke_width(1.0);
    paint.set_color(colour);
    let rect = SkRect::from_xywh(0.5, 0.5, shape.width - 1.0, shape.height - 1.0);
    let radius = (shape.radius - 0.5).max(0.0);
    canvas.draw_rrect(skia_safe::RRect::new_rect_xy(rect, radius, radius), &paint);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_follows_the_transparency_setting() {
        let clearest = GlassAppearance {
            tinting: 0.0,
            ..GlassAppearance::default()
        };
        let tinted = GlassAppearance {
            tinting: 1.0,
            ..GlassAppearance::default()
        };
        let dark = GlassTokens::DARK;
        let at = |appearance: &GlassAppearance| window_glass_alpha(&dark, appearance);
        assert!(at(&clearest) < at(&GlassAppearance::default()));
        assert!(at(&GlassAppearance::default()) < at(&tinted));
        assert!(at(&tinted) >= 0.9);
        assert!(window_pane_alpha(&GlassAppearance::default()) > at(&GlassAppearance::default()));
    }
}
