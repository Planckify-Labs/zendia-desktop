/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The "Ink" state: text and icons on the window's glass, before and after the ink system (InkSystem.md), over the
//! three desktops that matter (white, black, a photo), for every swatch of the space theme picker.
//!
//! Each panel is the window's glass as the main window paints it (the space's gradient at the transparency setting's
//! alpha, with its third-stop overlay), over a desktop, with a sidebar and a downloads list on it drawn from the theme's
//! roles and the chrome palette, as the real ones are. "Before" is today's ink; "After" solves it with
//! `use_ink_surface`, the same call the window makes. Under each panel: the worst contrast every role reaches on that
//! desktop, APCA Lc and the WCAG 2 ratio.

use crate::gallery::sections::liquid_glass::{Pill, Scene, Site};
use crate::ui::chrome::layout::{
    BackdropEndpoints, ChromePalette, window_backdrop_endpoints_for_appearance, window_backdrop_extra_stops,
};
use crate::ui::chrome::window::window_ink_backdrop;
use crate::ui::kit::icon_set::IconSize;
use crate::ui::kit::icons::Icon;
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::ink::{Backdrop, Rgb, apca, wcag_ratio};
use crate::ui::liquid_glass::tokens::Rgba as GlassRgba;
use crate::ui::liquid_glass::{GlassTokens, TextLook, WindowGlass, css_text, window_glass_alpha};
use crate::ui::theme::ink::{rgb, use_ink_surface, use_raw_theme};
use crate::ui::theme::{ResolvedScheme, ResolvedTheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::space_appearance::{GRADIENT_PRESET_PAGES, SpaceAppearance, SpaceColorScheme};

/// Hyprland's default blur contrast (`decoration:blur:contrast`), as on the user's desktop.
const COMPOSITOR_CONTRAST: f32 = 0.8916;

/// What's behind the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Desktop {
    White,
    Black,
    Photo,
}

impl Desktop {
    fn title(self) -> &'static str {
        match self {
            Desktop::White => "Over a white window",
            Desktop::Black => "Over a black terminal",
            Desktop::Photo => "Over a wallpaper",
        }
    }

    /// The desktop's colours after the compositor's frost, for the contrast readout: a photo counts as its darkest and
    /// lightest.
    fn samples(self) -> Vec<Rgb> {
        let raw = match self {
            Desktop::White => vec![Rgb::new(0.97, 0.97, 0.97)],
            Desktop::Black => vec![Rgb::new(0.05, 0.05, 0.05)],
            Desktop::Photo => vec![Rgb::new(0.08, 0.07, 0.12), Rgb::new(0.85, 0.80, 0.78)],
        };
        let k = COMPOSITOR_CONTRAST;
        raw.into_iter()
            .map(|c| Rgb::new((c.r - 0.5) * k + 0.5, (c.g - 0.5) * k + 0.5, (c.b - 0.5) * k + 0.5))
            .collect()
    }
}

/// The window's glass for a swatch: its gradient's endpoints at the glass alpha, its middle stop, its overlay.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Coat {
    endpoints: BackdropEndpoints,
    mid: Option<Rgba>,
    overlay: Option<Rgba>,
}

impl Coat {
    fn of(appearance: &SpaceAppearance, scheme: ResolvedScheme, alpha: f32) -> Self {
        let endpoints = window_backdrop_endpoints_for_appearance(None, Some(appearance), scheme);
        let (mid, overlay) = window_backdrop_extra_stops(Some(appearance), scheme);
        Self {
            endpoints: BackdropEndpoints {
                start: endpoints.start.with_alpha(alpha),
                end: endpoints.end.with_alpha(alpha),
                ..endpoints
            },
            mid: mid.map(|m| m.with_alpha(alpha)),
            overlay,
        }
    }

