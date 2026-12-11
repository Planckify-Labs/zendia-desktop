/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass gallery section: glisse's Glass page (https://glisse.kelvinzhang.ca), rebuilt with Zendia's port.
//!
//! Its examples stand in preview frames over glisse's own backdrops (Apple's desktop pictures, cut to 16:10), which a
//! row of swatches switches between: the tab bar over Ventura, and a lens to drag about, its make set by six sliders.
//! Code tabs are left out.
//!
//! Every state starts with the glass's appearance settings (transparency, Reduce Transparency, Increase Contrast,
//! Reduce Motion, adaptivity, window focus), kept across states; the states "In a browser", "Motion" and "Shapes" show
//! the practical rules (LiquidGlassResearch.md) at work, and "Physics" how glass moves (LiquidGlassMotion.md).

use std::cell::Cell;
use std::rc::Rc;

use crate::ui::liquid_glass::appearance::{GlassAppearance, use_provide_glass_appearance};
use crate::ui::liquid_glass::corners::{ContainerCorner, Corners, control_radius, use_provide_glass_corners};
use crate::ui::liquid_glass::glass::{Glass, GlassTune};
use crate::ui::liquid_glass::group::{GlassGroup, GroupShape};
use crate::ui::liquid_glass::picture::GLASS_OVER_BACKDROP;
use crate::ui::liquid_glass::picture::{
    GlassBackdrop, GlassPicture, backdrop_picture, picture, use_provide_glass_backdrop,
};
use crate::ui::liquid_glass::scroll_edge::{ScrollEdge, ScrollEdgeSide, ScrollEdgeStyle};
use crate::ui::liquid_glass::spring::{Transition, use_transition};
use crate::ui::liquid_glass::tab_bar::{GlassTabBar, TabItem};
use crate::ui::liquid_glass::tokens::{GlassScheme, GlassTokens, Rgba, rgb, rgba, use_provide_glass_tokens};
use crate::ui::liquid_glass::{Emphasis, GlassIcon, GlassText, IconSize};
use crate::ui::liquid_glass::{GEIST_FAMILY, GlassSlider, GlassVariant, TextLook, css_text};
use crate::ui::theme::{ResolvedScheme, use_theme};
use freya::prelude::*;

mod icon_test;
mod ink;
mod physics;

#[derive(Clone, PartialEq)]
pub struct LiquidGlassSection {
    pub state_id: String,
}

/// glisse's backdrops: Apple's dark desktop pictures, cut to 16:10, with their average colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scene {
    Ventura,
    Sonoma,
    Ipad,
    Sky,
    Plain,
}

const SCENES: [Scene; 5] = [Scene::Ventura, Scene::Sonoma, Scene::Ipad, Scene::Sky, Scene::Plain];

impl Scene {
    fn title(self) -> &'static str {
        match self {
            Scene::Ventura => "Ventura",
            Scene::Sonoma => "Sonoma",
            Scene::Ipad => "iPadOS 26",
            Scene::Sky => "Sky",
            Scene::Plain => "Plain",
        }
    }

    fn picture(self) -> Option<Rc<GlassPicture>> {
        match self {
            Scene::Ventura => picture("ventura", include_bytes!("../assets/liquid_glass/ventura.webp")),
            Scene::Sonoma => picture("sonoma", include_bytes!("../assets/liquid_glass/sonoma.webp")),
            Scene::Ipad => picture("ipad", include_bytes!("../assets/liquid_glass/ipad.webp")),
            Scene::Sky => picture("sky", include_bytes!("../assets/liquid_glass/sky.webp")),
            Scene::Plain => None,
        }
    }
}

/// The site's own colours (site.css), light and dark.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Site {
    dark: bool,
    bg: Rgba,
    fg: Rgba,
    muted: Rgba,
    line: Rgba,
    subtle: Rgba,
}

impl Site {
    fn of(dark: bool) -> Self {
        if dark {
            Self {
                dark,
                bg: rgb(0x0a as f32, 0x0a as f32, 0x0a as f32),
                fg: rgb(0xfa as f32, 0xfa as f32, 0xfa as f32),
                muted: rgb(0xa1 as f32, 0xa1 as f32, 0xa6 as f32),
                line: rgb(0x23 as f32, 0x23 as f32, 0x26 as f32),
                subtle: rgb(0x14 as f32, 0x14 as f32, 0x16 as f32),
            }
        } else {
            Self {
                dark,
                bg: rgb(255.0, 255.0, 255.0),
                fg: rgb(0x0a as f32, 0x0a as f32, 0x0a as f32),
                muted: rgb(0x6b as f32, 0x6b as f32, 0x70 as f32),
                line: rgb(0xe7 as f32, 0xe7 as f32, 0xea as f32),
                subtle: rgb(0xf6 as f32, 0xf6 as f32, 0xf7 as f32),
            }
        }
    }

    fn scheme(self) -> GlassScheme {
        if self.dark {
            GlassScheme::Dark
        } else {
            GlassScheme::Light
        }
    }
}

/// The lens's make: its size, and five of Glass's settings (pages.tsx `LENS`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensSettings {
    pub size: f32,
    pub depth: f32,
    pub bend: f32,
    pub dispersion: f32,
    pub zoom: f32,
    pub blur: f32,
}

impl Default for LensSettings {
    fn default() -> Self {
        Self {
            size: 150.0,
            depth: 0.55,
            bend: 1.7,
            dispersion: 1.4,
            zoom: 1.29,
            blur: 0.0,
        }
    }
}

struct Setting {
    label: &'static str,
    min: f32,
    max: f32,
    step: f32,
    places: usize,
    get: fn(&LensSettings) -> f32,
    set: fn(&mut LensSettings, f32),
}

const LENS: [Setting; 6] = [
    Setting {
        label: "Size",
        min: 80.0,
        max: 240.0,
        step: 2.0,
        places: 0,
        get: |s| s.size,
        set: |s, v| s.size = v,
    },
    Setting {
        label: "Depth",
        min: 0.05,
        max: 1.0,
        step: 0.01,
        places: 2,
        get: |s| s.depth,
        set: |s, v| s.depth = v,
    },
    Setting {
        label: "Bend",
        min: -1.0,
        max: 3.0,
        step: 0.05,
        places: 2,
        get: |s| s.bend,
        set: |s, v| s.bend = v,
    },
    Setting {
        label: "Dispersion",
        min: 0.0,
        max: 3.0,
        step: 0.05,
        places: 2,
        get: |s| s.dispersion,
        set: |s, v| s.dispersion = v,
    },
    Setting {
        label: "Zoom",
        min: 1.0,
        max: 2.0,
        step: 0.01,
        places: 2,
        get: |s| s.zoom,
        set: |s, v| s.zoom = v,
    },
    Setting {
        label: "Frost",
        min: 0.0,
        max: 12.0,
        step: 0.5,
        places: 1,
        get: |s| s.blur,
        set: |s, v| s.blur = v,
    },
];

/// The page's text column: glisse's `.site-page` is 824px wide with 32px either side.
const COLUMN: f32 = 760.0;

