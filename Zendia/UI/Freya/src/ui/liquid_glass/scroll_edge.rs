/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The scroll edge effect: where content scrolls under a floating bar, it gives way, so the bar's glass and what's on
//! it stay legible (WWDC25 219, 356).
//!
//! - **Soft** (the default): content softens and dissolves into the background towards the bar.
//! - **Hard**: a uniform frosted band, ending in a hairline; for toolbars with pinned headers (column titles), as on
//!   macOS, and the band Apple added under floating bars in iOS and macOS 27.
//! - Over dark content the effect dims instead of whitening.
//!
//! One per edge of a scroll view, only where something floats over it, never stacked. Lay it absolutely over the
//! scrolling content, under the bar, as tall as the bar plus the distance the effect fades over, and set
//! [`ScrollEdge::amount`] from how far the content has scrolled under (0 at rest, when nothing is under the bar).

use std::any::Any;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::rc::Rc;

use freya::prelude::*;
use freya_core::data::{AccessibilityData, EffectData, LayoutData, StyleState, TextStyleData};
use freya_core::diff_key::DiffKey;
use freya_core::element::{ClipContext, ElementExt, EventHandlers, EventMeasurementContext, RenderContext};
use freya_core::layers::Layer;
use freya_core::tree::DiffModifies;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::runtime_effect::RuntimeShaderBuilder;
use skia_safe::{ClipOp, Color4f, ImageFilter, Paint, Point, Rect as SkRect, RuntimeEffect, TileMode, image_filters};

use super::adapt::{Probe, use_probe};
use super::glass::Visual;
use super::skia::linear;
use super::spring::{EASE, Transition, use_transition};
use super::tokens::{Rgba, rgb};

/// The two scroll edge effects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollEdgeStyle {
    #[default]
    Soft,
    Hard,
}

/// Which edge of the scroll view the bar floats over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScrollEdgeSide {
    #[default]
    Top,
    Bottom,
}

/// The effect under one floating bar.
#[derive(Clone, PartialEq)]
pub struct ScrollEdge {
    side: ScrollEdgeSide,
    style: ScrollEdgeStyle,
    background: Rgba,
    line: Rgba,
    amount: f32,
    band: f32,
}

impl ScrollEdge {
    /// The effect at `side`, dissolving into `background` (the scroll view's own colour).
    pub fn new(side: ScrollEdgeSide, background: Rgba) -> Self {
        Self {
            side,
            style: ScrollEdgeStyle::Soft,
            background,
            line: rgb(0.0, 0.0, 0.0).with_alpha(0.1),
            amount: 1.0,
            band: 0.0,
        }
    }

    pub fn style(mut self, style: ScrollEdgeStyle) -> Self {
        self.style = style;
        self
    }

    /// The hard edge's hairline.
    pub fn line(mut self, line: Rgba) -> Self {
        self.line = line;
        self
    }

    /// How much content is under the bar: 0 none (the effect is off), 1 fully.
    pub fn amount(mut self, amount: f32) -> Self {
        self.amount = amount.clamp(0.0, 1.0);
        self
    }

    /// For the hard edge: how tall the uniform band is, px (the rest of its height is left alone). 0 is all of it.
    pub fn band(mut self, band: f32) -> Self {
        self.band = band.max(0.0);
        self
    }
}

/// How much the effect dims rather than whitens: over dark content, it dims.
fn dims(light: f32) -> f32 {
    ((0.5 - light) / 0.2).clamp(0.0, 1.0)
}

