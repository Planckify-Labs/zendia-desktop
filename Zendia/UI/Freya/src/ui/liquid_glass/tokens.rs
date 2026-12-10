/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The glass's colours and settings for a light and a dark page: glisse's `--lg-*` custom properties (styles.css).

use freya::prelude::*;

/// A colour with alpha, as CSS writes it: channels 0–255, alpha 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Rgba {
    Rgba { r, g, b, a }
}

pub const fn rgb(r: f32, g: f32, b: f32) -> Rgba {
    Rgba { r, g, b, a: 1.0 }
}

pub const TRANSPARENT: Rgba = rgba(0.0, 0.0, 0.0, 0.0);

impl Rgba {
    pub fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    /// Times an opacity.
    pub fn fade(self, opacity: f32) -> Self {
        Self {
            a: self.a * opacity.clamp(0.0, 1.0),
            ..self
        }
    }

    /// Channels 0–1 and alpha, unpremultiplied, for a shader.
    pub fn unit(self) -> [f32; 4] {
        [self.r / 255.0, self.g / 255.0, self.b / 255.0, self.a]
    }

    pub fn color(self) -> Color {
        Color::from_argb(
            (self.a.clamp(0.0, 1.0) * 255.0).round() as u8,
            self.r.round().clamp(0.0, 255.0) as u8,
            self.g.round().clamp(0.0, 255.0) as u8,
            self.b.round().clamp(0.0, 255.0) as u8,
        )
    }

    pub fn sk(self) -> skia_safe::Color {
        let color = self.color();
        skia_safe::Color::from_argb(color.a(), color.r(), color.g(), color.b())
    }

    /// CSS `color-mix(in srgb, self p, other)`: premultiplied mix, as CSS mixes colours with alpha.
    pub fn mix(self, share: f32, other: Rgba) -> Rgba {
        let p = share.clamp(0.0, 1.0);
        let q = 1.0 - p;
        let a = self.a * p + other.a * q;
        if a <= 0.0 {
            return TRANSPARENT;
        }
        let channel = |x: f32, y: f32| (x * self.a * p + y * other.a * q) / a;
        Rgba {
            r: channel(self.r, other.r),
            g: channel(self.g, other.g),
            b: channel(self.b, other.b),
            a,
        }
    }

    /// Paints this over `under`, source over.
    pub fn over(self, under: Rgba) -> Rgba {
        let a = self.a + under.a * (1.0 - self.a);
        if a <= 0.0 {
            return TRANSPARENT;
        }
        let channel = |x: f32, y: f32| (x * self.a + y * under.a * (1.0 - self.a)) / a;
        Rgba {
            r: channel(self.r, under.r),
            g: channel(self.g, under.g),
            b: channel(self.b, under.b),
            a,
        }
    }
}

/// Which of glisse's two themes a piece of glass is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlassScheme {
    Light,
    Dark,
}

/// The values glass reads, per theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassTokens {
    pub scheme: GlassScheme,
    pub foreground: Rgba,
    pub muted: Rgba,
    pub glass: Rgba,
    pub glass_active: Rgba,
    pub glass_clear: Rgba,
    pub glass_clear_active: Rgba,
    pub edge: Rgba,
    pub drop: Rgba,
    pub selection: Rgba,
    pub tab_selection: Rgba,
    pub tab_well: Rgba,
    /// `--lg-tab-vivid`: the colour mixed into the fill for a selected tab, and how much of it.
    pub tab_vivid: (Rgba, f32),
    pub lens: Rgba,
    pub lens_drop: Rgba,
    pub segment_track: Rgba,
    pub segment_thumb: Rgba,
    pub segment_label: Rgba,
    pub surface: Rgba,
    pub shadow: Rgba,
    pub hover: Rgba,
    pub track: Rgba,
    pub rail: Rgba,
    pub on: Rgba,
    pub fill: Rgba,
    pub ring: Rgba,
    /// `--lg-lens-shine`: above 0 a lens's rim brightens, below 0 it darkens.
    pub lens_shine: f32,
    /// `--lg-rim-shine`: how bright glass's painted rim is.
    pub rim_shine: f32,
    pub field_glass: Rgba,
    pub field_glass_active: Rgba,
    pub field_saturate: f32,
    pub field_gain: f32,
    pub field_shine: f32,
    pub field_outline: Rgba,
    pub field_shade: Rgba,
    pub field_inner: Rgba,
}

