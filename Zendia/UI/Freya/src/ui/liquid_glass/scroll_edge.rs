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

use freya::prelude::*;
use skia_safe::canvas::SaveLayerRec;
use std::cell::OnceCell;

use skia_safe::runtime_effect::RuntimeShaderBuilder;
use skia_safe::{ImageFilter, Paint, Point, Rect as SkRect, RuntimeEffect, TileMode, image_filters};

use super::adapt::{Probe, use_probe};
use super::glass::Visual;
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
                canvas.save_layer(&SaveLayerRec::default().bounds(&whole).backdrop(&filter));
                canvas.restore();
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
