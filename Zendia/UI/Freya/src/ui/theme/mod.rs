/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Reactive theme provider and consumer hooks backed by [`BrowserCore`]'s profile theme settings.

#![allow(dead_code, unused_imports)]

pub mod data;
pub mod ink;
pub mod motion;

/// Paint levels for UI drawn above the page.
///
/// Freya paints an element one layer above its parent, so deep page content would cover chrome floated from near the
/// root, and `Layer::Overlay` only jumps relative to the parent. These fixed levels order them whatever their depth.
/// Floating chrome (compact mode's sidebar and top bar, toasts) sits above the page.
pub const CHROME_OVERLAY_LEVEL: u8 = 2;
/// Menus, popovers, dialogs, the address bar and drag previews sit above floating chrome.
pub const POPUP_OVERLAY_LEVEL: u8 = 3;
/// Hover tooltips sit above every popup, menu, picker, and dialog so they are never painted behind their host card.
pub const TOOLTIP_OVERLAY_LEVEL: u8 = POPUP_OVERLAY_LEVEL + 1;
/// Consent prompts (an extension asking to be installed or for more access): above every other surface, so nothing can
/// cover or imitate part of them.
pub const CONSENT_OVERLAY_LEVEL: u8 = TOOLTIP_OVERLAY_LEVEL + 1;

pub use data::{
    ColorPair, FontSizes, GlassSpec, Palette, Radii, ResolvedScheme, ResolvedTheme, Rgba, SemanticColors, ShadowSpec,
    Shadows, Spacing, ThemeRole,
};

use crate::ui::core_view::{CoreView, SliceMask};
use freya::prelude::*;

/// Freya context wrapper carrying the reactive resolved theme.
#[derive(Clone, PartialEq)]
pub struct ThemeContext {
    pub(crate) theme: State<ResolvedTheme>,
}

impl ThemeContext {
    pub fn state(&self) -> State<ResolvedTheme> {
        self.theme
    }
}

/// Freya context wrapper carrying the window shell's effective glass surface scheme (e.g. dark on a dark space or dark
/// Vim-mode window backdrop) so sibling top-level overlays (menus, Site Data Panel, popovers) share the window's glass
/// polarity instead of staying stuck in light glass.
#[derive(Clone, PartialEq)]
pub struct WindowSurfaceScheme(pub State<Option<ResolvedScheme>>);

/// Installs [`WindowSurfaceScheme`] at the top of a browser window before [`use_provide_theme`].
pub fn use_provide_window_surface_scheme() -> State<Option<ResolvedScheme>> {
    use_provide_context(|| WindowSurfaceScheme(State::create(None))).0
}

/// Returns the nearest [`WindowSurfaceScheme`] state, if installed by the enclosing browser window.
pub fn try_use_window_surface_scheme() -> Option<State<Option<ResolvedScheme>>> {
    try_consume_context::<WindowSurfaceScheme>().map(|ctx| ctx.0)
}

/// Resolves the OS dark-mode preference, combining winit's live `PreferredTheme` with the desktop portal fallback on
/// Linux compositors (e.g. Hyprland/Wayland) where `winit::window::Window::theme()` returns `None`.
pub fn use_system_is_dark() -> bool {
    let preferred = Platform::get().current_window().preferred_theme;
    let initial_preferred = use_hook(|| *preferred.peek());
    let cached_desktop = crate::ui::liquid_glass::GlassAppearance::cached_desktop_prefers_dark();
    let desktop_dark = use_state(|| cached_desktop.flatten());
    use_hook(move || {
        if cached_desktop.is_some() {
            return;
        }
        let mut desktop_dark = desktop_dark;
        spawn(async move {
            let read = crate::ui::liquid_glass::GlassAppearance::load_desktop_prefers_dark().await;
            desktop_dark.set_if_modified(read);
        });
    });

    let current_preferred = *preferred.read();
    let portal_dark = *desktop_dark.read();
    // If winit delivered a live ThemeChanged event after window creation, trust it directly.
    if current_preferred != initial_preferred {
        return matches!(current_preferred, PreferredTheme::Dark);
    }
    if matches!(current_preferred, PreferredTheme::Dark) {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        portal_dark.unwrap_or(false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = portal_dark;
        false
    }
}

/// Resolves the theme from `core`'s profile settings and the platform's light/dark preference, keeps it reactive, and
/// installs [`ThemeContext`] into Freya context.
pub fn use_provide_theme(core: &CoreView) -> State<ResolvedTheme> {
    let model = *core.model();
    let system_is_dark = use_system_is_dark();

    let mut theme = use_state(|| ResolvedTheme::resolve(&model.peek().theme, system_is_dark));

    // Keep resolved theme synchronized whenever the core's ThemeSettings or OS dark-mode preference changes.
    let next = ResolvedTheme::resolve(&core.read_slices(SliceMask::THEME).theme, system_is_dark);
    if *theme.peek() != next {
        theme.set(next);
    }

    use_provide_context(|| ThemeContext { theme });
    use_provide_context(|| ink::RawTheme(theme));
    // Every piece of glass in the window (including top-level overlay menus that sit beside `WindowShell`) takes the
    // window's resolved glass polarity so menus never stay in light mode over a dark window.
    let window_surface_scheme = try_use_window_surface_scheme().and_then(|state| *state.read());
    let scheme = window_surface_scheme.unwrap_or_else(|| theme.read().scheme);
    crate::ui::liquid_glass::use_provide_glass_tokens(glass_tokens_for(scheme));
    theme
}

fn env_glass_tinting_override() -> Option<f32> {
    static ENV_TINTING: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *ENV_TINTING.get_or_init(|| {
        std::env::var("ZENDIA_GLASS_TINTING")
            .ok()
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v.clamp(0.0, 1.0))
    })
}

