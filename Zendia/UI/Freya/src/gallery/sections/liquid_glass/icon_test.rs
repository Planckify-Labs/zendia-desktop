/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The icon test (IconGuide.md): one filled, rounded icon at every size, five ways (solid; duotone; a solid glyph on
//! a glass button; a glyph made of glass; duotone with its back made of glass), over a white page, a dark page and
//! two wallpapers, with the glass's settings to tune, so whether glass icons work at small sizes can be judged by eye.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use freya::prelude::*;
use skia_safe::{
    BlendMode, Canvas, Color as SkColor, Font, FontMgr, Paint, PaintCap, PaintJoin, PaintStyle, Path, Rect as SkRect,
};

use super::{ARTICLE, COLUMN, PAGE_DARK, PAGE_LIGHT, Page, Pill, Site};
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::corners::Corners;
use crate::ui::liquid_glass::glass::{Glass, GlassMaterial, GlassTune, paint_shaped_glass};
use crate::ui::liquid_glass::picture::{
    GLASS_OVER_BACKDROP, GlassBackdrop, GlassPicture, backdrop_picture, picture, try_use_glass_backdrop,
    use_provide_glass_backdrop,
};
use crate::ui::liquid_glass::tokens::{GlassTokens, Rgba, rgb, use_glass_tokens, use_provide_glass_tokens};
use crate::ui::liquid_glass::{GEIST, GlassSlider, GlassVariant, TextLook, css_text};

/// The sizes the guide allows (12, 16, 20) and the display sizes (32, 48, 64).
const SIZES: [f32; 6] = [12.0, 16.0, 20.0, 32.0, 48.0, 64.0];
/// The column of size labels beside each stage.
const LABELS: f32 = 44.0;
const TREATMENTS: [&str; 5] = ["Solid", "Duotone", "Glass button", "Glass glyph", "Duotone + glass"];
/// Where a front shape is parted from what's behind it, in the 24px grid.
const GAP: f32 = 1.5;

/// The button around a glyph: as tall as the glyph and some room each side.
fn button(size: f32) -> f32 {
    size + 2.0 * (size * 0.3).round().max(5.0)
}

fn row_height(size: f32) -> f32 {
    button(size).max(size) + 14.0
}

fn stage_height() -> f32 {
    SIZES.iter().map(|size| row_height(*size)).sum::<f32>() + 24.0
}

// ---------------------------------------------------------------------------------------------------------------------
// The icons: filled and rounded, on a 24px grid.

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ink {
    Fill,
    /// A line with round ends, this wide.
    Line(f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    /// The area behind: duotone's faint layer.
    Back,
    /// A shape in front, parted from what's behind it by a gap.
    Front,
    /// A mark cut out of what's behind it (drawn on top in duotone).
    Mark,
}

struct IconLayer {
    d: &'static str,
    ink: Ink,
    role: Role,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum TestIcon {
    Download,
    Shield,
    Folder,
    Bookmark,
}

const ICONS: [TestIcon; 4] = [
    TestIcon::Download,
    TestIcon::Shield,
    TestIcon::Folder,
    TestIcon::Bookmark,
];

impl TestIcon {
    fn label(self) -> &'static str {
        match self {
            TestIcon::Download => "Download",
            TestIcon::Shield => "Security",
            TestIcon::Folder => "Folder",
            TestIcon::Bookmark => "Bookmark",
        }
    }

    fn layers(self) -> &'static [IconLayer] {
        match self {
            TestIcon::Download => &[
                IconLayer {
                    d: "M3 15.6c0-.6.5-1.1 1.1-1.1h3.3c.6 0 1.1.3 1.4.8l.4.7c.3.5.8.8 1.4.8h2.8c.6 0 1.1-.3 1.4-.8l.4-.7c.3-.5.8-.8 1.4-.8h3.3c.6 0 1.1.5 1.1 1.1V18a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3z",
                    ink: Ink::Fill,
                    role: Role::Back,
                },
                IconLayer {
                    d: "M12 3.8v9.4M7.8 9.4 12 13.6l4.2-4.2",
                    ink: Ink::Line(2.6),
                    role: Role::Front,
                },
            ],
            TestIcon::Shield => &[
                IconLayer {
                    d: "M12 2.4c.3 0 .6.1.9.2l6.3 2.4c.6.2 1 .8 1 1.4v5.2c0 4.7-3.2 8.5-7.7 10a1.6 1.6 0 0 1-1 0c-4.5-1.5-7.7-5.3-7.7-10V6.4c0-.6.4-1.2 1-1.4l6.3-2.4c.3-.1.6-.2.9-.2z",
                    ink: Ink::Fill,
                    role: Role::Back,
                },
                IconLayer {
                    d: "M8.4 12.1l2.5 2.5 4.7-4.9",
                    ink: Ink::Line(2.3),
                    role: Role::Mark,
                },
            ],
            TestIcon::Folder => &[
                IconLayer {
                    d: "M2.5 6.6A2.6 2.6 0 0 1 5.1 4h3.8c.7 0 1.4.3 1.9.8L12 6h6.9a2.6 2.6 0 0 1 2.6 2.6v1.4h-19z",
                    ink: Ink::Fill,
                    role: Role::Back,
                },
                IconLayer {
                    d: "M2.5 10.4c0-.9.7-1.6 1.6-1.6h15.8c.9 0 1.6.7 1.6 1.6v7a2.6 2.6 0 0 1-2.6 2.6H5.1a2.6 2.6 0 0 1-2.6-2.6z",
                    ink: Ink::Fill,
                    role: Role::Front,
                },
            ],
            TestIcon::Bookmark => &[
                IconLayer {
                    d: "M5.8 4.8A2.8 2.8 0 0 1 8.6 2h6.8a2.8 2.8 0 0 1 2.8 2.8v15.4c0 .9-1 1.4-1.7.9L12 17.8l-4.5 3.3c-.7.5-1.7 0-1.7-.9z",
                    ink: Ink::Fill,
                    role: Role::Back,
                },
                IconLayer {
                    d: "m12 5.9 1.25 2.55 2.8.4-2.03 1.98.48 2.79L12 12.3l-2.5 1.32.48-2.79-2.03-1.98 2.8-.4z",
                    ink: Ink::Fill,
                    role: Role::Mark,
                },
            ],
        }
    }
}

thread_local! {
    static PATHS: RefCell<HashMap<&'static str, Path>> = RefCell::new(HashMap::new());
}

fn path_of(d: &'static str) -> Option<Path> {
    PATHS.with(|paths| {
        if let Some(path) = paths.borrow().get(d) {
            return Some(path.clone());
        }
        let path = Path::from_svg(d)?;
        paths.borrow_mut().insert(d, path.clone());
        Some(path)
    })
}

/// Draws a layer, widened by `grow` on every side.
fn draw_layer(canvas: &Canvas, layer: &IconLayer, colour: SkColor, grow: f32, blend: BlendMode) {
    let Some(path) = path_of(layer.d) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(colour);
    paint.set_blend_mode(blend);
    paint.set_stroke_cap(PaintCap::Round);
    paint.set_stroke_join(PaintJoin::Round);
    match layer.ink {
        Ink::Fill => {
            if grow > 0.0 {
                paint.set_style(PaintStyle::StrokeAndFill);
                paint.set_stroke_width(2.0 * grow);
            } else {
                paint.set_style(PaintStyle::Fill);
            }
        }
        Ink::Line(width) => {
            paint.set_style(PaintStyle::Stroke);
            paint.set_stroke_width(width + 2.0 * grow);
        }
    }
    canvas.draw_path(&path, &paint);
}

/// The icon in one colour (canvas set to the 24px grid): fronts parted from what's behind, marks cut out.
fn paint_mono(canvas: &Canvas, icon: TestIcon, colour: SkColor) {
    canvas.save_layer(&skia_safe::canvas::SaveLayerRec::default());
    for layer in icon.layers() {
        match layer.role {
            Role::Back => draw_layer(canvas, layer, colour, 0.0, BlendMode::SrcOver),
            Role::Front => {
                draw_layer(canvas, layer, SkColor::BLACK, GAP, BlendMode::DstOut);
                draw_layer(canvas, layer, colour, 0.0, BlendMode::SrcOver);
            }
            Role::Mark => draw_layer(canvas, layer, SkColor::BLACK, 0.0, BlendMode::DstOut),
        }
    }
    canvas.restore();
}

/// The back layers, faint (or left out), and the fronts and marks at full strength over them.
fn paint_duotone(canvas: &Canvas, icon: TestIcon, colour: Rgba, secondary: Option<f32>) {
    if let Some(secondary) = secondary {
        // One layer, so overlapping back shapes don't add up.
        canvas.save_layer_alpha_f(None, secondary);
        for layer in icon.layers().iter().filter(|layer| layer.role == Role::Back) {
            draw_layer(canvas, layer, colour.sk(), 0.0, BlendMode::SrcOver);
        }
        canvas.restore();
    }
    for layer in icon.layers().iter().filter(|layer| layer.role != Role::Back) {
        draw_layer(canvas, layer, colour.sk(), 0.0, BlendMode::SrcOver);
    }
}

fn paint_back(canvas: &Canvas, icon: TestIcon) {
    for layer in icon.layers().iter().filter(|layer| layer.role == Role::Back) {
        draw_layer(canvas, layer, SkColor::WHITE, 0.0, BlendMode::SrcOver);
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The settings.

/// The glass the icons are made of, as the lens's settings make the lens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconSettings {
    variant: GlassVariant,
    depth: f32,
    bend: f32,
    dispersion: f32,
    zoom: f32,
    blur: f32,
    rim: f32,
    duotone: f32,
    tint: f32,
    saturate: f32,
}

impl IconSettings {
    /// A variant's own material, with the bevel and bend of glisse's glass.
    fn of(variant: GlassVariant) -> Self {
        let tokens = GlassTokens::DARK;
        let material = GlassMaterial::of(&tokens, variant, None);
        Self {
            variant,
            depth: 0.6,
            bend: 2.0,
            dispersion: 0.6,
            zoom: 1.0,
            blur: material.blur,
            rim: material.rim_shine,
            duotone: 0.35,
            tint: material.tint.a,
            saturate: material.saturate,
        }
    }

    /// The material for glass of these settings, over a stage of `tokens`, as the person has set glass to look.
    fn material(&self, tokens: &GlassTokens, appearance: &crate::ui::liquid_glass::GlassAppearance) -> GlassMaterial {
        let mut material = GlassMaterial::of(tokens, self.variant, None);
        material.depth = Some(self.depth);
        material.bend = Some(self.bend);
        material.dispersion = Some(self.dispersion);
        material.zoom = self.zoom;
        material.blur = self.blur;
        material.rim_shine = self.rim;
        material.saturate = self.saturate;
        material.tint = material.tint.with_alpha(self.tint);
        material.with_appearance(appearance, tokens, self.variant, false)
    }

    /// The same settings for a `Glass` button (its tint stays its own, so it can flip with what's behind it).
    fn tune(&self) -> GlassTune {
        GlassTune {
            depth: Some(self.depth),
            bend: Some(self.bend),
            dispersion: Some(self.dispersion),
            zoom: Some(self.zoom),
            blur: Some(self.blur),
            saturate: Some(self.saturate),
            rim_shine: Some(self.rim),
            ..GlassTune::default()
        }
    }
}

struct IconSetting {
    label: &'static str,
    min: f32,
    max: f32,
    step: f32,
    places: usize,
    get: fn(&IconSettings) -> f32,
    set: fn(&mut IconSettings, f32),
}

const SETTINGS: [IconSetting; 9] = [
    IconSetting {
        label: "Depth",
        min: 0.05,
        max: 1.0,
        step: 0.01,
        places: 2,
        get: |s| s.depth,
        set: |s, v| s.depth = v,
    },
    IconSetting {
        label: "Bend",
        min: -1.0,
        max: 4.0,
        step: 0.05,
        places: 2,
        get: |s| s.bend,
        set: |s, v| s.bend = v,
    },
    IconSetting {
        label: "Dispersion",
        min: 0.0,
        max: 3.0,
        step: 0.05,
        places: 2,
        get: |s| s.dispersion,
        set: |s, v| s.dispersion = v,
    },
    IconSetting {
        label: "Zoom",
        min: 1.0,
        max: 2.0,
        step: 0.01,
        places: 2,
        get: |s| s.zoom,
        set: |s, v| s.zoom = v,
    },
    IconSetting {
        label: "Frost",
        min: 0.0,
        max: 24.0,
        step: 0.5,
        places: 1,
        get: |s| s.blur,
        set: |s, v| s.blur = v,
    },
    IconSetting {
        label: "Rim",
        min: 0.0,
        max: 1.5,
        step: 0.05,
        places: 2,
        get: |s| s.rim,
        set: |s, v| s.rim = v,
    },
    IconSetting {
        label: "Tint",
        min: 0.0,
        max: 1.0,
        step: 0.01,
        places: 2,
        get: |s| s.tint,
        set: |s, v| s.tint = v,
    },
    IconSetting {
        label: "Saturate",
        min: 0.5,
        max: 2.5,
        step: 0.05,
        places: 2,
        get: |s| s.saturate,
        set: |s, v| s.saturate = v,
    },
    IconSetting {
        label: "Duotone back",
        min: 0.1,
        max: 0.8,
        step: 0.05,
        places: 2,
        get: |s| s.duotone,
        set: |s, v| s.duotone = v,
    },
];

thread_local! {
    /// The settings and the icon, kept while the gallery switches states.
    static KEPT: RefCell<Option<(IconSettings, TestIcon)>> = const { RefCell::new(None) };
}

// ---------------------------------------------------------------------------------------------------------------------
// The page.

/// The icon test: its settings, then a stage for each backdrop.
#[derive(Clone, PartialEq)]
pub struct IconTest {
    pub site: Site,
}

impl Component for IconTest {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let kept = KEPT.with(|kept| *kept.borrow());
        let settings = use_state(move || {
            kept.map(|kept| kept.0)
                .unwrap_or(IconSettings::of(GlassVariant::Default))
        });
        let icon = use_state(move || kept.map(|kept| kept.1).unwrap_or(TestIcon::Download));
        KEPT.with(|kept| *kept.borrow_mut() = Some((*settings.read(), *icon.read())));
        let now = *settings.read();
        let chosen = *icon.read();

        let icon_pills = rect()
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .children(ICONS.iter().map(|each| {
                let each = *each;
                let mut icon = icon;
                Pill {
                    site,
                    label: each.label(),
                    on: chosen == each,
                    on_press: EventHandler::new(move |_| icon.set(each)),
                }
                .into_element()
            }));
        let variant_pills = rect().direction(Direction::Horizontal).spacing(6.0).children(
            [
                ("Default glass", GlassVariant::Default),
                ("Regular", GlassVariant::Regular),
                ("Clear", GlassVariant::Clear),
            ]
            .into_iter()
            .map(|(label, variant)| {
                let mut settings = settings;
                Pill {
                    site,
                    label,
                    on: now.variant == variant,
                    on_press: EventHandler::new(move |_| settings.set(IconSettings::of(variant))),
                }
                .into_element()
            }),
        );

        rect()
            .width(Size::fill())
            .spacing(10.0)
            .margin(Gaps::new(8.0, 0.0, 0.0, 0.0))
            .child(css_text(
                "One filled, rounded icon at every size, five ways. The glass is ours, bent through the glyph's own outline.",
                TextLook::new(14.0, 400, site.muted),
            ))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .child(icon_pills)
                    .child(variant_pills),
            )
            .child(SettingsGrid { site, settings })
            .children(
                [Backdrop::WhitePage, Backdrop::DarkPage, Backdrop::Ventura, Backdrop::Sky]
                    .into_iter()
                    .map(|backdrop| {
                        Block {
                            site,
                            backdrop,
                            icon: chosen,
                            settings: now,
                        }
                        .into_element()
                    }),
            )
    }
}

