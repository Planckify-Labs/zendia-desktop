/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Glass shapes that blend together, as SwiftUI's `GlassEffectContainer`: shapes in one group are drawn as one piece
//! of glass, so as they come within [`GlassGroup::spacing`] of each other they reach out and merge, and part again as
//! they move apart. A press lights the pressed shape from under the pointer, and the light spreads onto the glass
//! near it.
//!
//! Shapes morph, as SwiftUI's `glassEffectID` (LiquidGlassMotion.md §6.5): a shape added [`GroupShape::out_of`]
//! another grows out of it (a menu out of its button, badges out of the button that shows them), and goes back into it
//! when removed; a shape removed while another is added out of it becomes that one (the button turns into the menu).
//! Only the glass morphs: what's on it fades out early as it leaves and in late as it arrives, laid out at its own
//! size all the while. With Reduce Motion nothing morphs; what arrives fades in where it lands.
//!
//! The whole group is one piece of [`super::field_glass`], whose shape is the shapes' smooth union.

use std::time::Instant;

use freya::prelude::*;
use skia_safe::Canvas;

use super::adapt::{Probe, SMALL_GLASS, use_adaptation};
use super::appearance::use_glass_appearance;
use super::field_glass::{FieldLook, OverDesktop, field_around_source, field_glass_source, paint_field_glass_in};
use super::glass::{GlassMaterial, GlassVariant, Visual};
use super::motion::{SpringSpec, smoothstep, time_scale, tokens as feel};
use super::skia::SharedShader;
use super::spring::{EASE, EASE_IN_OUT, SpringState, Transition, drive, use_spring_spec, use_transition};
use super::tokens::{GlassTokens, use_glass_tokens, use_provide_glass_tokens};

/// The most shapes in one group.
pub const MAX_SHAPES: usize = 8;

const FIELD: &str = r#"
uniform float4 b0; uniform float4 b1; uniform float4 b2; uniform float4 b3;
uniform float4 b4; uniform float4 b5; uniform float4 b6; uniform float4 b7;
uniform float4 r0; uniform float4 r1;
uniform float count;
uniform float k;

float box(float2 p, float2 c, float2 h, float r) {
  float2 q = abs(p - c) - h + r;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

// A smooth minimum: shapes closer than k reach out to each other.
float blend(float a, float b) {
  if (k <= 0.0) { return min(a, b); }
  float h = max(k - abs(a - b), 0.0) / k;
  return min(a, b) - h * h * k * 0.25;
}

// Shapes past `count` are skipped.
float joined(float d, float2 p, float index, float4 b, float r) {
  return index < count ? blend(d, box(p, b.xy, b.zw, r)) : d;
}

float field(float2 p) {
  float d = 1e5;
  d = joined(d, p, 0.0, b0, r0.x);
  d = joined(d, p, 1.0, b1, r0.y);
  d = joined(d, p, 2.0, b2, r0.z);
  d = joined(d, p, 3.0, b3, r0.w);
  d = joined(d, p, 4.0, b4, r1.x);
  d = joined(d, p, 5.0, b5, r1.y);
  d = joined(d, p, 6.0, b6, r1.z);
  d = joined(d, p, 7.0, b7, r1.w);
  return d;
}
"#;

/// Single-box SDF used when a group draws one rounded box (all `MorphPopup` frames). Evaluating one box instead of
/// eight unrolled smooth-min joins cuts shader IR size ~8x for faster first-draw GPU compilation and lower fragment ALU.
const FIELD_ONE: &str = r#"
uniform float4 b0;
uniform float r0;

float field(float2 p) {
  float2 q = abs(p - b0.xy) - b0.zw + r0;
  return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r0;
}
"#;

static SHADER: SharedShader = SharedShader::new("group", || field_glass_source(FIELD));
static AROUND: SharedShader = SharedShader::new("group around", || field_around_source(FIELD));
static SHADER_ONE: SharedShader = SharedShader::new("group single", || field_glass_source(FIELD_ONE));
static AROUND_ONE: SharedShader = SharedShader::new("group single around", || field_around_source(FIELD_ONE));

pub(super) fn prewarm_shader() {
    let _ = SHADER_ONE.effect();
    let _ = AROUND_ONE.effect();
}

/// A shape in a group: its box (logical px from the group's top left), its corner radius (a capsule when `None`),
/// and what's on it.
#[derive(Clone, PartialEq)]
pub struct GroupShape {
    pub key: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub radius: Option<f32>,
    pub content: Option<Element>,
    pub on_press: Option<EventHandler<()>>,
    /// The shape it grows out of and goes back into.
    pub out_of: Option<String>,
}

impl GroupShape {
    pub fn new(key: impl Into<String>, x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            key: key.into(),
            x,
            y,
            width,
            height,
            radius: None,
            content: None,
            on_press: None,
            out_of: None,
        }
    }

    /// Grows out of the shape keyed `key` when added, and goes back into it when removed (`glassEffectID`).
    pub fn out_of(mut self, key: impl Into<String>) -> Self {
        self.out_of = Some(key.into());
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }

    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_element());
        self
    }

    pub fn on_press(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_press = Some(handler.into());
        self
    }

    fn corner(&self) -> f32 {
        self.radius
            .unwrap_or(self.width.min(self.height) / 2.0)
            .clamp(0.0, self.width.min(self.height) / 2.0)
    }

    /// Its box as the shader takes it: centre, half size, corner radius.
    fn target(&self) -> [f32; 5] {
        [
            self.x + self.width / 2.0,
            self.y + self.height / 2.0,
            self.width / 2.0,
            self.height / 2.0,
            self.corner(),
        ]
    }
}