impl GlassTokens {
    pub const LIGHT: GlassTokens = GlassTokens {
        scheme: GlassScheme::Light,
        foreground: rgba(0.0, 0.0, 0.0, 0.88),
        muted: rgba(60.0, 60.0, 67.0, 0.6),
        glass: rgba(255.0, 255.0, 255.0, 0.6),
        glass_active: rgba(236.0, 236.0, 240.0, 0.85),
        glass_clear: rgba(255.0, 255.0, 255.0, 0.14),
        glass_clear_active: rgba(255.0, 255.0, 255.0, 0.28),
        edge: rgba(0.0, 0.0, 0.0, 0.08),
        drop: rgba(0.0, 0.0, 0.0, 0.06),
        selection: rgba(0.0, 0.0, 0.0, 0.1),
        tab_selection: rgba(0.0, 0.0, 0.0, 0.1),
        tab_well: TRANSPARENT,
        tab_vivid: (rgb(0.0, 0.0, 0.0), 0.08),
        lens: rgba(0.0, 0.0, 0.0, 0.03),
        lens_drop: rgba(0.0, 0.0, 0.0, 0.11),
        segment_track: rgba(118.0, 118.0, 128.0, 0.12),
        segment_thumb: rgb(255.0, 255.0, 255.0),
        segment_label: rgb(0.0, 0.0, 0.0),
        surface: rgba(250.0, 250.0, 252.0, 0.86),
        shadow: rgba(25.0, 25.0, 35.0, 0.12),
        hover: rgba(0.0, 0.0, 0.0, 0.05),
        track: rgba(59.0, 59.0, 66.0, 0.3),
        rail: rgba(0.0, 0.0, 0.0, 0.1),
        on: rgb(0x34 as f32, 0xc7 as f32, 0x59 as f32),
        // Zendia's brand green (the Normal mode's, deepened for light glass), not glisse's blue.
        fill: rgb(0x3d as f32, 0x7a as f32, 0x1f as f32),
        ring: rgba(0.0, 0.0, 0.0, 0.4),
        lens_shine: -1.5,
        rim_shine: 0.3,
        field_glass: rgba(252.0, 252.0, 252.0, 0.5),
        field_glass_active: rgba(236.0, 236.0, 240.0, 0.8),
        field_saturate: 1.95,
        field_gain: 1.0,
        field_shine: 0.5,
        field_outline: rgba(0.0, 0.0, 0.0, 0.06),
        field_shade: rgba(0.0, 0.0, 0.0, 0.07),
        field_inner: rgba(0.0, 0.0, 0.0, 0.018),
    };