/// Three columns of a label, its value, and a slider.
#[derive(Clone, PartialEq)]
struct SettingsGrid {
    site: Site,
    settings: State<IconSettings>,
}

impl Component for SettingsGrid {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let settings = self.settings;
        let now = *settings.read();
        let column = (COLUMN - 2.0 * 28.0) / 3.0;
        let cell = |index: usize| {
            let setting = &SETTINGS[index];
            let value = (setting.get)(&now);
            let set = setting.set;
            let mut settings = settings;
            rect()
                .width(Size::px(column))
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::SpaceBetween)
                        .child(css_text(setting.label, TextLook::new(13.0, 500, site.fg)))
                        .child(css_text(
                            format!("{value:.*}", setting.places),
                            TextLook {
                                features: vec!["tnum"],
                                ..TextLook::new(13.0, 400, site.muted)
                            },
                        )),
                )
                .child(
                    GlassSlider::new(value)
                        .range(setting.min, setting.max)
                        .step(setting.step)
                        .on_change(move |next: f32| set(&mut settings.write(), next))
                        .key(setting.label),
                )
                .into_element()
        };
        let row = |from: usize| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .spacing(28.0)
                .children((from..from + 3).map(cell))
        };
        rect()
            .width(Size::fill())
            .spacing(6.0)
            .child(row(0))
            .child(row(3))
            .child(row(6))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Backdrop {
    WhitePage,
    DarkPage,
    Ventura,
    Sky,
}