    /// What the coat shows over `desktop`.
    fn over(&self, desktop: Desktop) -> Vec<Rgb> {
        let mut stops = vec![self.endpoints.start, self.endpoints.end];
        stops.extend(self.mid);
        let mut out = Vec::new();
        for under in desktop.samples() {
            for stop in &stops {
                let seen = under.under(rgb(*stop), stop.a as f32 / 255.0);
                out.push(seen);
                if let Some(overlay) = self.overlay {
                    out.push(seen.under(rgb(overlay), overlay.a as f32 / 255.0));
                }
            }
        }
        out
    }
}

#[derive(Clone, PartialEq)]
pub struct InkDemo {
    pub site: Site,
}

impl Component for InkDemo {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let theme = use_theme();
        // `ZENDIA_GALLERY_INK=page,swatch` picks the first swatch shown, for screenshots.
        let start = std::env::var("ZENDIA_GALLERY_INK")
            .ok()
            .and_then(|v| {
                let (a, b) = v.split_once(',')?;
                Some((a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?))
            })
            .unwrap_or((0, 1));
        let mut page = use_state(move || start.0);
        let mut swatch = use_state(move || start.1);
        let mut space_scheme = use_state(|| SpaceColorScheme::Auto);
        let appearance = use_glass_appearance();
        let tokens = GlassTokens::of(match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::GlassScheme::Dark,
            ResolvedScheme::Light => crate::ui::liquid_glass::GlassScheme::Light,
        });
        let alpha = window_glass_alpha(&tokens, &appearance);
        let mut space = SpaceAppearance::from_preset(*page.read(), *swatch.read()).unwrap_or_default();
        space.scheme = *space_scheme.read();
        let coat = Coat::of(&space, theme.scheme, alpha);

        let presets = GRADIENT_PRESET_PAGES;
        let page_pills = rect()
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .children(presets.iter().enumerate().map(|(i, each)| {
                Pill {
                    site,
                    label: each.label,
                    on: *page.read() == i,
                    on_press: EventHandler::new(move |_| page.set(i)),
                }
                .into_element()
            }));
        let swatches = rect()
            .direction(Direction::Horizontal)
            .spacing(8.0)
            .cross_align(Alignment::Center)
            .children((0..presets[*page.read()].presets.len()).map(|i| {
                let mut look = SpaceAppearance::from_preset(*page.read(), i).unwrap_or_default();
                look.scheme = *space_scheme.read();
                let end = window_backdrop_endpoints_for_appearance(None, Some(&look), theme.scheme);
                let selected = *swatch.read() == i;
                rect()
                    .width(Size::px(26.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(13.0))
                    .background(end.to_gradient())
                    .border(
                        Border::new()
                            .width(if selected { 2.5 } else { 1.0 })
                            .alignment(BorderAlignment::Outer)
                            .fill(if selected { site.fg.color() } else { site.line.color() }),
                    )
                    .on_press(move |_| swatch.set(i))
                    .into_element()
            }));
        let schemes = rect().direction(Direction::Horizontal).spacing(6.0).children(
            [
                ("Space: auto", SpaceColorScheme::Auto),
                ("Light", SpaceColorScheme::Light),
                ("Dark", SpaceColorScheme::Dark),
            ]
            .into_iter()
            .map(|(label, scheme)| {
                Pill {
                    site,
                    label,
                    on: *space_scheme.read() == scheme,
                    on_press: EventHandler::new(move |_| space_scheme.set(scheme)),
                }
                .into_element()
            }),
        );

        let row = |adapted: bool| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .spacing(12.0)
                .children(
                    [Desktop::White, Desktop::Black, Desktop::Photo]
                        .into_iter()
                        .map(move |desktop| {
                            Panel {
                                site,
                                desktop,
                                coat,
                                adapted,
                            }
                            .into_element()
                        }),
                )
        };

        rect()
            .width(Size::fill())
            .spacing(12.0)
            .child(css_text(
                "Pick a swatch as in the space theme picker. Each panel is the window's glass over a desktop; the \
                 top row is today's ink, the bottom row the ink system's. The numbers are the worst each role \
                 reaches there (APCA Lc / WCAG 2): Primary needs 75, Secondary 60, accents 60.",
                TextLook::new(13.0, 400, site.muted),
            ))
            .child(page_pills)
            .child(swatches)
            .child(schemes)
            .child(css_text("Before", TextLook::new(14.0, 600, site.fg)))
            .child(row(false))
            .child(css_text("After", TextLook::new(14.0, 600, site.fg)))
            .child(row(true))
    }
}