thread_local! {
    /// The appearance settings, kept while the gallery switches states (each state mounts the section afresh).
    static APPEARANCE: Cell<Option<GlassAppearance>> = const { Cell::new(None) };
    /// What the desktop said about contrast and motion, once asked.
    static DESKTOP: Cell<Option<(bool, bool)>> = const { Cell::new(None) };
}

impl Component for LiquidGlassSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let site = Site::of(theme.scheme == ResolvedScheme::Dark);
        let lens = use_state(LensSettings::default);
        // Controls on the page itself (the settings' sliders) take the page's colours; each stage provides its own.
        use_provide_glass_tokens(GlassTokens::of(site.scheme()));
        let appearance = use_provide_glass_appearance(|| APPEARANCE.get().unwrap_or_default());
        let mut desktop = use_state(|| DESKTOP.get());
        // The desktop is asked once, off the UI thread; what it says turns its settings on.
        use_hook(move || {
            if DESKTOP.get().is_some() {
                return;
            }
            let mut appearance = appearance;
            spawn(async move {
                let read = thread(GlassAppearance::from_desktop).await;
                DESKTOP.set(Some((read.increase_contrast, read.reduce_motion)));
                desktop.set(Some((read.increase_contrast, read.reduce_motion)));
                let mut now = appearance.write();
                now.increase_contrast |= read.increase_contrast;
                now.reduce_motion |= read.reduce_motion;
            });
        });
        APPEARANCE.set(Some(*appearance.read()));
        let panel = AppearancePanel {
            site,
            appearance,
            desktop: *desktop.read(),
        };

        let body: Element = match self.state_id.as_str() {
            // A browser's chrome over a page: where glass goes, and how it stays legible.
            "browser" => BrowserDemo { site }.into_element(),
            // One icon at every size: solid, duotone, on a glass button, made of glass, and with a glass back.
            "icons" => icon_test::IconTest { site }.into_element(),
            // Glass that comes and goes, merges and spreads its light.
            "motion" => rect()
                .width(Size::fill())
                .child(Preview {
                    site,
                    scene: Scene::Sonoma,
                    offered: SCENES.to_vec(),
                    height: 300.0,
                    content: Demo::Materialize,
                })
                .child(Preview {
                    site,
                    scene: Scene::Ventura,
                    offered: SCENES.to_vec(),
                    height: 260.0,
                    content: Demo::Merge,
                })
                .into_element(),
            // How glass moves: springs, gesture physics, morphing, a sheet.
            "physics" => physics::Physics { site }.into_element(),
            // Text and icons on the window's glass, before and after the ink system, for every theme swatch.
            "ink" => ink::InkDemo { site }.into_element(),
            // Fixed, capsule and concentric corners.
            "shapes" => ShapesDemo { site }.into_element(),
            // The Tab Bar page.
            "tab-bar" => Preview {
                site,
                scene: Scene::Ventura,
                offered: vec![Scene::Ventura, Scene::Plain],
                height: 320.0,
                content: Demo::TabBar,
            }
            .into_element(),
            // The Introduction's lens and its settings.
            "lens" => rect()
                .width(Size::fill())
                .child(LensSettingsGrid { site, lens })
                .child(Preview {
                    site,
                    scene: Scene::Sky,
                    offered: SCENES.to_vec(),
                    height: 420.0,
                    content: Demo::Lens(*lens.read()),
                })
                .into_element(),
            // The Glass page: the glasses, a plain lens, and tints.
            "glass" => rect()
                .width(Size::fill())
                .child(Preview {
                    site,
                    scene: Scene::Sonoma,
                    offered: vec![Scene::Sonoma, Scene::Sky, Scene::Plain],
                    height: 320.0,
                    content: Demo::Glass,
                })
                // "As a lens": the lens and its settings, 360px tall here.
                .child(LensSettingsGrid { site, lens })
                .child(Preview {
                    site,
                    scene: Scene::Sky,
                    offered: SCENES.to_vec(),
                    height: 360.0,
                    content: Demo::Lens(*lens.read()),
                })
                .child(Preview {
                    site,
                    scene: Scene::Sonoma,
                    offered: vec![Scene::Ventura, Scene::Sonoma, Scene::Plain],
                    height: 320.0,
                    content: Demo::Tints,
                })
                .into_element(),
            // The Slider page.
            "slider" => Preview {
                site,
                scene: Scene::Ventura,
                offered: SCENES.to_vec(),
                height: 320.0,
                content: Demo::Slider,
            }
            .into_element(),
            // The Introduction: the tab bar over Ventura, and the lens with its settings.
            _ => rect()
                .width(Size::fill())
                .child(Preview {
                    site,
                    scene: Scene::Ventura,
                    offered: vec![Scene::Ventura, Scene::Plain],
                    height: 300.0,
                    content: Demo::TabBar,
                })
                .child(LensSettingsGrid { site, lens })
                .child(Preview {
                    site,
                    scene: Scene::Sky,
                    offered: SCENES.to_vec(),
                    height: 420.0,
                    content: Demo::Lens(*lens.read()),
                })
                .into_element(),
        };

        ScrollView::new().width(Size::fill()).height(Size::fill()).child(
            rect()
                .width(Size::fill())
                .background(site.bg.color())
                .color(site.fg.color())
                .font_family(GEIST_FAMILY)
                .font_size(15.0)
                .main_align(Alignment::Start)
                .cross_align(Alignment::Center)
                .padding(Gaps::new(24.0, 32.0, 80.0, 32.0))
                .child(rect().width(Size::px(COLUMN)).child(panel).child(body)),
        )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.state_id)
    }
}

/// What a preview shows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Demo {
    TabBar,
    Lens(LensSettings),
    Glass,
    Tints,
    Slider,
    Materialize,
    Merge,
    Shapes,
    Density,
    SpringLab,
    MorphMenu,
    Badges,
    Sheet,
}

/// A live example over a backdrop, as glisse's `Preview`: a bar with the backdrop's swatches over a stage.
#[derive(Clone, PartialEq)]
struct Preview {
    site: Site,
    scene: Scene,
    offered: Vec<Scene>,
    height: f32,
    content: Demo,
}

impl Component for Preview {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let first = self.scene;
        let mut scene = use_state(move || first);
        let shown = *scene.read();

        let swatches = rect()
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .padding(Gaps::new(0.0, 6.0, 0.0, 0.0))
            .children(self.offered.iter().map(|&each| {
                Swatch {
                    site,
                    scene: each,
                    selected: each == shown,
                    on_press: EventHandler::new(move |_| scene.set(each)),
                }
                .into_element()
            }));

        // `.preview`: a 1px border outside its content, 14px corners, 16px above and 24px below.
        rect()
            .width(Size::fill())
            .margin(Gaps::new(16.0, 0.0, 24.0, 0.0))
            .padding(Gaps::new_all(1.0))
            .corner_radius(CornerRadius::new_all(14.0))
            .overflow(Overflow::Clip)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(site.line.color()),
            )
            .child(
                rect()
                    .width(Size::fill())
                    // 44px with its 1px bottom border (the site sizes boxes border-box).
                    .height(Size::px(43.0))
                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::End)
                    .cross_align(Alignment::Center)
                    .child(swatches),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(1.0))
                    .background(site.line.color()),
            )
            .child(Stage {
                site,
                scene: shown,
                height: self.height,
                content: self.content,
            })
    }
}

