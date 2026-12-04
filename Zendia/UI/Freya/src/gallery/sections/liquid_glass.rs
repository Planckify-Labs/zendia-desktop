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

use std::rc::Rc;

use crate::ui::liquid_glass::glass::{Glass, GlassTune};
use crate::ui::liquid_glass::picture::GLASS_OVER_BACKDROP;
use crate::ui::liquid_glass::picture::{
    GlassBackdrop, GlassPicture, backdrop_picture, picture, use_provide_glass_backdrop,
};
use crate::ui::liquid_glass::spring::{Transition, use_transition};
use crate::ui::liquid_glass::tab_bar::{GlassTabBar, TabItem};
use crate::ui::liquid_glass::tokens::{GlassScheme, GlassTokens, Rgba, rgb, rgba, use_provide_glass_tokens};
use crate::ui::liquid_glass::{GEIST_FAMILY, GlassSlider, GlassVariant, TextLook, css_text};
use crate::ui::theme::{ResolvedScheme, use_theme};
use freya::prelude::*;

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

impl Component for LiquidGlassSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let site = Site::of(theme.scheme == ResolvedScheme::Dark);
        let lens = use_state(LensSettings::default);

        let body: Element = match self.state_id.as_str() {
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
                .child(rect().width(Size::px(COLUMN)).child(body)),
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
            TabItem::new(
                "home",
                "Home",
                "M4 11 12 4l8 7v8a1 1 0 0 1-1 1h-4v-6H9v6H5a1 1 0 0 1-1-1z",
            ),
            TabItem::new("search", "Search", "M11 18a7 7 0 1 1 0-14 7 7 0 0 1 0 14zm5-2 4 4"),
            TabItem::new("library", "Library", "m12 3 9 5-9 5-9-5zM3 12l9 5 9-5M3 16l9 5 9-5"),
        ];
        GlassTabBar::new(items, Some(tab.read().clone())).on_change(move |value: String| tab.set(value))
    }
}

/// A card of glass with a title and an optional note (examples/glass.tsx, glass-tint.tsx): 24px corners, 16px by
/// 18px of padding, the title in bold and the note smaller and fainter.
fn card(variant: GlassVariant, tint: Option<Rgba>, width: f32, colour: Rgba, title: &str, note: Option<&str>) -> Glass {
    let mut glass = Glass::new()
        .width(Size::px(width))
        .corner_radius(24.0)
        .variant(variant)
        .interactive(true)
        .padding(Gaps::new(16.0, 18.0, 16.0, 18.0))
        .child(css_text(title, TextLook::new(15.0, 700, colour)));
    if let Some(tint) = tint {
        glass = glass.tint(tint);
    }
    if let Some(note) = note {
        glass = glass.child(
            rect()
                .margin(Gaps::new(2.0, 0.0, 0.0, 0.0))
                .child(css_text(note, TextLook::new(12.0, 400, colour.fade(0.7)))),
        );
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
    let target = if held { 1.0 } else { 0.0 };
    if *lift.peek() != target && !*running.peek() {
        running.set(true);
        let ticker = RenderingTicker::get();
        let platform = Platform::get().current_window();
        spawn(async move {
            loop {
                platform.send(UserEvent::RequestRedraw);
                ticker.tick().await;
                let now = *lift.peek();
                let to = target;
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
                    .tune(tune)
                    .scale(shown_scale, shown_scale),
            )
            .maybe_child(ring)
    }
}