/// A shape as it stands in the group: where it is on its way to where it was put, and whether it's leaving.
#[derive(Clone)]
struct Live {
    shape: GroupShape,
    /// Centre x and y, half width and height, corner radius.
    springs: [SpringState; 5],
    /// Where its current move began, to tell how far along it is.
    start: [f32; 5],
    /// Morphing out of another shape: what's on it fades in late.
    arriving: bool,
    /// Morphing away: what's on it fades out early, and it's dropped once still.
    leaving: bool,
    /// With Reduce Motion, when what's on it began to fade in.
    faded: Option<Instant>,
}

impl Live {
    fn now(&self) -> [f32; 5] {
        self.springs.map(|spring| spring.value)
    }

    fn aim(&self) -> [f32; 5] {
        self.springs.map(|spring| spring.target)
    }

    fn moving(&self) -> bool {
        self.springs.iter().any(SpringState::moving)
    }

    /// Within half a px of where it's going, and all but still.
    fn landed(&self) -> bool {
        self.springs
            .iter()
            .all(|spring| (spring.value - spring.target).abs() < 0.5 && spring.velocity.abs() < 8.0)
    }

    /// Heads for `target` on `spec`, from where it is, keeping its speed.
    fn send(&mut self, target: [f32; 5], spec: SpringSpec) {
        self.start = self.now();
        for (spring, to) in self.springs.iter_mut().zip(target) {
            spring.stiffness = spec.stiffness();
            spring.damping = spec.damping();
            spring.target = to;
        }
    }

    /// How far along its move it is, 0 to 1.
    fn progress(&self) -> f32 {
        let distance = |a: [f32; 5], b: [f32; 5]| a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>().sqrt();
        let whole = distance(self.start, self.aim());
        if whole < 0.5 {
            return 1.0;
        }
        (1.0 - distance(self.now(), self.aim()) / whole).clamp(0.0, 1.0)
    }

    /// How much of what's on it shows.
    fn content_alpha(&self) -> f32 {
        if let Some(faded) = self.faded {
            return (faded.elapsed().as_secs_f32() * time_scale() / feel::CONTENT_FADE).min(1.0);
        }
        if self.leaving {
            1.0 - smoothstep(0.0, 0.35, self.progress())
        } else if self.arriving {
            smoothstep(0.5, 1.0, self.progress())
        } else {
            1.0
        }
    }
}