/// One desktop, the window's glass over it, and a sidebar on that.
#[derive(Clone, PartialEq)]
struct Panel {
    site: Site,
    desktop: Desktop,
    coat: Coat,
    adapted: bool,
}

impl Component for Panel {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let desktop = self.desktop;
        let coat = self.coat;
        let theme = use_theme();
        let tokens = GlassTokens::of(match theme.scheme {
            ResolvedScheme::Dark => crate::ui::liquid_glass::GlassScheme::Dark,
            ResolvedScheme::Light => crate::ui::liquid_glass::GlassScheme::Light,
        });
        let picture = Scene::Sonoma.picture();
        // The desktop as the compositor shows it through the window: Hyprland's blur (size 8, 2 passes, about a 14px
        // gaussian) and its contrast (0.8916, toward mid grey).
        let paint_desktop = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                use freya::engine::prelude::*;
                let (w, h) = (ctx.size.width, ctx.size.height);
                let k = COMPOSITOR_CONTRAST;
                let t = (1.0 - k) * 0.5;
                let contrast: [f32; 20] = [
                    k, 0.0, 0.0, 0.0, t, 0.0, k, 0.0, 0.0, t, 0.0, 0.0, k, 0.0, t, 0.0, 0.0, 0.0, 1.0, 0.0,
                ];
                let blur = image_filters::blur((14.0, 14.0), TileMode::Clamp, None, None);
                let frost = image_filters::color_filter(color_filters::matrix_row_major(&contrast, None), blur, None);
                let mut layer = Paint::default();
                layer.set_image_filter(frost);
                canvas.save_layer(&SaveLayerRec::default().paint(&layer));
                let mut paint = Paint::default();
                paint.set_anti_alias(true);
                match (desktop, &picture) {
                    (Desktop::Photo, Some(picture)) => {
                        let placed = picture.cover(w, h);
                        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear);
                        canvas.draw_image_rect_with_sampling_options(&picture.image, None, placed, sampling, &paint);
                    }
                    (Desktop::Black, _) => {
                        // A terminal: black, with lines of light grey and coloured text.
                        paint.set_color(Color::from_rgb(0, 0, 0));
                        canvas.draw_paint(&paint);
                        let colours = [
                            Color::from_rgb(200, 200, 200),
                            Color::from_rgb(120, 200, 120),
                            Color::from_rgb(200, 200, 200),
                            Color::from_rgb(120, 160, 230),
                        ];
                        for line in 0..18 {
                            paint.set_color(colours[line % colours.len()]);
                            let width = 40.0 + ((line * 53) % 150) as f32;
                            canvas.draw_rect(Rect::from_xywh(10.0, 12.0 + line as f32 * 18.0, width, 5.0), &paint);
                        }
                    }
                    _ => {
                        // An editor or a page: white, with lines of dark text.
                        paint.set_color(Color::from_rgb(255, 255, 255));
                        canvas.draw_paint(&paint);
                        paint.set_color(Color::from_rgb(40, 40, 40));
                        for line in 0..18 {
                            let width = 60.0 + ((line * 71) % 150) as f32;
                            canvas.draw_rect(Rect::from_xywh(14.0, 14.0 + line as f32 * 18.0, width, 4.0), &paint);
                        }
                    }
                }
                canvas.restore();
            }
        });
        let overlay = coat.overlay.map(|tint| {
            rect()
                .position(Position::new_absolute().left(0.0).top(0.0))
                .width(Size::percent(100.0))
                .height(Size::percent(100.0))
                .background(
                    LinearGradient::new()
                        .angle(180.0)
                        .stop((Color::from(tint), 0.0))
                        .stop((Color::from(tint.with_alpha(0.0)), 100.0)),
                )
        });
        let glass = rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(coat.endpoints.to_gradient_with_mid(coat.mid))
            .maybe_child(overlay)
            .child(if self.adapted {
                Adapted { coat }.into_element()
            } else {
                Unadapted.into_element()
            })
            // The window glass's own light: its rim and the sheen under its top edge, as the main window lays it.
            .child(WindowGlass::new(tokens));
        rect()
            .width(Size::px(245.0))
            .spacing(6.0)
            .child(css_text(desktop.title(), TextLook::new(12.0, 500, site.muted)))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(330.0))
                    .corner_radius(CornerRadius::new_all(12.0))
                    .overflow(Overflow::Clip)
                    .background(Fill::Callback(paint_desktop))
                    .child(glass),
            )
            .child(Readout {
                site,
                desktop,
                coat,
                adapted: self.adapted,
            })
    }
}