/// A swatch for a backdrop: its picture in a 16px circle, ringed when it's the one shown.
#[derive(Clone, PartialEq)]
struct Swatch {
    site: Site,
    scene: Scene,
    selected: bool,
    on_press: EventHandler<()>,
}

impl Component for Swatch {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let picture = self.scene.picture();
        let thumb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let mut paint = freya::engine::prelude::Paint::default();
                paint.set_anti_alias(true);
                match &picture {
                    Some(picture) => {
                        let placed = picture.cover(ctx.size.width, ctx.size.height);
                        let sampling = freya::engine::prelude::SamplingOptions::new(
                            freya::engine::prelude::FilterMode::Linear,
                            freya::engine::prelude::MipmapMode::Linear,
                        );
                        canvas.draw_image_rect_with_sampling_options(&picture.image, None, placed, sampling, &paint);
                    }
                    None => {
                        paint.set_color(site.subtle.sk());
                        canvas.draw_paint(&paint);
                    }
                }
            }
        });
        let on_press = self.on_press.clone();
        rect()
            .width(Size::px(16.0))
            .height(Size::px(16.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(Fill::Callback(thumb))
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(site.line.color()),
            )
            .on_press(move |_| on_press.call(()))
            .maybe_child(self.selected.then(|| {
                rect()
                    .position(Position::new_absolute().left(-4.0).top(-4.0))
                    .width(Size::px(24.0))
                    .height(Size::px(24.0))
                    .corner_radius(CornerRadius::new_all(12.0))
                    .border(
                        Border::new()
                            .width(2.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(site.fg.color()),
                    )
            }))
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.scene.title())
    }
}

/// `.preview-stage`: the backdrop, and the example centred over it. Over a picture the stage is dark, as glisse's
/// is (`data-theme="dark"`); plain, it takes the page's theme.
#[derive(Clone, PartialEq)]
struct Stage {
    site: Site,
    scene: Scene,
    height: f32,
    content: Demo,
}

impl Component for Stage {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let picture = self.scene.picture();
        let scheme = if picture.is_some() {
            GlassScheme::Dark
        } else {
            site.scheme()
        };
        let tokens = GlassTokens::of(scheme);
        use_provide_glass_tokens(tokens);
        let backdrop = use_hook(GlassBackdrop::new);
        backdrop.set_picture(picture.clone());
        use_provide_glass_backdrop(backdrop.clone());
        let mut size = use_state(|| (0.0f32, 0.0f32));

        let back: Element = if picture.is_some() {
            backdrop_picture(&backdrop).into_element()
        } else {
            plain_backdrop(site).into_element()
        };

        let (width, height) = *size.read();
        let content: Element = match self.content {
            Demo::TabBar => centred(TabBarDemo.into_element()),
            Demo::Lens(settings) => LensDemo {
                settings,
                stage: (width, height),
            }
            .into_element(),
            Demo::Glass => centred(GlassDemo.into_element()),
            Demo::Tints => centred(TintsDemo.into_element()),
            Demo::Slider => centred(SliderDemo.into_element()),
            Demo::Materialize => centred(MaterializeDemo.into_element()),
            Demo::Merge => centred(MergeDemo.into_element()),
            Demo::Shapes => centred(ShapesRow.into_element()),
            Demo::Density => centred(DensityRow.into_element()),
            Demo::SpringLab => centred(physics::SpringLab.into_element()),
            Demo::MorphMenu => centred(physics::MorphMenu.into_element()),
            Demo::Badges => centred(physics::Badges.into_element()),
            Demo::Sheet => physics::SheetDemo.into_element(),
        };

        rect()
            .width(Size::fill())
            .height(Size::px(self.height))
            .overflow(Overflow::Clip)
            .background(site.subtle.color())
            .color(tokens.foreground.color())
            .on_sized(move |event: Event<SizedEventData>| {
                let next = (event.area.width(), event.area.height());
                if *size.peek() != next {
                    size.set(next);
                }
            })
            .child(
                rect()
                    .position(Position::new_absolute())
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .child(back),
            )
            .child(content)
    }
}

fn centred(content: Element) -> Element {
    rect()
        .layer(Layer::Relative(GLASS_OVER_BACKDROP))
        .width(Size::fill())
        .height(Size::fill())
        .center()
        .padding(Gaps::new_all(24.0))
        .child(content)
        .into_element()
}

/// `.backdrop-plain`: a dot of the page's colour at 12% every 16px.
fn plain_backdrop(site: Site) -> freya::prelude::Rect {
    let dot = site.fg.with_alpha(0.12);
    let callback = RenderCallback::new(move |ctx| {
        if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
            let mut paint = freya::engine::prelude::Paint::default();
            paint.set_anti_alias(true);
            paint.set_color(dot.sk());
            let (width, height) = (ctx.size.width, ctx.size.height);
            let mut y = 8.0;
            while y < height + 16.0 {
                let mut x = 8.0;
                while x < width + 16.0 {
                    canvas.draw_circle((x, y), 1.0, &paint);
                    x += 16.0;
                }
                y += 16.0;
            }
        }
    });
    rect()
        .width(Size::percent(100.0))
        .height(Size::percent(100.0))
        .background(Fill::Callback(callback))
}

/// examples/tab-bar.tsx: Home, Search and Library.
#[derive(Clone, PartialEq)]
struct TabBarDemo;

impl Component for TabBarDemo {
    fn render(&self) -> impl IntoElement {
        let mut tab = use_state(|| "home".to_string());
        let items = vec![
            TabItem::new("home", "Home", "home"),
            TabItem::new("search", "Search", "search"),
            TabItem::new("library", "Library", "library"),
        ];
        GlassTabBar::new(items, Some(tab.read().clone())).on_change(move |value: String| tab.set(value))
    }
}

/// A card of glass with a title and an optional note (examples/glass.tsx, glass-tint.tsx): 24px corners, 16px by
/// 18px of padding, the title in bold and the note smaller and fainter.
///
/// Untinted, the text takes the glass's own colour, so it flips with the glass; on tinted glass it's `on_tint`.
fn card(
    variant: GlassVariant,
    tint: Option<Rgba>,
    width: f32,
    on_tint: Rgba,
    title: &str,
    note: Option<&str>,
) -> Glass {
    let mut glass = Glass::new()
        .width(Size::px(width))
        .corner_radius(24.0)
        .variant(variant)
        .interactive(true)
        .padding(Gaps::new(16.0, 18.0, 16.0, 18.0));
    glass = match tint {
        Some(tint) => glass
            .tint(tint)
            .child(css_text(title, TextLook::new(15.0, 700, on_tint))),
        None => glass.child(GlassText::new(title, 15.0).weight(700)),
    };
    if let Some(note) = note {
        let line: Element = match tint {
            Some(_) => css_text(note, TextLook::new(12.0, 400, on_tint.fade(0.7))).into_element(),
            None => GlassText::new(note, 12.0)
                .weight(500)
                .emphasis(Emphasis::Secondary)
                .into_element(),
        };
        glass = glass.child(rect().margin(Gaps::new(2.0, 0.0, 0.0, 0.0)).child(line));
    }
    glass
}