/// The open morph for growing, the close one for shrinking.
fn morph_spec(from: [f32; 5], to: [f32; 5]) -> SpringSpec {
    if to[2] * to[3] >= from[2] * from[3] {
        feel::MORPH_OPEN
    } else {
        feel::MORPH_CLOSE
    }
}

/// The shapes in a group, as they stand.
#[derive(Clone, Default)]
struct Morphs {
    live: Vec<Live>,
}

impl Morphs {
    fn find(&self, key: &str) -> Option<&Live> {
        self.live.iter().find(|live| live.shape.key == key)
    }

    /// Whether `shapes` are what's standing, by key, place and source. (What's on them is taken from the props
    /// each render, so a new handler or element doesn't count: comparing those would sync, and render, forever.)
    fn matches(&self, shapes: &[GroupShape]) -> bool {
        let staying: Vec<&Live> = self.live.iter().filter(|live| !live.leaving).collect();
        staying.len() == shapes.len()
            && staying.iter().zip(shapes).all(|(live, shape)| {
                live.shape.key == shape.key && live.shape.out_of == shape.out_of && live.aim() == shape.target()
            })
    }

    /// Brings the group to `shapes`: new shapes grow out of their sources, removed ones go back into theirs.
    fn sync(&mut self, shapes: &[GroupShape], motion: bool, animate_layout: bool) {
        let mut next: Vec<Live> = Vec::with_capacity(shapes.len());
        for shape in shapes {
            let target = shape.target();
            if let Some(mut live) = self.find(&shape.key).cloned() {
                if live.aim() != target || live.leaving {
                    if motion && (animate_layout || live.leaving || live.arriving) {
                        // Back before it had gone, or resized mid-morph: keep using the morph spring so an arriving
                        // shape stays locked in step with the leaving shape morphing into it.
                        let spec = if live.leaving {
                            live.arriving = true;
                            morph_spec(live.now(), target)
                        } else if live.arriving {
                            morph_spec(live.now(), target)
                        } else {
                            feel::MOVE
                        };
                        live.send(target, spec);
                    } else {
                        live.springs = target.map(|to| SpringState::new(to, 1.0, 2.0));
                        live.start = target;
                    }
                    live.leaving = false;
                }
                live.shape = shape.clone();
                next.push(live);
                continue;
            }
            let source = shape.out_of.as_deref().and_then(|key| self.find(key)).map(Live::now);
            let mut live = Live {
                shape: shape.clone(),
                springs: target.map(|to| SpringState::new(to, 1.0, 2.0)),
                start: target,
                arriving: false,
                leaving: false,
                faded: None,
            };
            match source {
                Some(from) if motion => {
                    live.springs = from.map(|at| SpringState::new(at, 1.0, 2.0));
                    live.arriving = true;
                    live.send(target, morph_spec(from, target));
                }
                Some(_) => live.faded = Some(Instant::now()),
                None => {}
            }
            next.push(live);
        }
        // What's gone goes back into where it came from, or into what came out of it, or shrinks away.
        if motion {
            for old in &self.live {
                if shapes.iter().any(|shape| shape.key == old.shape.key) {
                    continue;
                }
                let mut leaving = old.clone();
                let into = old
                    .shape
                    .out_of
                    .as_deref()
                    .and_then(|key| shapes.iter().find(|shape| shape.key == key))
                    .or_else(|| {
                        shapes
                            .iter()
                            .find(|shape| shape.out_of.as_deref() == Some(old.shape.key.as_str()))
                    })
                    .map(GroupShape::target);
                if !leaving.leaving || into.is_some_and(|into| into != leaving.aim()) {
                    let now = leaving.now();
                    let to = into.unwrap_or([now[0], now[1], 0.0, 0.0, 0.0]);
                    leaving.send(to, morph_spec(now, to));
                    leaving.leaving = true;
                    leaving.arriving = false;
                }
                next.push(leaving);
            }
        }
        self.live = next;
    }

