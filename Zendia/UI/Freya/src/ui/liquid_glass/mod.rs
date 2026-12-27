/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid glass: Apple's material, ported from glisse (https://github.com/0kzh/glisse, MIT, by Kelvin Zhang) to Freya.
//!
//! This module is the seed of the "Zendia UI" package: it depends on Freya and Skia alone, never on the rest of the
//! browser, so it can move into a crate of its own. Everything in it follows glisse's code and numbers exactly:
//!
//! - [`geometry`] and [`maps`]: shapes, and the lens, rim and selection maps, drawn as glisse draws them.
//! - [`optics`]: glass over a picture draws its whole face in one shader (glisse's WebGL shader, in SkSL).
//! - [`filters`]: a lens as a filter graph, over content of its own or over whatever is behind the glass.
//! - [`glass`]: [`Glass`], the material as a component, and [`paint_glass`] for controls that draw their own.
//! - [`slider`], [`tab_bar`]: glisse's `Slider` and `TabBar`.
//! - [`picture`]: a picture to stand glass over ([`GlassBackdrop`]), drawn as `object-fit: cover`.
//! - [`spring`], [`press`]: the springs glass moves on, and how it answers a press.
//! - [`motion`]: springs by how they feel, Reduce Motion in one place, and a gesture's physics: its speed, rubber
//!   bands past an end, where a throw comes to rest (Zendia/Documentation/LiquidGlassMotion.md).
//! - [`tokens`]: the colours for a light and a dark page.
//!
//! On top of glisse's material, the rules that make glass practical (Zendia/Documentation/LiquidGlassResearch.md):
//!
//! - [`appearance`]: the transparency setting, Reduce Transparency, Increase Contrast, Reduce Motion, window focus.
//! - [`adapt`]: glass measures what's behind it; small glass flips light and dark, shadows rise over text, Clear
//!   glass dims bright content.
//! - [`corners`]: fixed, capsule and concentric corners, nested from the window's.
//! - [`content`]: text and icons on glass that flip with it.
//! - [`scroll_edge`]: the soft and hard scroll edge effects under floating bars.
//! - [`group`]: shapes that merge as they approach and morph out of one another (a menu out of its button), and a
//!   press light that spreads to its neighbours.
//! - [`field_glass`]: glass in a shape that changes every frame, given as a distance function.
//! - [`sheet`]: a sheet dragged between heights, its glass turning opaque as it rises.
//! - [`field`]: glass in any shape, such as a glyph, its bevel following the outline ([`paint_shaped_glass`]).
//! - [`window`]: glass as a window's own background, over the desktop the compositor frosts ([`WindowGlass`]).
//!
//! glisse's site sets everything in Geist; [`with_glass_fonts`] adds it to a window.

#![allow(dead_code)]
// The maps, springs and shaders here only shape pixels and motion, so a last-digit difference between C libraries'
// float functions is fine; and the module stays free of the browser's crates (`ak::math`) to become a package of its
// own.
#![allow(clippy::disallowed_methods)]

pub mod adapt;
pub mod appearance;
pub mod bowl;
pub mod content;
pub mod corners;
pub mod field;
pub mod field_glass;
pub mod filters;
pub mod geometry;
pub mod glass;
pub mod group;
pub mod ink;
pub mod maps;
pub mod motion;
pub mod optics;
pub mod picture;
pub mod press;
pub mod scroll_edge;
pub mod sheet;
pub mod skia;
pub mod slider;
pub mod spring;
pub mod tab_bar;
pub mod text;
pub mod tokens;
pub mod window;

pub use adapt::{Adaptation, Probe, Underneath};
pub use appearance::{
    GlassAppearance, use_desktop_glass_appearance, use_glass_appearance, use_provide_glass_appearance,
};
pub use content::{Emphasis, GlassIcon, GlassText, IconSize};
pub use corners::{ContainerCorner, Corners, concentric, control_radius, use_provide_glass_corners};
pub use field::ShapeField;
pub use field_glass::{FieldLook, OverDesktop, field_glass_effect, paint_field_glass};
pub use glass::{
    Glass, GlassLanding, GlassMaterial, GlassPresence, GlassTune, GlassVariant, InsideGlass, RimLit, paint_glass,
    paint_shaped_glass, use_inherited_presence, use_inside_glass, use_provide_glass_landing,
    use_provide_glass_presence,
};
pub use group::{GlassGroup, GroupShape};
pub use motion::{SpringSpec, VelocityTracker};
pub use picture::{
    GlassBackdrop, GlassPicture, backdrop_picture, picture, try_use_glass_backdrop, use_provide_glass_backdrop,
};
pub use press::{Press, use_press};
pub use scroll_edge::{SOFT_EDGE, ScrollEdge, ScrollEdgeSide, ScrollEdgeStyle, SoftClip, SoftScroll, soft_edge};
pub use sheet::GlassSheet;
pub use slider::GlassSlider;
pub use tab_bar::{GlassTabBar, TabItem};
pub use text::{TextLook, css_text, paint_css_text};
pub use tokens::{GlassScheme, GlassTokens, Rgba, use_glass_tokens, use_provide_glass_tokens};
pub use window::{WindowCorner, WindowGlass, window_glass_alpha, window_pane_alpha};

/// Geist, the face glisse's site is set in (SIL Open Font License 1.1, see assets/Geist-OFL.txt): variable, 100–900.
pub const GEIST: &[u8] = include_bytes!("assets/Geist-Variable.ttf");

/// Releases all evictable CPU/Skia caches owned by liquid glass on the calling UI thread.
pub fn purge_caches() {
    adapt::purge_caches();
    skia::purge_caches();
    glass::purge_caches();
    field::purge_caches();
    picture::purge_caches();
}
/// The family name Geist registers under.
pub const GEIST_FAMILY: &str = "Geist";

/// Adds the glass's font to a window's launch config.
pub fn with_glass_fonts(config: freya::prelude::LaunchConfig) -> freya::prelude::LaunchConfig {
    config.with_font(GEIST_FAMILY, GEIST)
}