    pub const DARK: GlassTokens = GlassTokens {
        scheme: GlassScheme::Dark,
        foreground: rgb(255.0, 255.0, 255.0),
        muted: rgba(235.0, 235.0, 245.0, 0.6),
        glass: rgba(40.0, 40.0, 40.0, 0.62),
        glass_active: rgba(70.0, 70.0, 70.0, 0.62),
        glass_clear: rgba(255.0, 255.0, 255.0, 0.12),
        glass_clear_active: rgba(255.0, 255.0, 255.0, 0.24),
        edge: rgba(255.0, 255.0, 255.0, 0.08),
        drop: TRANSPARENT,
        selection: rgba(255.0, 255.0, 255.0, 0.145),
        tab_selection: TRANSPARENT,
        tab_well: rgba(0.0, 0.0, 0.0, 0.25),
        tab_vivid: (rgb(255.0, 255.0, 255.0), 0.18),
        lens: rgba(255.0, 255.0, 255.0, 0.055),
        lens_drop: TRANSPARENT,
        segment_track: TRANSPARENT,
        segment_thumb: rgba(235.0, 235.0, 245.0, 0.3),
        segment_label: rgb(255.0, 255.0, 255.0),
        surface: rgba(28.0, 28.0, 31.0, 0.86),
        shadow: rgba(0.0, 0.0, 0.0, 0.38),
        hover: rgba(255.0, 255.0, 255.0, 0.1),
        track: rgba(235.0, 235.0, 245.0, 0.3),
        rail: rgba(255.0, 255.0, 255.0, 0.1),
        on: rgb(0x30 as f32, 0xd1 as f32, 0x58 as f32),
        // Zendia's brand green (the Normal mode's).
        fill: rgb(0xc3 as f32, 0xe8 as f32, 0x8d as f32),
        ring: rgba(255.0, 255.0, 255.0, 0.5),
        lens_shine: 1.0,
        rim_shine: 0.13,
        field_glass: rgba(110.0, 110.0, 110.0, 0.35),
        field_glass_active: rgba(150.0, 150.0, 150.0, 0.4),
        field_saturate: 1.7,
        field_gain: 1.1,
        field_shine: 0.27,
        field_outline: rgba(0.0, 0.0, 0.0, 0.2),
        field_shade: rgba(0.0, 0.0, 0.0, 0.2),
        field_inner: TRANSPARENT,
    };

    pub fn of(scheme: GlassScheme) -> GlassTokens {
        match scheme {
            GlassScheme::Light => Self::LIGHT,
            GlassScheme::Dark => Self::DARK,
        }
    }

    /// These tokens `t` of the way to `other` (colours mixed premultiplied, as CSS mixes them): how glass eases from
    /// light to dark when it flips.
    pub fn blend(&self, other: &GlassTokens, t: f32) -> GlassTokens {
        let t = t.clamp(0.0, 1.0);
        if t <= 0.0 {
            return *self;
        }
        if t >= 1.0 {
            return *other;
        }
        let c = |a: Rgba, b: Rgba| b.mix(t, a);
        let f = |a: f32, b: f32| a + (b - a) * t;
        GlassTokens {
            scheme: if t < 0.5 { self.scheme } else { other.scheme },
            foreground: c(self.foreground, other.foreground),
            muted: c(self.muted, other.muted),
            glass: c(self.glass, other.glass),
            glass_active: c(self.glass_active, other.glass_active),
            glass_clear: c(self.glass_clear, other.glass_clear),
            glass_clear_active: c(self.glass_clear_active, other.glass_clear_active),
            edge: c(self.edge, other.edge),
            drop: c(self.drop, other.drop),
            selection: c(self.selection, other.selection),
            tab_selection: c(self.tab_selection, other.tab_selection),
            tab_well: c(self.tab_well, other.tab_well),
            tab_vivid: (
                c(self.tab_vivid.0, other.tab_vivid.0),
                f(self.tab_vivid.1, other.tab_vivid.1),
            ),
            lens: c(self.lens, other.lens),
            lens_drop: c(self.lens_drop, other.lens_drop),
            segment_track: c(self.segment_track, other.segment_track),
            segment_thumb: c(self.segment_thumb, other.segment_thumb),
            segment_label: c(self.segment_label, other.segment_label),
            surface: c(self.surface, other.surface),
            shadow: c(self.shadow, other.shadow),
            hover: c(self.hover, other.hover),
            track: c(self.track, other.track),
            rail: c(self.rail, other.rail),
            on: c(self.on, other.on),
            fill: c(self.fill, other.fill),
            ring: c(self.ring, other.ring),
            lens_shine: f(self.lens_shine, other.lens_shine),
            rim_shine: f(self.rim_shine, other.rim_shine),
            field_glass: c(self.field_glass, other.field_glass),
            field_glass_active: c(self.field_glass_active, other.field_glass_active),
            field_saturate: f(self.field_saturate, other.field_saturate),
            field_gain: f(self.field_gain, other.field_gain),
            field_shine: f(self.field_shine, other.field_shine),
            field_outline: c(self.field_outline, other.field_outline),
            field_shade: c(self.field_shade, other.field_shade),
            field_inner: c(self.field_inner, other.field_inner),
        }
    }