    /// A frame: moves every shape, drops what has left, and says whether anything still moves or fades.
    fn step(&mut self, dt: f32) -> bool {
        for live in &mut self.live {
            for spring in &mut live.springs {
                spring.advance(dt);
            }
            if live.arriving && !live.moving() {
                live.arriving = false;
            }
            if live
                .faded
                .is_some_and(|faded| faded.elapsed().as_secs_f32() * time_scale() >= feel::CONTENT_FADE)
            {
                live.faded = None;
            }
        }
        // What's leaving is gone once it's within half a px of where it went, without waiting for its tail.
        self.live.retain(|live| !(live.leaving && live.landed()));
        self.live.iter().any(|live| live.moving() || live.faded.is_some())
    }
}

/// Glass shapes drawn as one piece of glass, merging when close.
#[derive(Clone, PartialEq)]
pub struct GlassGroup {
    width: f32,
    height: f32,
    spacing: f32,
    shapes: Vec<GroupShape>,
    animate_layout: bool,
    surface: bool,
    seen: Option<State<Option<super::adapt::Underneath>>>,
    key: DiffKey,
}

impl KeyExt for GlassGroup {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl GlassGroup {
    /// A group `width` by `height` px; its shapes are laid inside that box.
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width,
            height,
            spacing: 16.0,
            shapes: Vec::new(),
            animate_layout: false,
            surface: false,
            seen: None,
            key: DiffKey::None,
        }
    }

    /// Floating-surface glass, as `surface_glass` draws a menu or panel: Regular, as clear as the window's glass, and
    /// never flipping light and dark (what's on it keeps the theme's colours). For a panel morphing out of a button.
    pub fn surface(mut self, surface: bool) -> Self {
        self.surface = surface;
        self
    }

    /// Where to note what it sees behind it, for glass that takes over from it.
    pub fn notes(mut self, seen: State<Option<super::adapt::Underneath>>) -> Self {
        self.seen = Some(seen);
        self
    }

    /// How close shapes come before they start to blend, px (`GlassEffectContainer(spacing:)`).
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing.max(0.0);
        self
    }

    /// Whether a shape put somewhere new springs there (`true`) or is drawn there at once, as when the caller moves
    /// it itself (the default). Shapes growing out of others always morph.
    pub fn animate_layout(mut self, animate: bool) -> Self {
        self.animate_layout = animate;
        self
    }

    pub fn shape(mut self, shape: GroupShape) -> Self {
        if self.shapes.len() < MAX_SHAPES {
            self.shapes.push(shape);
        }
        self
    }
}

/// Room around the group for the rim, the edge and the shapes' growth when pressed.
const ROOM: f32 = 16.0;

/// What the group's frame is drawn from.
#[derive(Clone)]
struct GroupFrame {
    boxes: Vec<[f32; 5]>,
    spacing: f32,
    material: GlassMaterial,
    edge: f32,
    light: (f32, f32, f32),
    reach: f32,
    /// When all shapes are shrinking/leaving, skip GPU backdrop readbacks so closing morphs never stall.
    skip_probe: bool,
}