/// Today's ink: the theme's colours and the chrome palette as the scheme gives them.
#[derive(Clone, PartialEq)]
struct Unadapted;

impl Component for Unadapted {
    fn render(&self) -> impl IntoElement {
        let theme = use_raw_theme();
        Sidebar {
            theme,
            palette_scheme: None,
        }
    }
}

/// The ink system's: the same call the window makes.
#[derive(Clone, PartialEq)]
struct Adapted {
    coat: Coat,
}

impl Component for Adapted {
    fn render(&self) -> impl IntoElement {
        let surface = use_ink_surface(window_ink_backdrop(
            self.coat.endpoints,
            self.coat.mid,
            self.coat.overlay,
        ));
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .color(surface.text_colour())
            .child(AdaptedSidebar)
    }
}

/// Reads the adapted theme from inside the surface, as every real component does.
#[derive(Clone, PartialEq)]
struct AdaptedSidebar;

impl Component for AdaptedSidebar {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        Sidebar {
            theme,
            palette_scheme: Some(()),
        }
    }
}

/// The reference designs' layout, drawn from the theme's roles and the chrome palette as the real chrome is: a dots
/// row and a tag, a solid inverted pill beside a glass button, and an inner card with a search well, rows with solid
/// icon circles, a selected row, quieter rows and one fading under the edge, then a date header and a status.
#[derive(Clone, PartialEq)]
struct Sidebar {
    theme: ResolvedTheme,
    /// Whether the palette follows the ink (`for_theme`) rather than the scheme.
    palette_scheme: Option<()>,
}

impl Component for Sidebar {
    fn render(&self) -> impl IntoElement {
        let theme = &self.theme;
        let palette = if self.palette_scheme.is_some() {
            ChromePalette::for_theme(theme)
        } else {
            ChromePalette::for_scheme(theme.scheme)
        };
        let text = palette.text;
        let muted = palette.text_muted;
        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let border = theme.color(ThemeRole::Border);
        let tertiary = theme
            .tones
            .map(|t| crate::ui::theme::ink::rgba(t.tertiary).to_color())
            .unwrap_or(muted);
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new(10.0, 10.0, 10.0, 10.0))
            .spacing(8.0)
            .cross_align(Alignment::Center)
            .child(label_text("•••", 11.0, 700, muted))
            .child(
                rect()
                    .padding(Gaps::new(3.0, 9.0, 3.0, 9.0))
                    .corner_radius(CornerRadius::new_all(99.0))
                    .background(palette.surface_pill)
                    .child(label_text("Default space · 6 tabs", 11.0, 500, text)),
            )
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .child(
                        rect()
                            .height(Size::px(34.0))
                            .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                            .corner_radius(CornerRadius::new_all(99.0))
                            .background(accent)
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::Center)
                            .spacing(6.0)
                            .child(Icon::new("plus").size(IconSize::Small).color(on_accent))
                            .child(label_text("New Tab", 13.0, 600, on_accent)),
                    )
                    .child(
                        rect()
                            .width(Size::px(48.0))
                            .height(Size::px(34.0))
                            .corner_radius(CornerRadius::new_all(99.0))
                            .background(palette.surface_pill)
                            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                            .main_align(Alignment::Center)
                            .cross_align(Alignment::Center)
                            .child(Icon::new("sidebar").size(IconSize::Regular).color(text)),
                    ),
            )
            .child(if self.palette_scheme.is_some() {
                CardBody {
                    theme: theme.clone(),
                    adapted: true,
                    card: Color::TRANSPARENT,
                }
                .into_element()
            } else {
                CardBody {
                    theme: theme.clone(),
                    adapted: false,
                    card: palette.surface_pill,
                }
                .into_element()
            })
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .child(label_text("DEC 5", 11.0, 600, tertiary))
                    .child(label_text("Done", 11.0, 600, theme.color(ThemeRole::Success))),
            )
    }
}