/// examples/glass.tsx: the two glasses, and the one controls are made of, each pressable.
#[derive(Clone, PartialEq)]
struct GlassDemo;

impl Component for GlassDemo {
    fn render(&self) -> impl IntoElement {
        let colour = crate::ui::liquid_glass::use_glass_tokens().foreground;
        rect()
            .direction(Direction::Horizontal)
            .spacing(12.0)
            .child(card(GlassVariant::Regular, None, 132.0, colour, "Regular", Some("Frosted")).key("regular"))
            .child(card(GlassVariant::Clear, None, 132.0, colour, "Clear", Some("See-through")).key("clear"))
            .child(
                card(
                    GlassVariant::Default,
                    None,
                    132.0,
                    colour,
                    "Default",
                    Some("For controls"),
                )
                .key("default"),
            )
    }
}

/// examples/glass-tint.tsx: tinted glass, which takes the colour and still shows what's behind it.
#[derive(Clone, PartialEq)]
struct TintsDemo;

impl Component for TintsDemo {
    fn render(&self) -> impl IntoElement {
        let white = rgb(255.0, 255.0, 255.0);
        let blue = rgb(0.0, 0x88 as f32, 0xff as f32);
        let pink = rgb(0xff as f32, 0x37 as f32, 0x5f as f32);
        rect()
            .direction(Direction::Horizontal)
            .spacing(12.0)
            .child(card(GlassVariant::Regular, Some(blue), 150.0, white, "Regular, blue", None).key("regular-blue"))
            .child(card(GlassVariant::Clear, Some(blue), 150.0, white, "Clear, blue", None).key("clear-blue"))
            .child(card(GlassVariant::Clear, Some(pink), 150.0, white, "Clear, pink", None).key("clear-pink"))
    }
}

/// examples/slider.tsx.
#[derive(Clone, PartialEq)]
struct SliderDemo;

impl Component for SliderDemo {
    fn render(&self) -> impl IntoElement {
        let mut value = use_state(|| 40.0f32);
        rect()
            .width(Size::px(260.0))
            .child(GlassSlider::new(*value.read()).on_change(move |next: f32| value.set(next)))
    }
}

/// `.lens-settings`: three columns of a label, its value, and a slider.
#[derive(Clone, PartialEq)]
struct LensSettingsGrid {
    site: Site,
    lens: State<LensSettings>,
}

impl Component for LensSettingsGrid {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let lens = self.lens;
        let now = *lens.read();
        let column = (COLUMN - 2.0 * 28.0) / 3.0;
        let cell = |index: usize| {
            let setting = &LENS[index];
            let value = (setting.get)(&now);
            let set = setting.set;
            let mut lens = lens;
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
                        .on_change(move |next: f32| set(&mut lens.write(), next))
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
            // `.lens-settings` has 28px above and 16px below, which CSS collapses into the previews' 24px and 16px.
            .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
            .spacing(6.0)
            .child(row(0))
            .child(row(3))
    }
}

/// examples/lens.tsx: Glass set to bend all the way to its middle, to drag about over the picture.
#[derive(Clone, PartialEq)]
struct LensDemo {
    settings: LensSettings,
    stage: (f32, f32),
}

/// How far the lens is lifted, from 0 at rest to 1 held, eased a fifth of the way each frame (`useLift`).
fn use_lift(held: bool) -> f32 {
    let mut lift = use_state(|| 0.0f32);
    let mut running = use_state(|| false);
    // Read by the running task each frame, so letting go while it lifts turns it straight back.
    let mut aim = use_state(|| 0.0f32);
    let target = if held { 1.0 } else { 0.0 };
    if *aim.peek() != target {
        aim.set(target);
    }
    if *lift.peek() != target && !*running.peek() {
        running.set(true);
        let ticker = RenderingTicker::get();
        let platform = Platform::get().current_window();
        spawn(async move {
            loop {
                platform.send(UserEvent::RequestRedraw);
                ticker.tick().await;
                let now = *lift.peek();
                let to = *aim.peek();
                let next = if (to - now).abs() < 0.01 {
                    to
                } else {
                    now + (to - now) * 0.18
                };
                lift.set(next);
                if next == to {
                    break;
                }
            }
            running.set(false);
        });
    }
    *lift.read()
}

/// Where the lens may go: no further than the stage's edge, less room for it to grow while held (lens.tsx `kept`).
fn kept(size: f32, stage: (f32, f32), to: (f32, f32), now: (f32, f32), scale: f32) -> (f32, f32) {
    let spare = 2.0 + 0.04 * size;
    let drawn = size * scale;
    // The lens's box now, centred in the stage and moved by `now`.
    let left = stage.0 / 2.0 - drawn / 2.0 + now.0;
    let top = stage.1 / 2.0 - drawn / 2.0 + now.1;
    let within = |by: f32, least: f32, most: f32| by.max(least.min(most)).min(least.max(most));
    (
        now.0 + within(to.0 - now.0, spare - left, stage.0 - spare - (left + drawn)),
        now.1 + within(to.1 - now.1, spare - top, stage.1 - spare - (top + drawn)),
    )
}