impl Component for GlassGroup {
    fn render(&self) -> impl IntoElement {
        let given = use_glass_tokens();
        let appearance = use_glass_appearance();
        let motion = !appearance.reduce_motion;
        let small = self
            .shapes
            .iter()
            .all(|shape| shape.width.min(shape.height) <= SMALL_GLASS);
        let (probe, adaptation) = use_adaptation(true, small && !self.surface, given.scheme, &appearance);
        if let Some(mut seen) = self.seen {
            seen.set_if_modified(adaptation.seen());
        }
        let mut tokens = adaptation.tokens(&given);
        if appearance.increase_contrast {
            tokens = tokens.contrasted();
        }
        let variant = if self.surface {
            GlassVariant::Regular
        } else {
            GlassVariant::Default
        };
        let mut material = GlassMaterial::of(&tokens, variant, None)
            .with_appearance(&appearance, &tokens, variant, false)
            .adapted(&adaptation);
        if self.surface {
            // `surface_glass`'s clarity and tuning (`kit/liquid.rs`).
            material.tint.a *= 0.45;
            material = super::GlassTune {
                blur: Some(10.0),
                saturate: Some(1.9),
                rim_shine: Some(0.5),
                ..Default::default()
            }
            .apply(material);
        }

        // The shapes as they stand: growing out of others, or going back into them.
        let mut morphs = use_state(Morphs::default);
        let running = use_state(|| false);
        if !morphs.peek().matches(&self.shapes) {
            morphs.write().sync(&self.shapes, motion, self.animate_layout);
        }
        if morphs
            .peek()
            .live
            .iter()
            .any(|live| live.moving() || live.faded.is_some())
        {
            drive(morphs, running, Morphs::step);
        }
        let standing = morphs.read().live.clone();

        // Which shape is held (by key), and where the pointer is (group px); the light comes in at once and fades
        // over 0.3s, and the held shape grows on the press's gel spring.
        let mut held = use_state(|| None::<String>);
        let mut pointer = use_state(|| (0.0f32, 0.0f32));
        // The group's top left in the window, found when a press begins.
        let mut origin = use_state(|| (0.0f32, 0.0f32));
        let mut lit: Transition = use_transition(0.0);
        let mut grow = use_spring_spec(0.0, feel::RELEASE);

        let edge = if appearance.increase_contrast || !adaptation.active {
            0.0
        } else {
            (0.05 + 0.15 * adaptation.light) * if appearance.window_focused { 1.0 } else { 0.6 }
        };
        let growth = grow.value();
        let held_now = held.read().clone();
        let boxes: Vec<[f32; 5]> = standing
            .iter()
            .take(MAX_SHAPES)
            .map(|live| {
                let [cx, cy, hw, hh, radius] = live.now();
                let (hw, hh) = (hw.max(0.0), hh.max(0.0));
                let by = if held_now.as_deref() == Some(live.shape.key.as_str()) && motion {
                    growth * 6.0 / (hw.max(hh) * 2.0).max(1.0)
                } else {
                    0.0
                };
                let (hw, hh) = (hw * (1.0 + by), hh * (1.0 + by));
                [cx, cy, hw, hh, (radius * (1.0 + by)).clamp(0.0, hw.min(hh))]
            })
            .collect();
        let (px, py) = *pointer.read();
        let reach = self.shapes.iter().map(|shape| shape.height).fold(0.0f32, f32::max) * 1.4 + 40.0;
        let skip_probe = standing.iter().all(|live| live.leaving);
        let frame = GroupFrame {
            boxes: boxes.clone(),
            spacing: self.spacing,
            material,
            edge,
            light: (px, py, lit.value()),
            reach,
            skip_probe,
        };
        let callback = RenderCallback::new(move |ctx| {
            let scale_factor = ctx.scale_factor;
            let (width, height) = (ctx.size.width, ctx.size.height);
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_group(canvas, scale_factor, (width, height), &frame, &probe);
            }
        });

        let shapes = standing.iter().take(MAX_SHAPES).enumerate().map(|(index, live)| {
            let [cx, cy, hw, hh, _] = boxes[index];
            // What's on it as given now; a shape that's leaving keeps what it had.
            let shape = self
                .shapes
                .iter()
                .find(|shape| shape.key == live.shape.key)
                .unwrap_or(&live.shape);
            let on_press = shape.on_press.clone();
            let key = shape.key.clone();
            let pressing = key.clone();
            let releasing = key.clone();
            // What's on it is laid out at the shape's own size, centred on the glass as it morphs, and clipped to it.
            let (width, height) = (shape.width, shape.height);
            let mut inside = rect()
                .position(Position::new_absolute().left(hw - width / 2.0).top(hh - height / 2.0))
                .width(Size::px(width))
                .height(Size::px(height))
                .center()
                .opacity(live.content_alpha());
            if let Some(content) = &shape.content {
                inside = inside.child(content.clone());
            }
            let element = rect()
                .key(key)
                .position(Position::new_absolute().left(cx - hw).top(cy - hh))
                .width(Size::px(hw * 2.0))
                .height(Size::px(hh * 2.0))
                .overflow(Overflow::Clip)
                .child(inside);
            if live.leaving {
                return element.interactive(false).into_element();
            }
            element
                .on_pointer_down(move |event: Event<PointerEventData>| {
                    let local = event.element_location();
                    let global = event.global_location();
                    // The shape's box starts where its grown box does.
                    let (left, top) = (cx - hw, cy - hh);
                    let at = (left + local.x as f32, top + local.y as f32);
                    origin.set((global.x as f32 - at.0, global.y as f32 - at.1));
                    pointer.set(at);
                    held.set(Some(pressing.clone()));
                    lit.set(1.0, 0.0, EASE);
                    grow.spec(feel::PRESS);
                    grow.set(1.0, false, None);
                })
                .on_global_pointer_move(move |event: Event<PointerEventData>| {
                    if held.peek().as_deref() != Some(releasing.as_str()) {
                        return;
                    }
                    let global = event.global_location();
                    let (ox, oy) = *origin.peek();
                    pointer.set((global.x as f32 - ox, global.y as f32 - oy));
                })
                .on_global_pointer_up(move |_: Event<PointerEventData>| {
                    if held.peek().is_some() {
                        held.set(None);
                        lit.set(0.0, 0.3, EASE_IN_OUT);
                        grow.spec(feel::RELEASE);
                        grow.set(0.0, false, None);
                    }
                })
                .on_press(move |_| {
                    if let Some(handler) = &on_press {
                        handler.call(());
                    }
                })
                .into_element()
        });