/// The inner card's content: a search well, rows with icon circles, a selected row, quieter rows and a fading one.
#[derive(Clone, PartialEq)]
struct CardBody {
    theme: ResolvedTheme,
    adapted: bool,
    card: Color,
}

impl Component for CardBody {
    fn render(&self) -> impl IntoElement {
        let theme = &self.theme;
        let palette = if self.adapted {
            ChromePalette::for_theme(theme)
        } else {
            ChromePalette::for_scheme(theme.scheme)
        };
        let card = self.card;
        let text = palette.text;
        let muted = palette.text_muted;
        let accent = theme.color(ThemeRole::Accent);
        let on_accent = theme.color(ThemeRole::TextOnAccent);
        let border = theme.color(ThemeRole::Border);
        let faded = theme
            .tones
            .map(|t| crate::ui::theme::ink::rgba(t.disabled).to_color())
            .unwrap_or(muted);
        let circle = |name: &'static str, fill: Color, glyph: Color| {
            rect()
                .width(Size::px(22.0))
                .height(Size::px(22.0))
                .corner_radius(CornerRadius::new_all(11.0))
                .background(fill)
                .main_align(Alignment::Center)
                .cross_align(Alignment::Center)
                .child(Icon::new(name).size(IconSize::Small).color(glyph))
        };
        let row = |icon: &'static str, label: &'static str, colour: Color, plate: Option<Color>, trailing: bool| {
            rect()
                .width(Size::fill())
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 8.0, 0.0, 10.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .background(plate.unwrap_or(Color::TRANSPARENT))
                .content(Content::Flex)
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .spacing(8.0)
                .child(Icon::new(icon).size(IconSize::Regular).color(colour))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .child(label_text(label, 13.0, 500, colour)),
                )
                .maybe_child(trailing.then(|| circle("play", accent, on_accent)))
        };
        rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 6.0, 8.0, 6.0))
            .corner_radius(CornerRadius::new_all(18.0))
            .background(card)
            .border(
                Border::new()
                    .width(if card == Color::TRANSPARENT { 0.0 } else { 1.0 })
                    .alignment(BorderAlignment::Inner)
                    .fill(border),
            )
            .spacing(2.0)
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(32.0))
                    .margin(Gaps::new(0.0, 0.0, 4.0, 0.0))
                    .padding(Gaps::new(0.0, 10.0, 0.0, 12.0))
                    .corner_radius(CornerRadius::new_all(99.0))
                    .background(palette.urlbar_bg)
                    .content(Content::Flex)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .child(label_text("Search tabs", 13.0, 400, muted)),
                    )
                    .child(Icon::new("search").size(IconSize::Regular).color(text)),
            )
            .child(row("globe", "New Tab", text, Some(palette.tab_selected_bg), true))
            .child(row("chat", "Chat", text, None, true))
            .child(row("play", "YouTube", muted, None, false))
            .child(row("music", "YouTube Music", muted, None, false))
            .child(row("download", "Release checklist", faded, None, false))
    }
}