impl Component for LensDemo {
    fn render(&self) -> impl IntoElement {
        let LensSettings {
            size,
            depth,
            bend,
            dispersion,
            zoom,
            blur,
        } = self.settings;
        let stage = self.stage;
        let a11y = use_a11y();
        let focus = use_focus(a11y);
        let mut held = use_state(|| false);
        let mut at = use_state(|| (0.0f32, 0.0f32));
        let mut grab = use_state(|| (0.0f32, 0.0f32));
        let lift = use_lift(*held.read());
        let mut scale: Transition = use_transition(1.0);
        scale.set(if *held.read() { 1.06 } else { 1.0 }, 0.45, [0.3, 1.4, 0.5, 1.0]);
        let shown_scale = scale.value();

        // Made larger at the picture's edge, it moves back onto the picture.
        let mut last_size = use_state(|| size);
        if *last_size.peek() != size {
            last_size.set(size);
            let now = *at.peek();
            at.set(kept(size, stage, now, now, shown_scale));
        }

        let (x, y) = *at.read();
        let tune = GlassTune {
            depth: Some(depth),
            bend: Some(bend),
            dispersion: Some(dispersion),
            zoom: Some(zoom + 0.16 * lift),
            blur: Some(blur),
            gain: Some(1.0),
            saturate: Some(1.0),
            tint: Some(rgba(255.0, 255.0, 255.0, 0.03)),
            rim_shine: Some(if *held.read() { 1.0 } else { 0.8 }),
        };
        let left = stage.0 / 2.0 - size / 2.0 + x;
        let top = stage.1 / 2.0 - size / 2.0 + y;

        // "Lens. Move it with the arrow keys": 10px a press, 40 with Shift.
        let on_key_down = move |event: Event<KeyboardEventData>| {
            let step = if event.modifiers.contains(Modifiers::SHIFT) {
                40.0
            } else {
                10.0
            };
            let by = match &event.key {
                Key::Named(NamedKey::ArrowLeft) => (-step, 0.0),
                Key::Named(NamedKey::ArrowRight) => (step, 0.0),
                Key::Named(NamedKey::ArrowUp) => (0.0, -step),
                Key::Named(NamedKey::ArrowDown) => (0.0, step),
                _ => return,
            };
            event.stop_propagation();
            let now = *at.peek();
            at.set(kept(size, stage, (now.0 + by.0, now.1 + by.1), now, 1.0));
        };
        // `.lens:focus-visible`: a white ring 3px out.
        let ring = (*focus.read() == Focus::Keyboard).then(|| {
            rect()
                .position(Position::new_absolute().left(-5.0).top(-5.0))
                .width(Size::px(size + 10.0))
                .height(Size::px(size + 10.0))
                .corner_radius(CornerRadius::new_all(size / 2.0 + 5.0))
                .border(
                    Border::new()
                        .width(2.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(Color::WHITE),
                )
                .interactive(false)
        });
        rect()
            .a11y_id(a11y)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Image)
            .position(Position::new_absolute().left(left).top(top))
            .layer(Layer::Relative(GLASS_OVER_BACKDROP))
            .width(Size::px(size))
            .height(Size::px(size))
            .on_key_down(on_key_down)
            .on_pointer_down(move |event: Event<PointerEventData>| {
                a11y.request_focus();
                let global = event.global_location();
                let now = *at.peek();
                grab.set((global.x as f32 - now.0, global.y as f32 - now.1));
                held.set(true);
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                if !*held.peek() {
                    return;
                }
                let global = event.global_location();
                let (gx, gy) = *grab.peek();
                let to = (global.x as f32 - gx, global.y as f32 - gy);
                let now = *at.peek();
                at.set(kept(size, stage, to, now, 1.06));
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| {
                if *held.peek() {
                    held.set(false);
                }
            })
            .child(
                Glass::new()
                    .size(size, size)
                    .corner_radius(size / 2.0)
                    .optical(true)
                    .tune(tune)
                    .scale(shown_scale, shown_scale),
            )
            .maybe_child(ring)
    }
}

/// A toggle on the page (not glass: it sits in the content layer): filled when on.
#[derive(Clone, PartialEq)]
struct Pill {
    site: Site,
    label: &'static str,
    on: bool,
    on_press: EventHandler<()>,
}

impl Component for Pill {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let on_press = self.on_press.clone();
        let (fill, text) = if self.on {
            (site.fg, site.bg)
        } else {
            (rgba(0.0, 0.0, 0.0, 0.0), site.fg)
        };
        rect()
            .a11y_role(AccessibilityRole::Button)
            .padding(Gaps::new(4.0, 11.0, 4.0, 11.0))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(fill.color())
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(if self.on { site.fg.color() } else { site.line.color() }),
            )
            .on_press(move |_| on_press.call(()))
            .child(css_text(self.label, TextLook::new(12.0, 500, text)))
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.label)
    }
}

/// The glass's appearance settings, at the top of every state.
#[derive(Clone, PartialEq)]
struct AppearancePanel {
    site: Site,
    appearance: State<GlassAppearance>,
    /// What the desktop said: high contrast, reduced motion.
    desktop: Option<(bool, bool)>,
}

impl Component for AppearancePanel {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let mut appearance = self.appearance;
        let now = *appearance.read();
        let desktop = match self.desktop {
            Some((contrast, motion)) => format!(
                "Desktop: contrast {}, motion {}",
                if contrast { "high" } else { "normal" },
                if motion { "reduced" } else { "full" }
            ),
            None => "Asking the desktop…".to_string(),
        };
        let pill = |label: &'static str, on: bool, flip: fn(&mut GlassAppearance)| {
            Pill {
                site,
                label,
                on,
                on_press: EventHandler::new(move |_| flip(&mut appearance.write())),
            }
            .into_element()
        };
        rect()
            .width(Size::fill())
            .margin(Gaps::new(0.0, 0.0, 8.0, 0.0))
            .padding(Gaps::new(12.0, 16.0, 14.0, 16.0))
            .corner_radius(CornerRadius::new_all(14.0))
            .background(site.subtle.color())
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(site.line.color()),
            )
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::Center)
                    .child(css_text("Appearance", TextLook::new(13.0, 600, site.fg)))
                    .child(css_text(desktop, TextLook::new(12.0, 400, site.muted))),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(12.0)
                    .child(css_text("Transparency", TextLook::new(13.0, 500, site.fg)))
                    .child(css_text("Clear", TextLook::new(12.0, 400, site.muted)))
                    .child(
                        rect().width(Size::px(260.0)).child(
                            GlassSlider::new(now.effective_tinting())
                                .range(0.0, 1.0)
                                .step(0.05)
                                .disabled(now.reduces_transparency())
                                .on_change(move |next: f32| appearance.write().tinting = next)
                                .key("tinting"),
                        ),
                    )
                    .child(css_text("Tinted", TextLook::new(12.0, 400, site.muted)))
                    .child(css_text(
                        format!("{:.2}", now.effective_tinting()),
                        TextLook {
                            features: vec!["tnum"],
                            ..TextLook::new(13.0, 400, site.muted)
                        },
                    ))
                    // Locked while transparency is reduced (Increase Contrast reduces it too, as on macOS): say why.
                    .maybe_child(now.reduces_transparency().then(|| {
                        css_text(
                            if now.increase_contrast {
                                "Locked to Tinted by Increase Contrast"
                            } else {
                                "Locked to Tinted by Reduce Transparency"
                            },
                            TextLook::new(12.0, 500, site.fg),
                        )
                    })),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .spacing(6.0)
                    .child(pill("Adaptive", now.adaptive, |a| a.adaptive = !a.adaptive))
                    .child(pill("Reduce Transparency", now.reduce_transparency, |a| {
                        a.reduce_transparency = !a.reduce_transparency
                    }))
                    .child(pill("Increase Contrast", now.increase_contrast, |a| {
                        a.increase_contrast = !a.increase_contrast
                    }))
                    .child(pill("Reduce Motion", now.reduce_motion, |a| {
                        a.reduce_motion = !a.reduce_motion
                    }))
                    .child(pill("Window focused", now.window_focused, |a| {
                        a.window_focused = !a.window_focused
                    }))
                    .child(
                        rect()
                            .margin(Gaps::new(0.0, 0.0, 0.0, 6.0))
                            .on_press(move |_| {
                                let keep = appearance.peek().window_focused;
                                appearance.set(GlassAppearance {
                                    window_focused: keep,
                                    ..GlassAppearance::default()
                                })
                            })
                            .padding(Gaps::new(4.0, 4.0, 4.0, 4.0))
                            .child(css_text("Reset", TextLook::new(12.0, 500, site.muted))),
                    ),
            )
    }
}

/// A page's colours: its background, text and fainter text.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Page {
    bg: Rgba,
    fg: Rgba,
    muted: Rgba,
    band: Rgba,
    band_fg: Rgba,
}

