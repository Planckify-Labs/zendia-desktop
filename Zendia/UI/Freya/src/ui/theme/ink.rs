/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The theme's text and accent colours as ink (Zendia/Documentation/InkSystem.md).
//!
//! A surface that knows its backdrop calls [`use_ink_surface`]: it provides an ink context and a theme whose text and
//! accent roles are solved against that backdrop, so the hundreds of `theme.color(ThemeRole::Text)` inside it adapt
//! without being touched. Fills, borders and surfaces keep the theme's colours.

use freya::prelude::*;

use super::data::{ResolvedTheme, Rgba, SemanticColors};
use super::{ThemeContext, use_theme};
use crate::ui::liquid_glass::content::{InkContext, use_provide_ink};
use crate::ui::liquid_glass::ink::{Backdrop, InkLevel, InkStarts, Polarity, Rgb, WHITE, tones};

/// A theme colour as ink maths' colour (alpha dropped).
pub fn rgb(colour: Rgba) -> Rgb {
    Rgb::from_u8(colour.r, colour.g, colour.b)
}

/// Ink maths' colour as an opaque theme colour.
pub fn rgba(colour: Rgb) -> Rgba {
    let [r, g, b] = colour.to_u8();
    Rgba::rgb(r, g, b)
}

/// A theme colour with its alpha, painted over the middle of `backdrop`: what a translucent fill looks like there.
pub fn rgb_alpha(colour: Rgba) -> (Rgb, f32) {
    (rgb(colour), colour.a as f32 / 255.0)
}

/// The scheme's own polarity: dark ink in the light scheme.
pub fn preferred_polarity(theme: &ResolvedTheme) -> Polarity {
    if theme.scheme.is_dark() {
        Polarity::Light
    } else {
        Polarity::Dark
    }
}

/// `theme` with its roles taken from the glass's tones (InkSystem.md section 7), as the reference designs use black
/// and white: text is the glass's pale (or deep) tone, muted text a softer tone of the same hue, the accent the solid
/// inverted fill with the glass's own tone as its lettering, selection, hover and borders translucent layers of the
/// ink. Status colours (success, warning, danger, info) and markdown keep their hues, solved to read.
pub fn adapt_theme(theme: &ResolvedTheme, ink: &InkContext) -> ResolvedTheme {
    let (light, dark): (&SemanticColors, &SemanticColors) = if theme.scheme.is_dark() {
        (&theme.other_scheme, &theme.colors)
    } else {
        (&theme.colors, &theme.other_scheme)
    };
    let tones = tones(&ink.backdrop, ink.polarity, ink.increase_contrast);
    let mut out = theme.clone();
    let hued = |level: InkLevel, pick: fn(&SemanticColors) -> Rgba| {
        rgba(
            ink.solve(level, InkStarts::accent(rgb(pick(light)), rgb(pick(dark))))
                .colour,
        )
    };
    let primary = rgba(tones.primary);
    let layer = |alpha: f32| primary.with_alpha(alpha);
    let c = &mut out.colors;
    c.text = primary;
    c.text_muted = rgba(tones.secondary);
    c.md_em = primary;
    // `Ink` letters bright fills (the accent pill, warning badges): the pill's own lettering tone.
    c.ink = rgba(tones.on_primary);
    c.accent = primary;
    c.text_on_accent = rgba(tones.on_primary);
    c.focus_ring = primary;
    c.selection = layer(0.18);
    c.hover = layer(0.09);
    c.border = layer(0.2);
    c.border_subtle = layer(0.11);
    c.scrollbar = layer(0.35);
    c.danger = hued(InkLevel::Secondary, |s| s.danger);
    c.warning = hued(InkLevel::Secondary, |s| s.warning);
    c.success = hued(InkLevel::Secondary, |s| s.success);
    c.info = hued(InkLevel::Secondary, |s| s.info);
    c.which_key_key = hued(InkLevel::Secondary, |s| s.which_key_key);
    c.which_key_group = hued(InkLevel::Secondary, |s| s.which_key_group);
    c.md_h1 = hued(InkLevel::Secondary, |s| s.md_h1);
    c.md_h2 = hued(InkLevel::Secondary, |s| s.md_h2);
    c.md_h3 = hued(InkLevel::Secondary, |s| s.md_h3);
    c.md_h4 = hued(InkLevel::Secondary, |s| s.md_h4);
    c.md_h5 = hued(InkLevel::Secondary, |s| s.md_h5);
    c.md_h6 = hued(InkLevel::Secondary, |s| s.md_h6);
    c.md_strong = hued(InkLevel::Secondary, |s| s.md_strong);
    c.md_link = hued(InkLevel::Secondary, |s| s.md_link);
    c.md_code = hued(InkLevel::Secondary, |s| s.md_code);
    c.md_quote = hued(InkLevel::Secondary, |s| s.md_quote);
    c.md_bullet = rgba(tones.secondary);
    c.md_table_head = hued(InkLevel::Secondary, |s| s.md_table_head);
    // The glass reads as the ink's opposite side: inside it, "the scheme" is that side, so every plate chosen by scheme
    // (`match theme.scheme`) matches the ink on it, and the surface roles are that side's own designed colours. Pale
    // ink on dark purple glass in the light scheme then sits on the dark scheme's plates, not the light scheme's white.
    let side = match ink.polarity {
        Polarity::Light => super::data::ResolvedScheme::Dark,
        Polarity::Dark => super::data::ResolvedScheme::Light,
    };
    if side != theme.scheme {
        let other = &theme.other_scheme;
        let c = &mut out.colors;
        c.surface = other.surface;
        c.surface_raised = other.surface_raised;
        c.surface_glass = other.surface_glass;
        c.surface_model_glass = other.surface_model_glass;
        c.md_code_background = other.md_code_background;
        out.scheme = side;
        out.other_scheme = theme.colors;
    }
    out.ink = Some(*ink);
    out.tones = Some(tones);
    out
}