impl Backdrop {
    fn title(self) -> &'static str {
        match self {
            Backdrop::WhitePage => "Over a white page",
            Backdrop::DarkPage => "Over a dark page",
            Backdrop::Ventura => "Over Ventura",
            Backdrop::Sky => "Over Sky (busy)",
        }
    }

    fn tokens(self) -> GlassTokens {
        match self {
            Backdrop::WhitePage => GlassTokens::LIGHT,
            _ => GlassTokens::DARK,
        }
    }

    fn picture(self, width: f32, height: f32) -> Option<Rc<GlassPicture>> {
        match self {
            Backdrop::WhitePage => page_picture(PAGE_LIGHT, width, height),
            Backdrop::DarkPage => page_picture(PAGE_DARK, width, height),
            Backdrop::Ventura => picture("ventura", include_bytes!("../../assets/liquid_glass/ventura.webp")),
            Backdrop::Sky => picture("sky", include_bytes!("../../assets/liquid_glass/sky.webp")),
        }
    }
}

thread_local! {
    static PAGES: RefCell<HashMap<(bool, u32, u32), Rc<GlassPicture>>> = RefCell::new(HashMap::new());
}

/// A web page drawn as a picture, twice the stage's size: a bar, a heading, and paragraphs of text under every icon.
fn page_picture(page: Page, width: f32, height: f32) -> Option<Rc<GlassPicture>> {
    let light = page == PAGE_LIGHT;
    let key = (light, width.round() as u32, height.round() as u32);
    if let Some(found) = PAGES.with(|pages| pages.borrow().get(&key).cloned()) {
        return Some(found);
    }
    let (w, h) = ((width * 2.0).round() as i32, (height * 2.0).round() as i32);
    let mut surface = skia_safe::surfaces::raster_n32_premul((w, h))?;
    let canvas = surface.canvas();
    canvas.clear(page.bg.sk());
    let typeface = FontMgr::new().new_from_data(skia_safe::Data::new_copy(GEIST), None)?;
    let mut text = Paint::default();
    text.set_anti_alias(true);
    text.set_color(page.fg.sk());
    let mut muted = text.clone();
    muted.set_color(page.muted.sk());
    let mut link = text.clone();
    link.set_color(if light {
        rgb(0.0, 102.0, 204.0).sk()
    } else {
        rgb(110.0, 170.0, 255.0).sk()
    });

    // The site's bar.
    let mut bar = Paint::default();
    bar.set_color(page.fg.with_alpha(0.06).sk());
    canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, w as f32, 88.0), &bar);
    let mut heading = Font::from_typeface(typeface.clone(), 30.0);
    heading.set_embolden(true);
    canvas.draw_str("Zendia Journal", (48.0, 56.0), &heading, &text);
    let nav = Font::from_typeface(typeface.clone(), 26.0);
    let mut x = w as f32 - 620.0;
    for item in ["Articles", "Topics", "About", "Subscribe"] {
        canvas.draw_str(item, (x, 56.0), &nav, &link);
        x += nav.measure_str(item, None).0 + 48.0;
    }

    let mut title = Font::from_typeface(typeface.clone(), 60.0);
    title.set_embolden(true);
    canvas.draw_str(
        "Glass is only as good as what's behind it",
        (48.0, 190.0),
        &title,
        &text,
    );
    canvas.draw_str(
        "A demo page, under every icon in the test",
        (48.0, 240.0),
        &Font::from_typeface(typeface.clone(), 26.0),
        &muted,
    );

    // A picture in the article, on the right.
    let figure = SkRect::from_xywh(w as f32 * 0.62, 290.0, w as f32 * 0.34, 300.0);
    let mut fill = Paint::default();
    fill.set_anti_alias(true);
    let stops = [rgb(255.0, 149.0, 0.0), rgb(175.0, 82.0, 222.0), rgb(0.0, 122.0, 255.0)].map(|colour| {
        let [r, g, b, a] = colour.unit();
        skia_safe::Color4f::new(r, g, b, a)
    });
    fill.set_shader(crate::ui::liquid_glass::skia::linear(
        (figure.left, figure.top),
        (figure.right, figure.bottom),
        &stops,
        &[0.0, 0.5, 1.0],
    ));
    canvas.draw_round_rect(figure, 24.0, 24.0, &fill);

    // Paragraphs, wrapped to the column beside the picture and then under it.
    let body = Font::from_typeface(typeface, 30.0);
    let mut y = 320.0;
    let line = 50.0;
    let mut paragraph = 0;
    while y < h as f32 + line {
        let words = ARTICLE[paragraph % ARTICLE.len()].split_whitespace();
        let right = if y < figure.bottom + 30.0 {
            figure.left - 40.0
        } else {
            w as f32 - 48.0
        };
        let mut current = String::new();
        for word in words {
            let next = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if 48.0 + body.measure_str(&next, None).0 > right && !current.is_empty() {
                canvas.draw_str(&current, (48.0, y), &body, &text);
                y += line;
                current = word.to_string();
            } else {
                current = next;
            }
        }
        if !current.is_empty() {
            canvas.draw_str(&current, (48.0, y), &body, &text);
            y += line;
        }
        y += 24.0;
        paragraph += 1;
    }

    let made = Rc::new(GlassPicture::from_image(&surface.image_snapshot())?);
    PAGES.with(|pages| pages.borrow_mut().insert(key, made.clone()));
    Some(made)
}