    /// Whether these are a light page's tokens (or mostly).
    pub fn is_light(&self) -> bool {
        self.lens_shine < 0.0
    }

    /// Increase Contrast's tokens: glass mostly white or black, text at full strength, and an edge strong enough to
    /// be a border.
    pub fn contrasted(&self) -> GlassTokens {
        let light = self.is_light();
        let (ink, paper) = if light {
            (rgb(0.0, 0.0, 0.0), rgb(255.0, 255.0, 255.0))
        } else {
            (rgb(255.0, 255.0, 255.0), rgb(18.0, 18.0, 20.0))
        };
        let solid = paper.with_alpha(0.96);
        let pressed = if light {
            rgba(228.0, 228.0, 232.0, 0.98)
        } else {
            rgba(52.0, 52.0, 56.0, 0.98)
        };
        GlassTokens {
            foreground: ink,
            muted: ink.with_alpha(0.8),
            glass: solid,
            glass_active: pressed,
            glass_clear: solid,
            glass_clear_active: pressed,
            edge: ink.with_alpha(0.6),
            selection: ink.with_alpha(0.22),
            tab_selection: ink.with_alpha(if light { 0.16 } else { 0.0 }),
            track: ink.with_alpha(0.5),
            rail: ink.with_alpha(0.3),
            ring: ink.with_alpha(0.9),
            rim_shine: 0.0,
            field_glass: solid,
            field_glass_active: pressed,
            field_saturate: 1.0,
            field_gain: 1.0,
            field_shine: 0.0,
            field_outline: ink.with_alpha(0.6),
            field_shade: TRANSPARENT,
            field_inner: TRANSPARENT,
            ..*self
        }
    }

    /// A tab bar's selected colour: `color-mix(in srgb, var(--lg-fill), var(--lg-tab-vivid))`.
    pub fn tab_selected(&self) -> Rgba {
        let (vivid, share) = self.tab_vivid;
        // color-mix with one percentage given: the fill takes the rest.
        vivid.mix(share, self.fill)
    }
}

/// Provides glass tokens to everything inside: glass reads its colours from the nearest.
pub fn use_provide_glass_tokens(tokens: GlassTokens) {
    let mut state = use_provide_context(|| State::create(tokens));
    if *state.peek() != tokens {
        state.set(tokens);
    }
}

/// The nearest glass tokens, or the dark ones.
pub fn use_glass_tokens() -> GlassTokens {
    match try_consume_context::<State<GlassTokens>>() {
        Some(state) => *state.read(),
        None => GlassTokens::DARK,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blending_ends_on_each_scheme() {
        assert_eq!(GlassTokens::LIGHT.blend(&GlassTokens::DARK, 0.0), GlassTokens::LIGHT);
        assert_eq!(GlassTokens::LIGHT.blend(&GlassTokens::DARK, 1.0), GlassTokens::DARK);
        let half = GlassTokens::LIGHT.blend(&GlassTokens::DARK, 0.5);
        assert_eq!(half.scheme, GlassScheme::Dark);
        assert!(half.lens_shine > GlassTokens::LIGHT.lens_shine && half.lens_shine < GlassTokens::DARK.lens_shine);
    }

    #[test]
    fn contrast_is_black_or_white() {
        let light = GlassTokens::LIGHT.contrasted();
        assert_eq!(light.foreground, rgb(0.0, 0.0, 0.0));
        assert!(light.glass.a > 0.9 && light.glass.r == 255.0);
        let dark = GlassTokens::DARK.contrasted();
        assert_eq!(dark.foreground, rgb(255.0, 255.0, 255.0));
        assert!(dark.edge.a >= 0.6);
    }
}
