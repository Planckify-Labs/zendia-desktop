/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The "Physics" state: how glass moves (LiquidGlassMotion.md). A spring to tune by duration and bounce, drawn as it
//! moves; the tab bar and slider with their gesture physics (flick, rubber band, stretch, momentum); a menu morphing
//! out of its button; badges splitting out of a button and absorbed back; and a sheet dragged between heights.

use freya::prelude::*;

use super::{Demo, Pill, Preview, SCENES, Scene, Site};
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::glass::Glass;
use crate::ui::liquid_glass::group::{GlassGroup, GroupShape};
use crate::ui::liquid_glass::motion::{SpringSpec, set_time_scale, time_scale, tokens as feel};
use crate::ui::liquid_glass::picture::GLASS_OVER_BACKDROP;
use crate::ui::liquid_glass::spring::{SpringState, use_spring_spec};
use crate::ui::liquid_glass::tokens::{rgb, use_glass_tokens};
use crate::ui::liquid_glass::{Emphasis, GlassIcon, GlassSheet, GlassSlider, GlassText, TextLook, css_text};

/// The state's body: each demo under a line saying what to try.
#[derive(Clone, PartialEq)]
pub struct Physics {
    pub site: Site,
}

impl Component for Physics {
    fn render(&self) -> impl IntoElement {
        let site = self.site;
        // Ten times slower, to watch a morph frame by frame; it lasts until switched off.
        let mut slow = use_state(|| time_scale() < 1.0);
        let slowed = *slow.read();
        let note = |text: &'static str| {
            rect()
                .width(Size::fill())
                .margin(Gaps::new(8.0, 0.0, 0.0, 0.0))
                .child(
                    label()
                        .width(Size::fill())
                        .text(text)
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(1.5)
                        .color(site.muted.color()),
                )
                .into_element()
        };
        let preview = |scene: Scene, height: f32, content: Demo| {
            Preview {
                site,
                scene,
                offered: SCENES.to_vec(),
                height,
                content,
            }
            .into_element()
        };
        rect()
            .width(Size::fill())
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                    .child(Pill {
                        site,
                        label: "Slow motion (10×)",
                        on: slowed,
                        on_press: EventHandler::new(move |_| {
                            set_time_scale(if slowed { 1.0 } else { 0.1 });
                            slow.set(!slowed);
                        }),
                    }),
            )
            .child(note(
                "A spring by duration and bounce, as Apple gives them. Press Go: the curve is the value over time, the line \
                 its perceptual duration. The pill stretches with its speed and squashes once as it stops.",
            ))
            .child(preview(Scene::Sky, 330.0, Demo::SpringLab))
            .child(note(
                "Flick the lens toward a tab and let go short of it: it goes on to the tab the flick was heading for. Pull \
                 it past the first or last tab: it rubber-bands, then bounces back.",
            ))
            .child(preview(Scene::Ventura, 220.0, Demo::TabBar))
            .child(note(
                "Throw the thumb: it keeps its momentum, gliding on, stretched by its speed. Pull it past an end: it gives, \
                 and springs back.",
            ))
            .child(preview(Scene::Ventura, 200.0, Demo::Slider))
            .child(note(
                "More turns into its menu and the menu back into the button: one piece of glass morphing, what's on it \
                 fading out early and in late.",
            ))
            .child(preview(Scene::Sonoma, 300.0, Demo::MorphMenu))
            .child(note("Badges split out of the button that shows them, and are absorbed back into it."))
            .child(preview(Scene::Ipad, 260.0, Demo::Badges))
            .child(note(
                "Drag the sheet up: its glass grows to the edges and turns opaque, following the pointer. Flick it between \
                 its heights; pull it past the top or bottom and it rubber-bands.",
            ))
            .child(preview(Scene::Sky, 440.0, Demo::Sheet))
    }
}

/// The spring's value over its first `seconds`, sampled every 1/240s.
fn response(spec: SpringSpec, seconds: f32) -> Vec<f32> {
    let mut spring = SpringState::with_spec(0.0, spec);
    spring.target = 1.0;
    let steps = (seconds * 240.0) as usize;
    let mut values = Vec::with_capacity(steps + 1);
    values.push(0.0);
    for _ in 0..steps {
        spring.advance(1.0 / 240.0);
        values.push(spring.value);
    }
    values
}

/// A spring to tune: duration and bounce, its curve, and a pill that moves on it.
#[derive(Clone, PartialEq)]
pub struct SpringLab;

const LAB_TRACK: f32 = 260.0;
const PILL: (f32, f32) = (96.0, 44.0);
const PLOT: (f32, f32) = (356.0, 96.0);
const PLOT_SECONDS: f32 = 1.4;