const PAGE_LIGHT: Page = Page {
    bg: rgb(255.0, 255.0, 255.0),
    fg: rgb(24.0, 24.0, 27.0),
    muted: rgb(90.0, 90.0, 98.0),
    band: rgb(16.0, 16.0, 20.0),
    band_fg: rgb(245.0, 245.0, 247.0),
};

const PAGE_DARK: Page = Page {
    bg: rgb(22.0, 22.0, 26.0),
    fg: rgb(236.0, 236.0, 240.0),
    muted: rgb(160.0, 160.0, 170.0),
    band: rgb(244.0, 244.0, 246.0),
    band_fg: rgb(24.0, 24.0, 27.0),
};

/// The window's corner radius in the demos: macOS's for a window with a toolbar.
const WINDOW_RADIUS: f32 = 26.0;
/// The toolbar's band: 8px, a 36px bar, 8px.
const BAR: f32 = 52.0;

const ARTICLE: [&str; 6] = [
    "Glass is at its best where something moves behind it: a page scrolling under the toolbar, a video under its \
     controls. Over a still, white page it has nothing to bend, so it has to earn its place by staying out of the way.",
    "Small pieces of glass, like these toolbar buttons, watch what passes beneath them. Scroll the dark band under the \
     toolbar and they turn dark with it, their symbols turning light; scroll back and they turn light again.",
    "Over text, glass frosts a little more and casts a deeper shadow, so its own symbols stay readable over the words \
     beneath. Over a plain page the shadow falls away.",
    "Where the page runs under the bar, the scroll edge effect softens it and lets it dissolve into the background. A \
     hard edge, a uniform band with a hairline, suits a toolbar with pinned headers, as on macOS.",
    "Clear glass is only for media. Over a bright frame it brings its own dimming layer, 35% black, so that what sits \
     on it can stay bold and bright; over a dark frame it needs none.",
    "Reduce Transparency, Increase Contrast and Reduce Motion are followed everywhere, and the transparency slider \
     runs from the clearest glass to fully tinted. Try them from the panel above while you scroll.",
];

/// A browser's chrome over a page: a toolbar of glass, a find bar, media controls of Clear glass, and the scroll edge
/// effect under the bars.
#[derive(Clone, PartialEq)]
struct BrowserDemo {
    site: Site,
}

impl Component for BrowserDemo {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        let mut style = use_state(|| ScrollEdgeStyle::Soft);
        let mut dark = use_state(|| false);
        let mut finding = use_state(|| true);
        let mut bright_frame = use_state(|| true);
        let controller = use_scroll_controller(ScrollConfig::default);
        let page = if *dark.read() { PAGE_DARK } else { PAGE_LIGHT };
        use_provide_glass_tokens(if *dark.read() {
            GlassTokens::DARK
        } else {
            GlassTokens::LIGHT
        });
        use_provide_glass_corners(ContainerCorner {
            radius: WINDOW_RADIUS,
            inset: 8.0,
        });

        let scrolled = controller.position().y.abs();
        let under_top = (scrolled / 24.0).clamp(0.0, 1.0);
        let finding_now = *finding.read();
        let under_bottom = match *controller.bounds.read() {
            Some((content, viewport)) => ((content.height - viewport.height - scrolled) / 24.0).clamp(0.0, 1.0),
            None => 1.0,
        };

        let toggles = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .spacing(6.0)
            .margin(Gaps::new(8.0, 0.0, 10.0, 0.0))
            .child(
                Pill {
                    site,
                    label: "Soft edge",
                    on: *style.read() == ScrollEdgeStyle::Soft,
                    on_press: EventHandler::new(move |_| style.set(ScrollEdgeStyle::Soft)),
                }
                .into_element(),
            )
            .child(
                Pill {
                    site,
                    label: "Hard edge",
                    on: *style.read() == ScrollEdgeStyle::Hard,
                    on_press: EventHandler::new(move |_| style.set(ScrollEdgeStyle::Hard)),
                }
                .into_element(),
            )
            .child(
                Pill {
                    site,
                    label: "Dark page",
                    on: *dark.read(),
                    on_press: EventHandler::new(move |_| {
                        let next = !*dark.peek();
                        dark.set(next)
                    }),
                }
                .into_element(),
            )
            .child(
                Pill {
                    site,
                    label: "Find bar",
                    on: finding_now,
                    on_press: EventHandler::new(move |_| {
                        let next = !*finding.peek();
                        finding.set(next)
                    }),
                }
                .into_element(),
            )
            .child(
                Pill {
                    site,
                    label: "Bright video frame",
                    on: *bright_frame.read(),
                    on_press: EventHandler::new(move |_| {
                        let next = !*bright_frame.peek();
                        bright_frame.set(next)
                    }),
                }
                .into_element(),
            );