fn label_text(text: &'static str, size: f32, weight: i32, colour: Color) -> Element {
    label()
        .text(text)
        .font_size(size)
        .font_weight(FontWeight::from(weight))
        .color(colour)
        .max_lines(1)
        .into_element()
}

/// The worst contrast each role reaches on one desktop.
#[derive(Clone, PartialEq)]
struct Readout {
    site: Site,
    desktop: Desktop,
    coat: Coat,
    adapted: bool,
}

impl Component for Readout {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let raw = use_raw_theme();
        let seen = Backdrop::of(&self.coat.over(self.desktop));
        let theme = if self.adapted {
            let backdrop = window_ink_backdrop(self.coat.endpoints, self.coat.mid, self.coat.overlay);
            let ink = crate::ui::liquid_glass::content::InkContext::new(
                backdrop,
                crate::ui::theme::ink::preferred_polarity(&raw),
                use_glass_appearance().increase_contrast,
            );
            crate::ui::theme::ink::adapt_theme(&raw, &ink)
        } else {
            raw.clone()
        };
        let palette = if self.adapted {
            ChromePalette::for_theme(&theme)
        } else {
            ChromePalette::for_scheme(theme.scheme)
        };
        let colour_of = |c: Color| Rgba::new(c.r(), c.g(), c.b(), c.a());
        let lines = [
            ("Text", colour_of(palette.text), 75.0),
            ("Muted", colour_of(palette.text_muted), 60.0),
            ("Pill", theme.colors.accent, 30.0),
            ("Success", theme.colors.success, 60.0),
        ];
        let measure = |colour: Rgba| {
            // Text with alpha is what it looks like over each backdrop colour.
            let alpha = colour.a as f32 / 255.0;
            let mut worst_lc = f32::MAX;
            let mut worst_ratio = f32::MAX;
            for bg in seen.samples() {
                let ink = bg.under(rgb(colour), alpha);
                let lc = apca(ink, *bg).abs();
                worst_lc = worst_lc.min(lc);
                worst_ratio = worst_ratio.min(wcag_ratio(ink, *bg));
            }
            (worst_lc, worst_ratio)
        };
        rect()
            .width(Size::fill())
            .spacing(2.0)
            .children(lines.into_iter().map(|(name, colour, target)| {
                let (lc, ratio) = measure(colour);
                let name = if name == "Pill" {
                    // The pill is a plate (Lc 30 against the glass); its lettering is measured on it.
                    let on = apca(rgb(theme.colors.text_on_accent), rgb(colour)).abs();
                    return css_text(
                        format!("Pill: Lc {lc:.0} on glass, lettering Lc {on:.0}"),
                        TextLook {
                            features: vec!["tnum"],
                            ..TextLook::new(
                                11.0,
                                if lc >= 30.0 && on >= 74.5 { 400 } else { 600 },
                                if lc >= 30.0 && on >= 74.5 {
                                    site.muted
                                } else {
                                    GlassRgba {
                                        r: 220.0,
                                        g: 40.0,
                                        b: 60.0,
                                        a: 1.0,
                                    }
                                },
                            )
                        },
                    );
                } else {
                    name
                };
                let pass = lc >= target - 0.5;
                let look = TextLook {
                    features: vec!["tnum"],
                    ..TextLook::new(
                        11.0,
                        if pass { 400 } else { 600 },
                        if pass {
                            site.muted
                        } else {
                            GlassRgba {
                                r: 220.0,
                                g: 40.0,
                                b: 60.0,
                                a: 1.0,
                            }
                        },
                    )
                };
                css_text(format!("{name}: Lc {lc:.0} / {ratio:.1}:1"), look)
            }))
    }
}