impl Component for SpringLab {
    fn render(&self) -> impl IntoElement {
        let appearance = use_glass_appearance();
        let motion = !appearance.reduce_motion;
        let tokens = use_glass_tokens();
        let duration = use_state(|| 0.5f32);
        let bounce = use_state(|| 0.3f32);
        let mut right = use_state(|| false);
        let spec = SpringSpec::new(*duration.read(), *bounce.read()).motion(!motion);
        let mut x = use_spring_spec(0.0, spec);
        x.spec(spec);
        x.jelly(motion.then_some(feel::JELLY), 1.0);
        let along = (1.0 + x.stretch()).max(0.5);

        let curve = response(spec, PLOT_SECONDS);
        let ink = tokens.foreground;
        let plot = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let (width, height) = (ctx.size.width, ctx.size.height);
                // 1 sits a fifth of the way down, so an overshoot shows above it.
                let y = |value: f32| height - 6.0 - value * (height - 6.0) * 0.8;
                let mut paint = freya::engine::prelude::Paint::default();
                paint.set_anti_alias(true);
                paint.set_stroke_width(1.0);
                paint.set_color(ink.fade(0.25).sk());
                canvas.draw_line((0.0, y(1.0)), (width, y(1.0)), &paint);
                canvas.draw_line((0.0, y(0.0)), (width, y(0.0)), &paint);
                let marker = spec.duration() / PLOT_SECONDS * width;
                paint.set_color(ink.fade(0.45).sk());
                canvas.draw_line((marker, 0.0), (marker, height), &paint);
                paint.set_stroke_width(2.0);
                paint.set_color(ink.sk());
                let step = width / (curve.len() - 1) as f32;
                for (index, pair) in curve.windows(2).enumerate() {
                    let x0 = index as f32 * step;
                    canvas.draw_line((x0, y(pair[0])), (x0 + step, y(pair[1])), &paint);
                }
            }
        });

        let facts = format!(
            "stiffness {:.0} · damping {:.1} · ratio {:.2}{}",
            spec.stiffness(),
            spec.damping(),
            spec.damping_ratio(),
            if motion { "" } else { " · Reduce Motion: no bounce" }
        );
        let now = *right.read();
        let setting = |label: &'static str, value: f32, range: (f32, f32), step: f32, mut state: State<f32>| {
            rect()
                .width(Size::px(170.0))
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .width(Size::fill())
                        .main_align(Alignment::SpaceBetween)
                        .child(GlassText::new(label, 13.0).weight(600))
                        .child(GlassText::new(format!("{value:.2}"), 13.0).emphasis(Emphasis::Secondary)),
                )
                .child(
                    GlassSlider::new(value)
                        .range(range.0, range.1)
                        .step(step)
                        .on_change(move |next: f32| state.set(next))
                        .key(label),
                )
                .into_element()
        };

        rect()
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::px(PLOT.0))
                    .height(Size::px(PLOT.1))
                    .background(Fill::Callback(plot)),
            )
            .child(GlassText::new(facts, 12.0).emphasis(Emphasis::Secondary))
            .child(
                rect()
                    .width(Size::px(LAB_TRACK + PILL.0))
                    .height(Size::px(PILL.1 + 8.0))
                    .child(
                        rect()
                            .position(Position::new_absolute().left(x.value()).top(4.0))
                            .child(
                                Glass::new()
                                    .size(PILL.0, PILL.1)
                                    .scale(along, 1.0 / along)
                                    .child(
                                        rect()
                                            .width(Size::fill())
                                            .height(Size::fill())
                                            .center()
                                            .child(GlassIcon::new("forward")),
                                    )
                                    .key("pill"),
                            ),
                    ),
            )
            .child(
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(30.0)
                    .child(setting("Duration", *duration.read(), (0.1, 1.2), 0.01, duration))
                    .child(setting("Bounce", *bounce.read(), (-0.5, 0.8), 0.01, bounce))
                    .child(
                        Glass::new()
                            .size(72.0, 36.0)
                            .interactive(true)
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::fill())
                                    .center()
                                    .on_press(move |_| {
                                        right.set(!now);
                                        x.set(if now { 0.0 } else { LAB_TRACK }, false, None);
                                    })
                                    .child(GlassText::new("Go", 14.0).weight(600)),
                            )
                            .key("go"),
                    ),
            )
    }
}

const MENU_ITEMS: [(&str, &str); 4] = [
    ("share", "Share"),
    ("bookmark", "Add to Bookmarks"),
    ("copy", "Copy Link"),
    ("pin", "Pin Tab"),
];

/// A toolbar whose More button morphs into its menu.
#[derive(Clone, PartialEq)]
pub struct MorphMenu;