/// A surface's ink: the adapted theme it provides and what its own container should carry.
#[derive(Clone, PartialEq)]
pub struct InkSurface {
    pub theme: ResolvedTheme,
    pub ink: InkContext,
    /// Whether ink is solved here at all.
    pub enabled: bool,
}

impl InkSurface {
    /// The text colour to set on the surface's container (text inherits it).
    pub fn text_colour(&self) -> Color {
        self.theme.colors.text.to_color()
    }
}

/// Makes the calling component an ink surface over `backdrop`: everything inside reads ink solved against it, through
/// the theme (`use_theme`) and the ink context (`try_use_ink`). Call it unconditionally, as any hook. The surface's
/// container should carry [`InkSurface::text_colour`].
pub fn use_ink_surface(backdrop: Backdrop) -> InkSurface {
    use_optional_ink_surface(Some(backdrop))
}

/// [`use_ink_surface`], or with `None` a surface that passes the theme through untouched (no ink context), for a
/// surface whose ink is switched off.
pub fn use_optional_ink_surface(backdrop: Option<Backdrop>) -> InkSurface {
    let raw = use_raw_theme();
    let contrast = crate::ui::kit::icons::use_increase_contrast();
    let ink = backdrop.map(|backdrop| InkContext::new(backdrop, preferred_polarity(&raw), contrast));
    use_provide_ink(ink);
    let theme = match &ink {
        Some(ink) => adapt_theme(&raw, ink),
        None => raw.clone(),
    };
    let mut state = use_provide_context(|| ThemeContext {
        theme: State::create(theme.clone()),
    })
    .theme;
    if *state.peek() != theme {
        state.set(theme.clone());
    }
    // Glass inside takes the material of the side this surface reads as (`theme.scheme` here): a menu or popover
    // whose rows were built by its parent, in this surface's ink, then sits on glass that ink reads on. In the light
    // scheme on a dark-reading space, menus are dark glass, as macOS menus follow their window's appearance. Off ink,
    // the scheme's own material, as the root provides.
    crate::ui::liquid_glass::use_provide_glass_tokens(super::glass_tokens_for(theme.scheme));
    InkSurface {
        theme,
        ink: ink.unwrap_or_else(|| InkContext::new(Backdrop::exact(WHITE), Polarity::Dark, contrast)),
        enabled: ink.is_some(),
    }
}