impl Component for ScrollEdge {
    fn render(&self) -> impl IntoElement {
        let (probe, reading) = use_probe(self.amount > 0.0);
        let mut dark: Transition = use_transition(0.0);
        if let Some(reading) = reading {
            let to = dims(reading.light);
            if (dark.target() - to).abs() > 0.05 {
                dark.set(to, 0.25, EASE);
            }
        }
        let paint = EdgePaint {
            side: self.side,
            style: self.style,
            background: self.background,
            line: self.line,
            amount: self.amount,
            band: self.band,
            dark: dark.value(),
        };
        let callback = RenderCallback::new(move |ctx| {
            let scale_factor = ctx.scale_factor;
            let size = (ctx.size.width, ctx.size.height);
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_edge(canvas, scale_factor, size, &paint, &probe);
            }
        });
        rect()
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(false)
            .background(Fill::Callback(callback))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct EdgePaint {
    side: ScrollEdgeSide,
    style: ScrollEdgeStyle,
    background: Rgba,
    line: Rgba,
    amount: f32,
    band: f32,
    dark: f32,
}

fn paint_edge(
    canvas: &skia_safe::Canvas,
    scale_factor: f64,
    (width, height): (f32, f32),
    edge: &EdgePaint,
    probe: &Probe,
) {
    if width <= 0.0 || height <= 0.0 {
        return;
    }
    let visual = Visual::of(canvas, width, height, scale_factor);
    probe.measure(canvas, visual.device);
    if edge.amount <= 0.0 {
        return;
    }
    let amount = edge.amount;
    // Whitening into the background, or dimming over dark content.
    let shade = edge.background.mix(1.0 - edge.dark, rgb(0.0, 0.0, 0.0));
    let (near, far) = match edge.side {
        ScrollEdgeSide::Top => (Point::new(0.0, 0.0), Point::new(0.0, height)),
        ScrollEdgeSide::Bottom => (Point::new(0.0, height), Point::new(0.0, 0.0)),
    };
    let whole = SkRect::from_wh(width, height);
    match edge.style {
        ScrollEdgeStyle::Soft => {
            // Softer and fainter the nearer the bar, decided pixel by pixel: light content dissolves into the
            // background, dark content dims, so a page mixing both gets no grey haze over either.
            let blur = image_filters::blur((6.0 * amount, 6.0 * amount), TileMode::Clamp, None, None);
            let filter = soft_filter(edge, near.y, far.y, blur);
            if let Some(filter) = filter {
                let count = canvas.save();
                canvas.clip_rect(whole, None, true);
                canvas.save_layer(&SaveLayerRec::default().bounds(&whole).backdrop(&filter));
                canvas.restore_to_count(count);
            }
        }
        ScrollEdgeStyle::Hard => {
            let band = if edge.band > 0.0 { edge.band.min(height) } else { height };
            let area = match edge.side {
                ScrollEdgeSide::Top => SkRect::from_wh(width, band),
                ScrollEdgeSide::Bottom => SkRect::from_xywh(0.0, height - band, width, band),
            };
            if let Some(blur) = image_filters::blur((12.0 * amount, 12.0 * amount), TileMode::Clamp, None, None) {
                // A layer's bounds are only a hint to Skia: without the clip the backdrop is frosted over the whole
                // callback, not only the band.
                let count = canvas.save();
                canvas.clip_rect(area, None, true);
                canvas.save_layer(&SaveLayerRec::default().bounds(&area).backdrop(&blur));
                canvas.restore_to_count(count);
            }
            let mut paint = Paint::default();
            paint.set_anti_alias(true);
            paint.set_color(shade.with_alpha((0.82 - 0.3 * edge.dark) * amount).sk());
            canvas.draw_rect(area, &paint);
            let y = match edge.side {
                ScrollEdgeSide::Top => area.bottom - 0.5,
                ScrollEdgeSide::Bottom => area.top + 0.5,
            };
            let line = edge
                .line
                .mix(1.0 - edge.dark, rgb(255.0, 255.0, 255.0).with_alpha(0.12));
            paint.set_color(line.fade(amount).sk());
            paint.set_style(skia_safe::PaintStyle::Stroke);
            paint.set_stroke_width(1.0);
            canvas.draw_line((0.0, y), (width, y), &paint);
        }
    }
}

const SOFT: &str = r#"
uniform shader content;
uniform float3 background;
uniform float near;
uniform float far;
uniform float amount;

half4 main(float2 p) {
  half4 c = content.eval(p);
  float along = clamp((p.y - near) / (far - near), 0.0, 1.0);
  // Full at the bar, holding a little, then easing out.
  float s = along < 0.4 ? 1.0 - 0.3 * (along / 0.4) : 0.7 * (1.0 - smoothstep(0.4, 1.0, along));
  float alpha = clamp(s * amount, 0.0, 1.0);
  float light = dot(c.rgb, half3(0.2126, 0.7152, 0.0722));
  float dark = 1.0 - smoothstep(0.22, 0.55, light);
  float3 target = mix(background, float3(0.0), dark);
  float strength = mix(0.9, 0.5, dark);
  float3 shown = mix(c.rgb, target, strength);
  return half4(half3(shown * alpha), alpha);
}
"#;

thread_local! {
    static SOFT_EFFECT: OnceCell<Option<RuntimeEffect>> = const { OnceCell::new() };
}

/// Builds a vertical alpha-mask gradient shader over `[top_y, bottom_y]` (physical px) that smoothly dissolves
/// children from `0%` alpha at the clipped top/bottom boundaries to `100%` alpha inside.
fn soft_clip_alpha_shader(top_y: f32, bottom_y: f32, top_px: f32, bottom_px: f32) -> Option<skia_safe::Shader> {
    let height = (bottom_y - top_y).max(1.0);
    let top_px = top_px.clamp(0.0, height * 0.45);
    let bottom_px = bottom_px.clamp(0.0, height * 0.45);
    if top_px <= 0.5 && bottom_px <= 0.5 {
        return None;
    }

    let stop_color = |a: f32| Color4f::new(1.0, 1.0, 1.0, a);
    let mut colors: Vec<Color4f> = Vec::with_capacity(10);
    let mut stops: Vec<f32> = Vec::with_capacity(10);

    // Smooth cubic ease-in-out curve avoids any visible knee where the fade reaches full opacity.
    const CURVE: [(f32, f32); 5] = [(0.0, 0.0), (0.25, 0.16), (0.5, 0.50), (0.75, 0.84), (1.0, 1.0)];

    if top_px > 0.5 {
        let t = (top_px / height).clamp(0.0, 0.48);
        for (frac, a) in CURVE {
            stops.push(t * frac);
            colors.push(stop_color(a));
        }
    } else {
        stops.push(0.0);
        colors.push(stop_color(1.0));
    }

    if bottom_px > 0.5 {
        let b = (bottom_px / height).clamp(0.0, 0.48);
        let start = (1.0 - b).max(*stops.last().unwrap_or(&0.0));
        let span = (1.0 - start).max(0.0);
        for (frac, a) in CURVE {
            stops.push((start + span * frac).clamp(0.0, 1.0));
            colors.push(stop_color(1.0 - a));
        }
    } else {
        stops.push(1.0);
        colors.push(stop_color(1.0));
    }

    linear((0.0, top_y), (0.0, bottom_y), &colors, &stops)
}

/// Custom Freya clipping container that applies both rounded-rect clipping AND a hardware Skia `clip_shader`
/// vertical alpha-mask feather to every child inside it.
///
/// Because `clip_shader` fades the alpha of scrolling content directly to `0.0` at the top/bottom boundaries without
/// painting any tinted overlay, the live translucent Liquid Glass behind the list shows through seamlessly with zero
/// color mismatch or stiff horizontal seam.
#[derive(Clone, PartialEq)]
struct SoftClipElement {
    layout: LayoutData,
    style: StyleState,
    effect: EffectData,
    text_style_data: TextStyleData,
    accessibility: AccessibilityData,
    event_handlers: EventHandlers,
    relative_layer: Layer,
    top_fade: f32,
    bottom_fade: f32,
}

impl Default for SoftClipElement {
    fn default() -> Self {
        let mut accessibility = AccessibilityData::default();
        accessibility.builder.set_role(AccessibilityRole::GenericContainer);
        Self {
            layout: LayoutData::default(),
            style: StyleState::default(),
            effect: EffectData {
                overflow: Overflow::Clip,
                ..EffectData::default()
            },
            text_style_data: TextStyleData::default(),
            accessibility,
            event_handlers: EventHandlers::default(),
            relative_layer: Layer::default(),
            top_fade: 0.0,
            bottom_fade: 0.0,
        }
    }
}

impl ElementExt for SoftClipElement {
    fn changed(&self, other: &Rc<dyn ElementExt>) -> bool {
        let Some(other) = (other.as_ref() as &dyn Any).downcast_ref::<Self>() else {
            return true;
        };
        self != other
    }