/// A backdrop's title and its column heads, then the stage, its sizes down the side.
#[derive(Clone, PartialEq)]
struct Block {
    site: Site,
    backdrop: Backdrop,
    icon: TestIcon,
    settings: IconSettings,
}

impl Component for Block {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let column = (COLUMN - LABELS) / TREATMENTS.len() as f32;
        let heads = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .child(rect().width(Size::px(LABELS)))
            .children(TREATMENTS.iter().map(|treatment| {
                rect()
                    .width(Size::px(column))
                    .cross_align(Alignment::Center)
                    .child(css_text(*treatment, TextLook::new(12.0, 500, site.muted)))
                    .into_element()
            }));
        let labels = rect()
            .width(Size::px(LABELS))
            .padding(Gaps::new(12.0, 0.0, 12.0, 0.0))
            .children(SIZES.iter().map(|size| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(row_height(*size)))
                    .main_align(Alignment::Center)
                    .child(css_text(
                        format!("{size:.0}px"),
                        TextLook {
                            features: vec!["tnum"],
                            ..TextLook::new(12.0, 500, site.muted)
                        },
                    ))
                    .into_element()
            }));
        rect()
            .width(Size::fill())
            .margin(Gaps::new(18.0, 0.0, 0.0, 0.0))
            .spacing(6.0)
            .child(css_text(self.backdrop.title(), TextLook::new(15.0, 600, site.fg)))
            .child(heads)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .child(labels)
                    .child(IconStage {
                        site,
                        backdrop: self.backdrop,
                        icon: self.icon,
                        settings: self.settings,
                    }),
            )
    }
}