/// Resets ink, theme, and glass-token contexts to the user's unadapted Light/Dark/System theme.
///
/// Floating chrome and page-area surfaces inside [`crate::ui::chrome::WindowShell`] (compact floating sidebar,
/// floating top bar, floating window controls, toasts, fullscreen notices, drag previews, and page overlays) float
/// over the web page rather than sitting on the window border's space gradient, so they call this to ensure their
/// Liquid Glass material and ink always follow the user's chosen Light/Dark/System scheme.
pub fn use_raw_theme_surface() -> ResolvedTheme {
    let raw = use_raw_theme();
    use_provide_ink(None);
    let mut state = use_provide_context(|| ThemeContext {
        theme: State::create(raw.clone()),
    })
    .theme;
    if *state.peek() != raw {
        state.set(raw.clone());
    }
    crate::ui::liquid_glass::use_provide_glass_tokens(super::glass_tokens_for(raw.scheme));
    raw
}

/// Transparent wrapper component that isolates its child subtree from an enclosing [`use_ink_surface`] by restoring
/// the user's raw Light/Dark/System [`ThemeContext`], clearing [`InkContext`], and restoring [`GlassTokens`].
///
/// Renders its single child directly without an extra wrapper `rect()`, preserving flex/percent sizing, absolute
/// positioning, and `Layer::OverlayLevel`.
#[derive(Clone, PartialEq)]
pub struct RawThemeScope {
    child: Element,
    key: DiffKey,
}