    fn diff(&self, other: &Rc<dyn ElementExt>) -> DiffModifies {
        let Some(other) = (other.as_ref() as &dyn Any).downcast_ref::<Self>() else {
            return DiffModifies::all();
        };
        let mut diff = DiffModifies::empty();
        if self.style != other.style
            || (self.top_fade - other.top_fade).abs() > 0.25
            || (self.bottom_fade - other.bottom_fade).abs() > 0.25
        {
            diff.insert(DiffModifies::STYLE);
        }
        if self.effect != other.effect {
            diff.insert(DiffModifies::EFFECT);
        }
        if !self.layout.self_layout_eq(&other.layout.layout) {
            diff.insert(DiffModifies::STYLE);
            diff.insert(DiffModifies::LAYOUT);
        }
        if !self.layout.inner_layout_eq(&other.layout.layout) {
            diff.insert(DiffModifies::STYLE);
            diff.insert(DiffModifies::INNER_LAYOUT);
        }
        if self.accessibility != other.accessibility {
            diff.insert(DiffModifies::ACCESSIBILITY);
        }
        if self.relative_layer != other.relative_layer {
            diff.insert(DiffModifies::LAYER);
        }
        if self.event_handlers != other.event_handlers {
            diff.insert(DiffModifies::EVENT_HANDLERS);
        }
        if self.text_style_data != other.text_style_data {
            diff.insert(DiffModifies::TEXT_STYLE);
        }
        diff
    }