        let paragraph = move |text: &'static str| {
            label()
                .width(Size::fill())
                .text(text)
                .font_size(15.0)
                .line_height(1.6)
                .color(page.fg.color())
                .into_element()
        };
        let article = rect()
            .width(Size::fill())
            // At rest nothing is under the toolbar: the page starts below it.
            .padding(Gaps::new(BAR + 16.0, 40.0, 80.0, 40.0))
            .spacing(16.0)
            .color(page.fg.color())
            .child(
                label()
                    .width(Size::fill())
                    .text("Glass is only as good as what's behind it")
                    .font_size(28.0)
                    .font_weight(FontWeight::BOLD)
                    .color(page.fg.color()),
            )
            .child(
                label()
                    .text("A demo page · scroll it under the toolbar")
                    .font_size(13.0)
                    .color(page.muted.color()),
            )
            .child(paragraph(ARTICLE[0]))
            .child(paragraph(ARTICLE[1]))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(28.0, 28.0, 28.0, 28.0))
                    .corner_radius(CornerRadius::new_all(16.0))
                    .background(page.band.color())
                    .spacing(10.0)
                    .child(
                        label()
                            .text("A dark band")
                            .font_size(22.0)
                            .font_weight(FontWeight::BOLD)
                            .color(page.band_fg.color()),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(
                                "Scroll this under the toolbar. The small glass flips to dark, and the scroll edge \
                                 dims instead of whitening.",
                            )
                            .font_size(15.0)
                            .line_height(1.6)
                            .color(page.band_fg.color()),
                    )
                    .child(rect().height(Size::px(90.0))),
            )
            .child(paragraph(ARTICLE[2]))
            .child(paragraph(ARTICLE[3]))
            .child(VideoBlock {
                bright: *bright_frame.read(),
            })
            .child(paragraph(ARTICLE[4]))
            .child(paragraph(ARTICLE[5]))
            .child(paragraph(ARTICLE[0]))
            .child(paragraph(ARTICLE[2]));

        let toolbar = rect()
            .position(Position::new_absolute().left(8.0).top(8.0))
            .layer(Layer::Relative(40))
            .width(Size::func_data(|context| Some(context.parent - 16.0), &"toolbar"))
            .height(Size::px(36.0))
            .direction(Direction::Horizontal)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::Center)
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .spacing(8.0)
                    .child(icon_glass("sidebar", &["sidebar"]))
                    .child(icon_glass("history", &["back", "forward"])),
            )
            .child(
                Glass::new()
                    .size(340.0, 36.0)
                    .corners(Corners::CONCENTRIC)
                    .padding(Gaps::new(0.0, 8.0, 0.0, 14.0))
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::SpaceBetween)
                            .cross_align(Alignment::Center)
                            .child(GlassText::new("glisse.kelvinzhang.ca/glass", 13.0).weight(500))
                            .child(GlassIcon::new("reload").size(IconSize::Regular)),
                    )
                    .key("address"),
            )
            .child(icon_glass("actions", &["share", "more"]));

        let find_bar = finding_now.then(|| {
            rect()
                .position(Position::new_absolute().left((COLUMN - 380.0) / 2.0).bottom(12.0))
                .layer(Layer::Relative(40))
                .child(
                    Glass::new()
                        .size(380.0, 40.0)
                        .padding(Gaps::new(0.0, 6.0, 0.0, 14.0))
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::fill())
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::Center)
                                .spacing(8.0)
                                .child(GlassIcon::new("search").size(IconSize::Regular))
                                .child(
                                    rect()
                                        .width(Size::px(150.0))
                                        .child(GlassText::new("glass", 14.0).weight(500)),
                                )
                                .child(
                                    GlassText::new("3 of 12", 13.0)
                                        .weight(500)
                                        .emphasis(Emphasis::Secondary)
                                        .features(vec!["tnum"]),
                                )
                                .child(icon_button("chevron-up"))
                                .child(icon_button("chevron-down"))
                                .child(icon_button("close")),
                        )
                        .key("find"),
                )
        });

        let window = rect()
            .width(Size::fill())
            .height(Size::px(540.0))
            .corner_radius(CornerRadius::new_all(WINDOW_RADIUS))
            .overflow(Overflow::Clip)
            .background(page.bg.color())
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(site.line.color()),
            )
            .child(
                ScrollView::new_controlled(controller)
                    .width(Size::fill())
                    .height(Size::fill())
                    .child(article),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .layer(Layer::Relative(30))
                    .width(Size::percent(100.0))
                    .height(Size::px(BAR + 28.0))
                    .child(
                        ScrollEdge::new(ScrollEdgeSide::Top, page.bg)
                            .style(*style.read())
                            .band(BAR)
                            .amount(under_top),
                    ),
            )
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).bottom(0.0))
                    .layer(Layer::Relative(30))
                    .width(Size::percent(100.0))
                    .height(Size::px(84.0))
                    .child(
                        ScrollEdge::new(ScrollEdgeSide::Bottom, page.bg)
                            .style(*style.read())
                            .band(64.0)
                            .amount(if finding_now { under_bottom } else { 0.0 }),
                    ),
            )
            .child(toolbar)
            .maybe_child(find_bar);

        rect().width(Size::fill()).child(toggles).child(window)
    }
}

/// A capsule of glass holding symbol buttons: one group of related actions (at most three groups to a bar).
fn icon_glass(key: &'static str, icons: &[&'static str]) -> Element {
    Glass::new()
        .size(
            36.0 * icons.len() as f32 + if icons.len() > 1 { 4.0 } else { 0.0 },
            36.0,
        )
        .corners(Corners::CONCENTRIC)
        .interactive(true)
        .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
        .child(
            rect()
                .width(Size::fill())
                .height(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceAround)
                .cross_align(Alignment::Center)
                .children(icons.iter().map(|path| GlassIcon::new(*path).into_element())),
        )
        .key(key)
        .into_element()
}

/// A symbol button on glass: no glass of its own (never glass on glass), only a fill under the pointer.
fn icon_button(path: &'static str) -> Element {
    IconButton { path }.into_element()
}

#[derive(Clone, PartialEq)]
struct IconButton {
    path: &'static str,
}

impl Component for IconButton {
    fn render(&self) -> impl IntoElement {
        let tokens = crate::ui::liquid_glass::use_glass_tokens();
        let mut hovered = use_state(|| false);
        rect()
            .width(Size::px(30.0))
            .height(Size::px(30.0))
            .center()
            .corner_radius(CornerRadius::new_all(15.0))
            .background(if *hovered.read() {
                tokens.hover.color()
            } else {
                Color::TRANSPARENT
            })
            .on_pointer_over(move |_| hovered.set(true))
            .on_pointer_out(move |_| hovered.set(false))
            .child(GlassIcon::new(self.path).size(IconSize::Regular))
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.path)
    }
}

/// A video in the page, with media controls of Clear glass over it: dimmed under a bright frame, not under a dark one.
#[derive(Clone, PartialEq)]
struct VideoBlock {
    bright: bool,
}

impl Component for VideoBlock {
    fn render(&self) -> impl IntoElement {
        let scene = if self.bright { Scene::Sky } else { Scene::Ventura };
        let backdrop = use_hook(GlassBackdrop::new);
        backdrop.set_picture(scene.picture());
        use_provide_glass_backdrop(backdrop.clone());
        use_provide_glass_tokens(GlassTokens::DARK);
        let mut playing = use_state(|| false);
        let play = if *playing.read() { "pause" } else { "play" };
        rect()
            .width(Size::fill())
            .height(Size::px(300.0))
            .corner_radius(CornerRadius::new_all(16.0))
            .overflow(Overflow::Clip)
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
                    .main_align(Alignment::End)
                    .cross_align(Alignment::Center)
                    .padding(Gaps::new(0.0, 0.0, 18.0, 0.0))
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::Center)
                            .spacing(10.0)
                            .child(
                                Glass::new()
                                    .size(48.0, 48.0)
                                    .variant(GlassVariant::Clear)
                                    .interactive(true)
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .height(Size::fill())
                                            .center()
                                            .on_press(move |_| {
                                                let next = !*playing.peek();
                                                playing.set(next)
                                            })
                                            .child(GlassIcon::new(play)),
                                    )
                                    .key("play"),
                            )
                            .child(
                                Glass::new()
                                    .size(150.0, 40.0)
                                    .variant(GlassVariant::Clear)
                                    .child(
                                        rect().width(Size::fill()).height(Size::fill()).center().child(
                                            GlassText::new("0:42 / 3:15", 14.0).weight(700).features(vec!["tnum"]),
                                        ),
                                    )
                                    .key("time"),
                            ),
                    ),
            )
    }
}

/// Glass that comes and goes: it materializes, bending light in, and dematerializes the same way.
#[derive(Clone, PartialEq)]
struct MaterializeDemo;