/// The backdrop, and the icon at each size, each of the five ways.
#[derive(Clone, PartialEq)]
struct IconStage {
    site: Site,
    backdrop: Backdrop,
    icon: TestIcon,
    settings: IconSettings,
}

impl Component for IconStage {
    fn render(&self) -> impl IntoElement {
        let width = COLUMN - LABELS;
        let height = stage_height();
        let tokens = self.backdrop.tokens();
        use_provide_glass_tokens(tokens);
        let backdrop = use_hook(GlassBackdrop::new);
        backdrop.set_picture(self.backdrop.picture(width, height));
        use_provide_glass_backdrop(backdrop.clone());
        let column = width / TREATMENTS.len() as f32;
        let (icon, settings) = (self.icon, self.settings);

        let rows = SIZES.iter().map(move |size| {
            let size = *size;
            let cell = |content: Element| {
                rect()
                    .width(Size::px(column))
                    .height(Size::fill())
                    .center()
                    .child(content)
                    .into_element()
            };
            rect()
                .width(Size::fill())
                .height(Size::px(row_height(size)))
                .direction(Direction::Horizontal)
                .child(cell(
                    Glyph {
                        icon,
                        size,
                        duotone: None,
                    }
                    .into_element(),
                ))
                .child(cell(
                    Glyph {
                        icon,
                        size,
                        duotone: Some(settings.duotone),
                    }
                    .into_element(),
                ))
                .child(cell(
                    Glass::new()
                        .size(button(size), button(size))
                        .corners(Corners::Capsule)
                        .variant(settings.variant)
                        .tune(settings.tune())
                        .interactive(true)
                        .child(rect().width(Size::fill()).height(Size::fill()).center().child(Glyph {
                            icon,
                            size,
                            duotone: None,
                        }))
                        .into_element(),
                ))
                .child(cell(
                    GlassGlyph {
                        icon,
                        size,
                        settings,
                        pane: false,
                    }
                    .into_element(),
                ))
                .child(cell(
                    GlassGlyph {
                        icon,
                        size,
                        settings,
                        pane: true,
                    }
                    .into_element(),
                ))
                .into_element()
        });

        rect()
            .width(Size::px(width))
            .height(Size::px(height))
            .overflow(Overflow::Clip)
            .corner_radius(CornerRadius::new_all(12.0))
            .background(self.site.subtle.color())
            .child(
                rect()
                    .position(Position::new_absolute())
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .child(backdrop_picture(&backdrop)),
            )
            .child(
                rect()
                    .layer(Layer::Relative(GLASS_OVER_BACKDROP))
                    .width(Size::fill())
                    .height(Size::fill())
                    .padding(Gaps::new(12.0, 0.0, 12.0, 0.0))
                    .children(rows),
            )
    }
}