    fn layout(&'_ self) -> Cow<'_, LayoutData> {
        Cow::Borrowed(&self.layout)
    }

    fn effect(&'_ self) -> Option<Cow<'_, EffectData>> {
        Some(Cow::Borrowed(&self.effect))
    }

    fn style(&'_ self) -> Cow<'_, StyleState> {
        Cow::Borrowed(&self.style)
    }

    fn text_style(&'_ self) -> Cow<'_, TextStyleData> {
        Cow::Borrowed(&self.text_style_data)
    }

    fn accessibility(&'_ self) -> Cow<'_, AccessibilityData> {
        Cow::Borrowed(&self.accessibility)
    }

    fn layer(&self) -> Layer {
        self.relative_layer
    }

    fn events_handlers(&'_ self) -> Option<Cow<'_, EventHandlers>> {
        Some(Cow::Borrowed(&self.event_handlers))
    }

    fn is_point_inside(&self, context: EventMeasurementContext) -> bool {
        let area = context.layout_node.visible_area();
        let cursor = context.cursor.to_f32();
        let local_area = freya::prelude::Area::new((0.0, 0.0).into(), area.size);
        let rounded_rect = self.render_rect(&local_area, context.scale_factor as f32);
        let local_x = cursor.x - area.min_x();
        let local_y = cursor.y - area.min_y();
        rounded_rect.contains(SkRect::new(local_x, local_y, local_x.next_up(), local_y.next_up()))
    }

    fn clip(&self, context: ClipContext) {
        let area = context.visible_area;
        let scale = context.scale_factor as f32;
        let rounded_rect = self.render_rect(area, scale);
        context.canvas.clip_rrect(rounded_rect, ClipOp::Intersect, true);

        if let Some(shader) = soft_clip_alpha_shader(
            area.min_y(),
            area.max_y(),
            self.top_fade * scale,
            self.bottom_fade * scale,
        ) {
            context.canvas.clip_shader(shader, ClipOp::Intersect);
        }
    }

    fn render(&self, _context: RenderContext) {}
}

/// Builder for [`SoftClipElement`]: a container that clips children with a smooth vertical alpha feather at its top
/// and/or bottom edges (true `mask-image`-style fade directly over Liquid Glass).
#[derive(Default, Clone)]
pub struct SoftClip {
    element: SoftClipElement,
    elements: Vec<Element>,
    key: DiffKey,
}

impl SoftClip {
    pub fn new() -> Self {
        Self::default()
    }

    /// Logical height (px) of the top alpha feather (`0.0` disables the top fade).
    pub fn top_fade(mut self, px: f32) -> Self {
        self.element.top_fade = px.max(0.0);
        self
    }

    /// Logical height (px) of the bottom alpha feather (`0.0` disables the bottom fade).
    pub fn bottom_fade(mut self, px: f32) -> Self {
        self.element.bottom_fade = px.max(0.0);
        self
    }
}

impl ChildrenExt for SoftClip {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.elements
    }
}

impl KeyExt for SoftClip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl EventHandlersExt for SoftClip {
    fn event_handlers_mut(&mut self) -> &mut EventHandlers {
        &mut self.element.event_handlers
    }
}

impl StyleExt for SoftClip {
    fn style_mut(&mut self) -> &mut StyleState {
        &mut self.element.style
    }
}

impl DecorationExt for SoftClip {}

impl LayoutExt for SoftClip {
    fn layout_mut(&mut self) -> &mut LayoutData {
        &mut self.element.layout
    }
}

impl ContainerExt for SoftClip {}
impl ContainerWithContentExt for SoftClip {}

/// How far a list's soft edges reach over what scrolls in it.
pub const SOFT_EDGE: f32 = 28.0;
/// How much must have scrolled past an edge for it to be fully soft.
const SOFT_EDGE_RAMP: f32 = 20.0;

/// How far an edge reaches with `hidden` px scrolled past it: nothing at rest, so a list that fits has clean edges.
pub fn soft_edge(hidden: f32) -> f32 {
    SOFT_EDGE * (hidden / SOFT_EDGE_RAMP).clamp(0.0, 1.0)
}

/// A scroll view whose content dissolves at its top and bottom while there is more past them, as the tab list's does.
/// It takes the place of a line under a bar. `inside` is the `ScrollView` that `controller` drives; only this
/// component renders again as it scrolls.
#[derive(Clone, PartialEq)]
pub struct SoftScroll {
    pub controller: ScrollController,
    pub inside: Element,
}

impl Component for SoftScroll {
    fn render(&self) -> impl IntoElement {
        let above = (-self.controller.position().y).max(0.0);
        let below = self
            .controller
            .bounds
            .read()
            .map_or(0.0, |(content, view)| content.height - view.height - above);
        SoftClip::new()
            .width(Size::fill())
            .height(Size::fill())
            .top_fade(soft_edge(above))
            .bottom_fade(soft_edge(below))
            .child(self.inside.clone())
    }
}

impl From<SoftClip> for Element {
    fn from(value: SoftClip) -> Self {
        Element::Element {
            key: value.key,
            element: Rc::new(value.element),
            elements: value.elements,
        }
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn a_soft_edge_grows_with_what_is_past_it() {
        assert_eq!(soft_edge(-3.0), 0.0);
        assert_eq!(soft_edge(0.0), 0.0);
        assert_eq!(soft_edge(10.0), SOFT_EDGE / 2.0);
        assert_eq!(soft_edge(500.0), SOFT_EDGE);
    }

    #[test]
    fn scroll_edge_shaders_compile() {
        assert!(
            RuntimeEffect::make_for_shader(SOFT, None).is_ok(),
            "SOFT scroll edge shader must compile"
        );
        assert!(soft_clip_alpha_shader(0.0, 200.0, 0.0, 0.0).is_none());
        assert!(soft_clip_alpha_shader(0.0, 200.0, 28.0, 28.0).is_some());
    }
}

/// The soft edge as a backdrop filter over `blurred` content, fading from `near` (the bar's side) to `far`, local px.
fn soft_filter(edge: &EdgePaint, near: f32, far: f32, blurred: Option<ImageFilter>) -> Option<ImageFilter> {
    SOFT_EFFECT.with(|cell| {
        let effect = cell
            .get_or_init(|| match RuntimeEffect::make_for_shader(SOFT, None) {
                Ok(effect) => Some(effect),
                Err(error) => {
                    eprintln!("liquid glass: scroll edge shader failed to compile: {error}");
                    None
                }
            })
            .clone()?;
        let mut builder = RuntimeShaderBuilder::new(effect);
        let [r, g, b, _] = edge.background.unit();
        builder.set_uniform_float("background", &[r, g, b]).ok()?;
        builder.set_uniform_float("near", &[near]).ok()?;
        builder.set_uniform_float("far", &[far]).ok()?;
        builder.set_uniform_float("amount", &[edge.amount]).ok()?;
        image_filters::runtime_shader(&builder, "content", blurred)
    })
}