impl Component for MaterializeDemo {
    fn render(&self) -> impl IntoElement {
        let mut shown = use_state(|| true);
        let now = *shown.read();
        rect()
            .cross_align(Alignment::Center)
            .spacing(16.0)
            .child(
                Glass::new()
                    .size(96.0, 36.0)
                    .interactive(true)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::fill())
                            .center()
                            .on_press(move |_| shown.set(!now))
                            .child(GlassText::new(if now { "Hide" } else { "Show" }, 14.0)),
                    )
                    .key("toggle"),
            )
            .child(
                Glass::new()
                    .size(300.0, 120.0)
                    .corner_radius(28.0)
                    .variant(GlassVariant::Regular)
                    .shown(now)
                    .padding(Gaps::new(18.0, 20.0, 18.0, 20.0))
                    .child(GlassText::new("Materializes", 17.0).weight(700))
                    .child(
                        GlassText::new("It bends light in and out instead of fading", 13.0)
                            .weight(500)
                            .emphasis(Emphasis::Secondary),
                    )
                    .child(
                        rect()
                            .margin(Gaps::new(14.0, 0.0, 0.0, 0.0))
                            .direction(Direction::Horizontal)
                            .spacing(18.0)
                            .child(GlassIcon::new("home"))
                            .child(GlassIcon::new("search"))
                            .child(GlassIcon::new("library"))
                            .child(GlassIcon::new("bookmark")),
                    )
                    .key("panel"),
            )
    }
}

/// Shapes in one group of glass merge as they come together, and a press lights its neighbours too.
#[derive(Clone, PartialEq)]
struct MergeDemo;

impl Component for MergeDemo {
    fn render(&self) -> impl IntoElement {
        let mut together = use_state(|| false);
        let mut spacing = use_state(|| 20.0f32);
        let mut gather: Transition = use_transition(0.0);
        let aim = if *together.read() { 1.0 } else { 0.0 };
        if gather.target() != aim {
            gather.set(aim, 0.6, [0.3, 1.25, 0.5, 1.0]);
        }
        let t = gather.value();
        let (width, height) = (340.0f32, 56.0f32);
        let icons = ["home", "search", "library", "bookmark"];
        let size = 52.0;
        let gap = 34.0 + (2.0 - 34.0) * t;
        let across = size * 4.0 + gap * 3.0;
        let mut group = GlassGroup::new(width, height).spacing(*spacing.read());
        for (index, icon) in icons.iter().enumerate() {
            let x = (width - across) / 2.0 + index as f32 * (size + gap);
            group = group.shape(
                GroupShape::new(format!("shape-{index}"), x, (height - 44.0) / 2.0, size, 44.0)
                    .content(GlassIcon::new(*icon)),
            );
        }
        let now = *together.read();
        rect().cross_align(Alignment::Center).spacing(18.0).child(group).child(
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .spacing(14.0)
                .child(
                    Glass::new()
                        .size(112.0, 36.0)
                        .interactive(true)
                        .child(
                            rect()
                                .width(Size::fill())
                                .height(Size::fill())
                                .center()
                                .on_press(move |_| together.set(!now))
                                .child(GlassText::new(if now { "Apart" } else { "Together" }, 14.0)),
                        )
                        .key("gather"),
                )
                .child(css_text("Spacing", TextLook::new(13.0, 500, rgb(255.0, 255.0, 255.0))))
                .child(
                    rect().width(Size::px(140.0)).child(
                        GlassSlider::new(*spacing.read())
                            .range(0.0, 40.0)
                            .step(1.0)
                            .on_change(move |next: f32| spacing.set(next))
                            .key("spacing"),
                    ),
                ),
        )
    }
}

/// Corners that nest: a window, a toolbar concentric with it, and a card concentric with that; then what happens when
/// they don't, and the desktop's control sizes.
#[derive(Clone, PartialEq)]
struct ShapesDemo {
    site: Site,
}

impl Component for ShapesDemo {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        rect()
            .width(Size::fill())
            .child(Preview {
                site,
                scene: Scene::Sonoma,
                offered: SCENES.to_vec(),
                height: 300.0,
                content: Demo::Shapes,
            })
            .child(Preview {
                site,
                scene: Scene::Plain,
                offered: SCENES.to_vec(),
                height: 170.0,
                content: Demo::Density,
            })
    }
}

/// A window outline, `radius` at its corners, with glass `inset` px in whose corners are `inner`.
fn window_with(label: &'static str, inner: Corners, note: &'static str) -> Element {
    WindowShape { label, inner, note }.into_element()
}

#[derive(Clone, PartialEq)]
struct WindowShape {
    label: &'static str,
    inner: Corners,
    note: &'static str,
}

impl Component for WindowShape {
    fn render(&self) -> impl IntoElement {
        use_provide_glass_corners(ContainerCorner {
            radius: WINDOW_RADIUS,
            inset: 10.0,
        });
        let colour = rgb(255.0, 255.0, 255.0);
        rect()
            .cross_align(Alignment::Center)
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::px(200.0))
                    .height(Size::px(150.0))
                    .padding(Gaps::new_all(10.0))
                    .corner_radius(CornerRadius::new_all(WINDOW_RADIUS))
                    .border(
                        Border::new()
                            .width(2.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(colour.with_alpha(0.85).color()),
                    )
                    .child(
                        Glass::new()
                            .size(180.0, 56.0)
                            .corners(self.inner)
                            .variant(GlassVariant::Regular)
                            .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::fill())
                                    .main_align(Alignment::Center)
                                    .child(GlassText::new(self.label, 14.0)),
                            ),
                    ),
            )
            .child(css_text(self.note, TextLook::new(12.0, 500, colour.with_alpha(0.85))))
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.label)
    }
}

/// The three corners compared.
#[derive(Clone, PartialEq)]
struct ShapesRow;

impl Component for ShapesRow {
    fn render(&self) -> impl IntoElement {
        rect()
            .direction(Direction::Horizontal)
            .spacing(20.0)
            .child(window_with(
                "Concentric",
                Corners::CONCENTRIC,
                "26 − 10 = 16px: the curves run together",
            ))
            .child(window_with(
                "Too round",
                Corners::Fixed(28.0),
                "The gap flares open at the corner",
            ))
            .child(window_with(
                "Too square",
                Corners::Fixed(4.0),
                "The gap pinches at the corner",
            ))
    }
}

/// Desktop density: small and medium controls are rounded rectangles; large ones, and the one primary action, are
/// capsules. Only the primary action is tinted.
#[derive(Clone, PartialEq)]
struct DensityRow;

impl Component for DensityRow {
    fn render(&self) -> impl IntoElement {
        let control = |label: &'static str, height: f32, width: f32, stands_out: bool, tint: Option<Rgba>| {
            let mut glass = Glass::new()
                .size(width, height)
                .corner_radius(control_radius(height, stands_out))
                .interactive(true);
            let text: Element = match tint {
                Some(tint) => {
                    glass = glass.tint(tint);
                    css_text(label, TextLook::new(13.0, 600, rgb(255.0, 255.0, 255.0))).into_element()
                }
                None => GlassText::new(label, 13.0).into_element(),
            };
            glass
                .child(rect().width(Size::fill()).height(Size::fill()).center().child(text))
                .key(label)
                .into_element()
        };
        rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::Center)
            .spacing(14.0)
            .child(control("Small", 22.0, 70.0, false, None))
            .child(control("Medium", 28.0, 86.0, false, None))
            .child(control("Large", 36.0, 92.0, false, None))
            .child(control("Cancel", 28.0, 86.0, false, None))
            .child(control(
                "Save",
                28.0,
                86.0,
                true,
                Some(rgb(0.0, 0x88 as f32, 0xff as f32)),
            ))
    }
}