impl Component for MorphMenu {
    fn render(&self) -> impl IntoElement {
        let mut open = use_state(|| false);
        let mut picked = use_state(|| None::<&'static str>);
        let (width, height) = (360.0f32, 236.0f32);
        let button = |key: &str, x: f32, icon: &'static str| {
            GroupShape::new(key, x, 12.0, 44.0, 44.0).content(GlassIcon::new(icon))
        };
        let mut group = GlassGroup::new(width, height)
            .spacing(8.0)
            .shape(button("back", 12.0, "back"))
            .shape(button("forward", 68.0, "forward"));
        if *open.read() {
            let rows = MENU_ITEMS.iter().map(|&(icon, label)| {
                rect()
                    .width(Size::fill())
                    .height(Size::px(38.0))
                    .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(12.0)
                    .on_press(move |_| {
                        picked.set(Some(label));
                        open.set(false);
                    })
                    .child(GlassIcon::new(icon))
                    .child(GlassText::new(label, 14.0).weight(500))
                    .into_element()
            });
            group = group.shape(
                GroupShape::new("menu", width - 12.0 - 210.0, 12.0, 210.0, 172.0)
                    .radius(22.0)
                    .out_of("more")
                    .content(
                        rect()
                            .width(Size::fill())
                            .height(Size::fill())
                            .padding(Gaps::new(8.0, 0.0, 8.0, 0.0))
                            .children(rows),
                    ),
            );
        } else {
            group = group.shape(
                button("more", width - 12.0 - 44.0, "more")
                    .out_of("menu")
                    .on_press(move |_| open.set(true)),
            );
        }
        let said = match *picked.read() {
            Some(label) => format!("Picked {label}"),
            None => "Press More".to_string(),
        };
        rect()
            .cross_align(Alignment::Center)
            .spacing(6.0)
            .child(group)
            .child(GlassText::new(said, 12.0).emphasis(Emphasis::Secondary))
    }
}

/// A button whose badges split out of it and are absorbed back.
#[derive(Clone, PartialEq)]
pub struct Badges;

impl Component for Badges {
    fn render(&self) -> impl IntoElement {
        let mut shown = use_state(|| false);
        let now = *shown.read();
        let (width, height) = (320.0f32, 180.0f32);
        let toggle = (128.0f32, 44.0f32);
        let mut group = GlassGroup::new(width, height).spacing(18.0).shape(
            GroupShape::new(
                "toggle",
                (width - toggle.0) / 2.0,
                height - toggle.1 - 12.0,
                toggle.0,
                toggle.1,
            )
            .content(GlassText::new(if now { "Hide badges" } else { "Show badges" }, 14.0).weight(600))
            .on_press(move |_| shown.set(!now)),
        );
        if now {
            for (index, icon) in ["bookmarked", "notifications", "sparkles"].iter().enumerate() {
                let size = 56.0;
                let x = width / 2.0 + (index as f32 - 1.0) * 80.0 - size / 2.0;
                group = group.shape(
                    GroupShape::new(format!("badge-{index}"), x, 18.0, size, size)
                        .out_of("toggle")
                        .content(GlassIcon::new(*icon)),
                );
            }
        }
        group
    }
}

/// A sheet over a picture, dragged between three heights.
#[derive(Clone, PartialEq)]
pub struct SheetDemo;

impl Component for SheetDemo {
    fn render(&self) -> impl IntoElement {
        let mut at = use_state(|| 0usize);
        let names = ["Lowest", "Middle", "Highest"];
        let line = |text: &'static str| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(4.0, 20.0, 4.0, 20.0))
                .child(GlassText::new(text, 14.0).weight(500).emphasis(Emphasis::Secondary))
                .into_element()
        };
        rect()
            .layer(Layer::Relative(GLASS_OVER_BACKDROP))
            .width(Size::fill())
            .height(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(18.0, 20.0, 0.0, 20.0))
                    .child(css_text(
                        format!("Resting at: {}", names[(*at.read()).min(2)]),
                        TextLook::new(13.0, 600, rgb(255.0, 255.0, 255.0)),
                    )),
            )
            .child(
                GlassSheet::new(vec![96.0, 220.0, 360.0])
                    .on_detent(move |index: usize| at.set(index))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(4.0, 20.0, 10.0, 20.0))
                            .child(GlassText::new("Sheet", 18.0).weight(700)),
                    )
                    .child(line("Drag me up: I grow to the edges and turn opaque."))
                    .child(line("Flick me: I go on to the height I was heading for."))
                    .child(line("Pull me past the top or bottom: I give, and spring back."))
                    .key("sheet"),
            )
    }
}