impl KeyExt for RawThemeScope {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl RawThemeScope {
    pub fn new(child: impl IntoElement) -> Self {
        Self {
            child: child.into_element(),
            key: DiffKey::None,
        }
    }
}

impl Component for RawThemeScope {
    fn render(&self) -> impl IntoElement {
        let _ = use_raw_theme_surface();
        self.child.clone()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Whether the window's ink is on: on, unless `ZENDIA_INK=0` (to compare with the theme's plain colours).
pub fn window_ink_enabled() -> bool {
    crate::ui::liquid_glass::ink::ink_enabled()
}

/// `raw` adapted for `ink`, remembered: `use_theme` asks for it on every render inside glass, so the lookup compares
/// only what adaptation reads (the ink, the scheme and both schemes' colours), never whole themes.
pub fn adapted_for(raw: &ResolvedTheme, ink: &InkContext) -> ResolvedTheme {
    type Key = (InkContext, bool, SemanticColors, SemanticColors);
    thread_local! {
        static MEMO: std::cell::RefCell<Vec<(Key, ResolvedTheme)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let key: Key = (*ink, raw.scheme.is_dark(), raw.colors, raw.other_scheme);
    let found = MEMO.with(|memo| {
        let mut memo = memo.borrow_mut();
        let at = memo.iter().position(|(k, _)| *k == key)?;
        // Most recent first: a window asks for the same few over and over.
        let hit = memo.remove(at);
        let adapted = hit.1.clone();
        memo.insert(0, hit);
        Some(adapted)
    });
    if let Some(found) = found {
        return found;
    }
    let adapted = adapt_theme(raw, ink);
    MEMO.with(|memo| {
        let mut memo = memo.borrow_mut();
        memo.truncate(15);
        memo.insert(0, (key, adapted.clone()));
    });
    adapted
}

/// The theme as the user set it, before any surface adapted it.
pub fn use_raw_theme() -> ResolvedTheme {
    match try_consume_context::<RawTheme>() {
        Some(raw) => raw.0.read().clone(),
        None => use_theme(),
    }
}

/// The theme before adaptation, provided once at the root beside [`ThemeContext`].
#[derive(Clone, PartialEq)]
pub struct RawTheme(pub State<ResolvedTheme>);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::liquid_glass::ink::{Backdrop, Polarity};

    fn theme(dark: bool) -> ResolvedTheme {
        ResolvedTheme::resolve(&zendia_browser_core::model::ThemeSettings::default(), dark)
    }

    #[test]
    fn text_and_the_inverted_pill_pass_on_paper() {
        let light = theme(false);
        let paper = InkContext::new(Backdrop::exact(rgb(light.colors.surface)), Polarity::Dark, false);
        let adapted = adapt_theme(&light, &paper);
        let surface = rgb(light.colors.surface);
        assert!(crate::ui::liquid_glass::ink::apca(rgb(adapted.colors.text), surface) >= 75.0);
        let on = crate::ui::liquid_glass::ink::apca(rgb(adapted.colors.text_on_accent), rgb(adapted.colors.accent));
        assert!(on.abs() >= 74.5, "{on}");
    }

    #[test]
    fn a_solid_button_shows_its_hover_and_press_on_dark_and_light_glass() {
        let lightness = |colour: Color| Rgb::from_u8(colour.r(), colour.g(), colour.b()).lightness();
        for (dark, glass) in [(true, Rgb::from_u8(28, 27, 34)), (false, Rgb::from_u8(240, 240, 245))] {
            let raw = theme(dark);
            let ink = InkContext::new(Backdrop::exact(glass), preferred_polarity(&raw), false);
            let colors = adapt_theme(&raw, &ink).colors;
            assert_eq!(colors.accent, colors.text);
            let fill = colors.accent.to_color();
            let (hover, pressed) = crate::ui::kit::solid_fill_states(fill, colors.text_on_accent.to_color());
            // Pale ink darkens and deep ink lightens, and a press goes further the same way.
            let way = if dark { -1.0 } else { 1.0 };
            let (rest, hover, pressed) = (lightness(fill), lightness(hover), lightness(pressed));
            assert!((hover - rest) * way >= 0.06, "hover {rest} -> {hover} (dark {dark})");
            assert!(
                (pressed - hover) * way >= 0.03,
                "press {hover} -> {pressed} (dark {dark})"
            );
        }
    }

    #[test]
    fn a_solid_button_off_glass_keeps_its_lettering_readable() {
        use crate::ui::liquid_glass::ink::wcag_ratio;
        let of = |colour: Color| Rgb::from_u8(colour.r(), colour.g(), colour.b());
        for dark in [false, true] {
            let colors = theme(dark).colors;
            let (fill, lettering) = (colors.accent.to_color(), colors.text_on_accent.to_color());
            let (hover, pressed) = crate::ui::kit::solid_fill_states(fill, lettering);
            for state in [hover, pressed] {
                let ratio = wcag_ratio(of(state), of(lettering));
                assert!(ratio >= 4.5, "{state:?} has {ratio} (dark {dark})");
            }
            let step = (of(fill).lightness() - of(hover).lightness()).abs();
            assert!(step >= 0.03, "hover moves {step} (dark {dark})");
        }
    }

    #[test]
    fn a_dark_space_in_the_light_scheme_takes_light_text() {
        let light = theme(false);
        let coat = Backdrop::coat(&[Rgb::from_u8(40, 30, 70)], 0.6);
        let ink = InkContext::new(coat, Polarity::Dark, false);
        assert_eq!(ink.polarity, Polarity::Light);
        let adapted = adapt_theme(&light, &ink);
        assert!(rgb(adapted.colors.text).lightness() > 0.8, "{:?}", adapted.colors.text);
    }

    #[test]
    fn text_roles_pass_on_tinted_pink_glass() {
        for dark in [false, true] {
            let raw = theme(dark);
            let coat = Backdrop::coat(&[Rgb::from_u8(190, 90, 140)], 0.92);
            let ink = InkContext::new(coat, preferred_polarity(&raw), false);
            let adapted = adapt_theme(&raw, &ink);
            for (colour, target) in [(adapted.colors.text, 60.0), (adapted.colors.text_muted, 48.0)] {
                let lc = coat.worst_lc(rgb(colour), ink.polarity);
                assert!(lc >= target - 0.5, "{colour:?} reaches {lc} (dark scheme {dark})");
            }
        }
    }
}