fn appearance_from_settings(
    s: &zendia_browser_core::settings::BrowserSettings,
    desktop_contrast: bool,
    desktop_motion: bool,
    window_focused: bool,
) -> crate::ui::liquid_glass::GlassAppearance {
    crate::ui::liquid_glass::GlassAppearance {
        tinting: env_glass_tinting_override().unwrap_or_else(|| s.glass_tinting()),
        blur_scale: s.glass_blur_scale(),
        reduce_transparency: s.glass_reduce_transparency,
        increase_contrast: s.glass_increase_contrast || desktop_contrast,
        reduce_motion: s.glass_reduce_motion || desktop_motion,
        adaptive: s.glass_adaptive,
        window_focused,
    }
}

/// Provides [`GlassAppearance`](crate::ui::liquid_glass::GlassAppearance) synchronized with both the desktop portal
/// (`high_contrast`, `reduced_motion`) and `core`'s persisted `BrowserSettings` (`glass.*`).
pub fn use_browser_glass_appearance(core: &CoreView) -> State<crate::ui::liquid_glass::GlassAppearance> {
    let cached_desktop = crate::ui::liquid_glass::GlassAppearance::cached_from_desktop();
    let initial_flags = cached_desktop.map_or((false, false), |r| (r.increase_contrast, r.reduce_motion));
    let mut appearance = crate::ui::liquid_glass::use_provide_glass_appearance(|| {
        let model = core.model().peek();
        appearance_from_settings(&model.settings, initial_flags.0, initial_flags.1, true)
    });
    let desktop_flags = use_state(|| initial_flags);
    use_hook(move || {
        if cached_desktop.is_some() {
            return;
        }
        let mut desktop_flags = desktop_flags;
        spawn(async move {
            let read = crate::ui::liquid_glass::GlassAppearance::load_from_desktop().await;
            desktop_flags.set_if_modified((read.increase_contrast, read.reduce_motion));
        });
    });

    let (desktop_contrast, desktop_motion) = *desktop_flags.read();
    let current = *appearance.peek();
    let desired = {
        let model = core.read_slices(SliceMask::SETTINGS);
        appearance_from_settings(
            &model.settings,
            desktop_contrast,
            desktop_motion,
            current.window_focused,
        )
    };
    if current != desired {
        appearance.set(desired);
    }
    appearance
}

/// Theme roles as fills (a window button's dot, a panel's stick) rather than text. The light scheme deepens its
/// colours so text in them stays legible, which turns a small filled mark olive, brown or murky green; a fill takes
/// the dark scheme's vivid tone instead, pulled 15% toward the light one on light so it still sits on light glass.
/// User overrides of the palette and roles apply to both.
pub fn fill_roles<const N: usize>(
    settings: &zendia_browser_core::model::ThemeSettings,
    scheme: ResolvedScheme,
    roles: [ThemeRole; N],
) -> [Rgba; N] {
    use zendia_browser_core::model::ThemeScheme;
    let mut vivid = settings.clone();
    vivid.scheme = ThemeScheme::Dark;
    let vivid = ResolvedTheme::resolve(&vivid, true);
    if scheme == ResolvedScheme::Dark {
        return roles.map(|role| vivid.rgba(role));
    }
    let mut light = settings.clone();
    light.scheme = ThemeScheme::Light;
    let light = ResolvedTheme::resolve(&light, false);
    roles.map(|role| vivid.rgba(role).mix(light.rgba(role), 0.15))
}

/// The glass material for a theme's scheme.
pub fn glass_tokens_for(scheme: ResolvedScheme) -> crate::ui::liquid_glass::GlassTokens {
    match scheme {
        ResolvedScheme::Light => crate::ui::liquid_glass::GlassTokens::LIGHT,
        ResolvedScheme::Dark => crate::ui::liquid_glass::GlassTokens::DARK,
    }
}

/// Provides a caller-managed [`State<ResolvedTheme>`] into Freya context (useful for standalone views and galleries).
#[allow(dead_code)]
pub fn use_provide_theme_state(theme: State<ResolvedTheme>) {
    use_provide_context(|| ThemeContext { theme });
    use_provide_context(|| ink::RawTheme(theme));
}

/// Reads the current [`ResolvedTheme`] from Freya context, falling back to the default dark Tokyonight theme when no
/// provider is installed.
pub fn use_theme() -> ResolvedTheme {
    let theme = match try_consume_context::<ThemeContext>() {
        Some(ctx) => ctx.state().read().clone(),
        None => ResolvedTheme::default(),
    };
    // Inside glass, the theme's text and accent roles are its ink (InkSystem.md section 6): the nearest glass or ink
    // surface says what's behind, and the theme as the user set it is solved against that.
    match crate::ui::liquid_glass::content::try_use_ink() {
        Some(ink) if theme.ink != Some(ink) => {
            let raw = match try_consume_context::<ink::RawTheme>() {
                Some(raw) => raw.0.read().clone(),
                None => theme,
            };
            ink::adapted_for(&raw, &ink)
        }
        _ => theme,
    }
}