        rect()
            .width(Size::px(self.width))
            .height(Size::px(self.height))
            .child(
                rect()
                    .position(Position::new_absolute().left(-ROOM).top(-ROOM))
                    .width(Size::px(self.width + 2.0 * ROOM))
                    .height(Size::px(self.height + 2.0 * ROOM))
                    .interactive(false)
                    .background(Fill::Callback(callback)),
            )
            .child(GroupContent {
                tokens,
                shapes: shapes.collect(),
            })
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The shapes' contents, given the group's colours so they flip with it.
#[derive(Clone, PartialEq)]
struct GroupContent {
    tokens: GlassTokens,
    shapes: Vec<Element>,
}

impl Component for GroupContent {
    fn render(&self) -> impl IntoElement {
        use_provide_glass_tokens(self.tokens);
        rect()
            .position(Position::new_absolute())
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .layer(Layer::Relative(2))
            .color(self.tokens.foreground.color())
            .children(self.shapes.clone())
    }
}

fn paint_group(canvas: &Canvas, scale_factor: f64, size: (f32, f32), frame: &GroupFrame, probe: &Probe) {
    if frame.boxes.is_empty() {
        return;
    }
    let visual = Visual::of(canvas, size.0, size.1, scale_factor);
    // What's behind the shapes' bounds.
    let bounds = frame.boxes.iter().fold(None::<skia_safe::Rect>, |acc, b| {
        let rect = skia_safe::Rect::from_xywh(b[0] - b[2] + ROOM, b[1] - b[3] + ROOM, b[2] * 2.0, b[3] * 2.0);
        Some(match acc {
            Some(mut acc) => {
                acc.join(rect);
                acc
            }
            None => rect,
        })
    });
    if !frame.skip_probe
        && let Some(bounds) = bounds
    {
        let device = skia_safe::Rect::from_xywh(
            visual.device.left + bounds.left * visual.scale_factor,
            visual.device.top + bounds.top * visual.scale_factor,
            bounds.width() * visual.scale_factor,
            bounds.height() * visual.scale_factor,
        );
        probe.measure(canvas, device);
    }
    let restore = visual.enter(canvas);
    let shorter = frame
        .boxes
        .iter()
        .map(|b| b[2].min(b[3]) * 2.0)
        .fold(f32::MAX, f32::min);
    let depth = (shorter * 0.3).clamp(4.0, 24.0);
    let look = FieldLook {
        material: frame.material,
        depth,
        edge: frame.edge,
        rim_line: 1.0,
        light: (frame.light.0 + ROOM, frame.light.1 + ROOM, frame.light.2),
        reach: frame.reach,
        over_desktop: OverDesktop::Seen,
    };
    // When `spacing == 0` (such as `MorphPopup`), a leaving shape and its arriving replacement share identical
    // bounds on every frame (`min(d, d) == d`). Collapse coincident boxes so the shader evaluates one box.
    let mut drawn_boxes: Vec<[f32; 5]> = Vec::with_capacity(frame.boxes.len());
    for &b in &frame.boxes {
        if frame.spacing <= 0.0
            && drawn_boxes
                .iter()
                .any(|prev| prev.iter().zip(b).all(|(a, c)| (a - c).abs() < 0.25))
        {
            continue;
        }
        drawn_boxes.push(b);
    }
    let full = skia_safe::Rect::from_wh(visual.size().0, visual.size().1);
    let area = match bounds {
        Some(bounds) => {
            let pad = frame.spacing * 0.5 + 4.0;
            let outset = bounds.with_outset((pad, pad));
            let mut tight = skia_safe::Rect::from_ltrb(
                outset.left.floor(),
                outset.top.floor(),
                outset.right.ceil(),
                outset.bottom.ceil(),
            );
            if tight.intersect(full) { tight } else { full }
        }
        None => full,
    };
    if drawn_boxes.len() == 1 {
        if let Some(effect) = SHADER_ONE.effect() {
            let b = drawn_boxes[0];
            paint_field_glass_in(canvas, area, effect, AROUND_ONE.effect(), &look, |builder| {
                builder
                    .set_uniform_float("b0", &[b[0] + ROOM, b[1] + ROOM, b[2], b[3]])
                    .ok()?;
                builder.set_uniform_float("r0", &[b[4]]).ok()?;
                Some(())
            });
        }
    } else if let Some(effect) = SHADER.effect() {
        paint_field_glass_in(canvas, area, effect, AROUND.effect(), &look, |builder| {
            let mut radii = [0f32; MAX_SHAPES];
            for (index, radius) in radii.iter_mut().enumerate() {
                let b = drawn_boxes.get(index).copied().unwrap_or([0.0; 5]);
                builder
                    .set_uniform_float(format!("b{index}"), &[b[0] + ROOM, b[1] + ROOM, b[2], b[3]])
                    .ok()?;
                *radius = b[4];
            }
            builder.set_uniform_float("r0", &radii[0..4]).ok()?;
            builder.set_uniform_float("r1", &radii[4..8]).ok()?;
            builder
                .set_uniform_float("count", &[drawn_boxes.len().min(MAX_SHAPES) as f32])
                .ok()?;
            builder.set_uniform_float("k", &[frame.spacing]).ok()?;
            Some(())
        });
    }
    canvas.restore_to_count(restore);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(morphs: &mut Morphs) {
        for _ in 0..2000 {
            if !morphs.step(1.0 / 120.0) {
                break;
            }
        }
    }

    fn keys(morphs: &Morphs) -> Vec<(String, bool, bool)> {
        morphs
            .live
            .iter()
            .map(|live| (live.shape.key.clone(), live.arriving, live.leaving))
            .collect()
    }

    #[test]
    fn a_button_becomes_its_menu_and_back() {
        let back = GroupShape::new("back", 12.0, 12.0, 44.0, 44.0);
        let more = GroupShape::new("more", 304.0, 12.0, 44.0, 44.0).out_of("menu");
        let menu = GroupShape::new("menu", 138.0, 12.0, 210.0, 172.0)
            .radius(22.0)
            .out_of("more");
        let mut morphs = Morphs::default();
        morphs.sync(&[back.clone(), more.clone()], true, false);
        assert!(!morphs.live.iter().any(Live::moving));

        // Open: the menu grows out of the button, which grows into the menu.
        morphs.sync(&[back.clone(), menu.clone()], true, false);
        assert_eq!(
            keys(&morphs),
            vec![
                ("back".into(), false, false),
                ("menu".into(), true, false),
                ("more".into(), false, true)
            ]
        );
        let menu_live = morphs.find("menu").unwrap();
        assert_eq!(menu_live.now(), more.target());
        assert_eq!(menu_live.content_alpha(), 0.0);
        settle(&mut morphs);
        assert_eq!(
            keys(&morphs),
            vec![("back".into(), false, false), ("menu".into(), false, false)]
        );
        assert_eq!(morphs.find("menu").unwrap().content_alpha(), 1.0);

        // Closed again at once, before the button had quite gone into the menu: it comes back out, fading in late.
        morphs.sync(&[back.clone(), menu.clone()], true, false);
        morphs.step(0.1);
        morphs.sync(&[back.clone(), more.clone()], true, false);
        let revived = morphs.find("more").unwrap();
        assert!(revived.arriving && !revived.leaving);
        assert!(revived.content_alpha() < 0.01);
        settle(&mut morphs);
        morphs.sync(&[back.clone(), menu.clone()], true, false);
        settle(&mut morphs);

        // Close: the button grows back out of the menu; what's on it fades in late.
        morphs.sync(&[back.clone(), more.clone()], true, false);
        let more_live = morphs.find("more").unwrap();
        assert!(more_live.arriving);
        assert_eq!(more_live.content_alpha(), 0.0);
        assert!(morphs.find("menu").unwrap().leaving);
        settle(&mut morphs);
        assert_eq!(
            keys(&morphs),
            vec![("back".into(), false, false), ("more".into(), false, false)]
        );
    }

    #[test]
    fn badges_split_and_are_absorbed() {
        let toggle = GroupShape::new("toggle", 100.0, 120.0, 120.0, 44.0);
        let badge = GroupShape::new("badge", 40.0, 20.0, 56.0, 56.0).out_of("toggle");
        let mut morphs = Morphs::default();
        morphs.sync(std::slice::from_ref(&toggle), true, false);
        morphs.sync(&[toggle.clone(), badge.clone()], true, false);
        assert_eq!(morphs.find("badge").unwrap().now(), toggle.target());
        settle(&mut morphs);
        morphs.sync(std::slice::from_ref(&toggle), true, false);
        let leaving = morphs.find("badge").unwrap();
        assert!(leaving.leaving);
        assert_eq!(leaving.aim(), toggle.target());
        settle(&mut morphs);
        assert_eq!(keys(&morphs), vec![("toggle".into(), false, false)]);
    }

    #[test]
    fn reduce_motion_swaps_and_fades() {
        let more = GroupShape::new("more", 304.0, 12.0, 44.0, 44.0).out_of("menu");
        let menu = GroupShape::new("menu", 138.0, 12.0, 210.0, 172.0).out_of("more");
        let mut morphs = Morphs::default();
        morphs.sync(&[more], false, false);
        morphs.sync(std::slice::from_ref(&menu), false, false);
        assert_eq!(keys(&morphs), vec![("menu".into(), false, false)]);
        let live = morphs.find("menu").unwrap();
        assert_eq!(live.now(), menu.target());
        assert!(live.faded.is_some() && live.content_alpha() < 0.5);
    }

    #[test]
    fn mid_morph_resize_keeps_arriving_and_leaving_locked() {
        let button = GroupShape::new("morph-button", 12.0, 12.0, 36.0, 36.0);
        let panel_initial = GroupShape::new("morph-panel", 12.0, 56.0, 320.0, 240.0)
            .radius(16.0)
            .out_of("morph-button");
        let panel_measured = GroupShape::new("morph-panel", 12.0, 56.0, 320.0, 340.0)
            .radius(16.0)
            .out_of("morph-button");
        let mut morphs = Morphs::default();
        morphs.sync(&[button], true, false);
        morphs.sync(&[panel_initial], true, false);
        morphs.step(1.0 / 60.0);
        // Measured panel size arrives on frame 2: arriving and leaving must stay on identical morph springs.
        morphs.sync(&[panel_measured], true, false);
        for _ in 0..20 {
            morphs.step(1.0 / 60.0);
            let arriving = morphs.find("morph-panel").unwrap().now();
            let leaving = morphs.find("morph-button").unwrap().now();
            for (a, b) in arriving.iter().zip(leaving) {
                assert!(
                    (a - b).abs() < 1e-4,
                    "arriving {arriving:?} diverged from leaving {leaving:?}"
                );
            }
        }
    }
}