/// A solid or duotone glyph, in the colour of what it stands on (the page's text, or the glass's own on glass).
#[derive(Clone, PartialEq)]
struct Glyph {
    icon: TestIcon,
    size: f32,
    duotone: Option<f32>,
}

impl Component for Glyph {
    fn render(&self) -> impl IntoElement {
        let colour = use_glass_tokens().foreground;
        let (icon, size, duotone) = (self.icon, self.size, self.duotone);
        let callback = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let count = canvas.save();
                canvas.scale((size / 24.0, size / 24.0));
                match duotone {
                    None => paint_mono(canvas, icon, colour.sk()),
                    Some(secondary) => paint_duotone(canvas, icon, colour, Some(secondary)),
                }
                canvas.restore_to_count(count);
            }
        });
        rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .background(Fill::Callback(callback))
    }
}

/// A glyph made of glass, or a duotone glyph whose back is glass and whose front is solid.
#[derive(Clone, PartialEq)]
struct GlassGlyph {
    icon: TestIcon,
    size: f32,
    settings: IconSettings,
    pane: bool,
}

impl Component for GlassGlyph {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let appearance = use_glass_appearance();
        let backdrop = try_use_glass_backdrop();
        let material = self.settings.material(&tokens, &appearance);
        let rim = material.rim_shine;
        let front = tokens.foreground;
        let (icon, size, pane) = (self.icon, self.size, self.pane);
        let callback = RenderCallback::new(move |ctx| {
            let scale_factor = ctx.scale_factor;
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let grid = size / 24.0;
                if pane {
                    let key = format!("icon-test-{icon:?}-back-{size}");
                    let draw = move |canvas: &Canvas| {
                        canvas.scale((grid, grid));
                        paint_back(canvas, icon);
                    };
                    paint_shaped_glass(
                        canvas,
                        scale_factor,
                        &key,
                        (size, size),
                        &draw,
                        &material,
                        backdrop.as_ref(),
                        rim,
                    );
                    let count = canvas.save();
                    canvas.scale((grid, grid));
                    paint_duotone(canvas, icon, front, None);
                    canvas.restore_to_count(count);
                } else {
                    let key = format!("icon-test-{icon:?}-mono-{size}");
                    let draw = move |canvas: &Canvas| {
                        canvas.scale((grid, grid));
                        paint_mono(canvas, icon, SkColor::WHITE);
                    };
                    paint_shaped_glass(
                        canvas,
                        scale_factor,
                        &key,
                        (size, size),
                        &draw,
                        &material,
                        backdrop.as_ref(),
                        rim,
                    );
                }
            }
        });
        rect()
            .width(Size::px(size))
            .height(Size::px(size))
            .background(Fill::Callback(callback))
    }
}
