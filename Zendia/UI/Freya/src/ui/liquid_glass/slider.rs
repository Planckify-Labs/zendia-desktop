/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! glisse's `Slider`: a track and a white thumb that, held, lifts into a lens showing the track magnified beneath it.
//!
//! Drawn as glisse's DOM paints it (slider.tsx, styles.css `.lg-slider`): the track, cut away under a lifted thumb;
//! the thumb, which frosts what's behind it, with its shadows; inside it the lens, drawing a thicker copy of the
//! track bent through its rim (optics.rs, with the slider's own tuning); and over it the thumb's white face, which
//! fades as it lifts.

use freya::prelude::*;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::{BlendMode, Canvas, Paint, RRect, Rect as SkRect, image_filters};

use super::appearance::use_glass_appearance;
use super::filters;
use super::geometry::Shape;
use super::glass::{Visual, density};
use super::optics::{OpticLayer, Optics, draw_optics};
use super::picture::{GlassBackdrop, try_use_glass_backdrop};
use super::skia::{BoxShadow, paint_box_shadow};
use super::spring::use_spring;
use super::tokens::{GlassTokens, Rgba, rgba, use_glass_tokens};

/// Room around the slider for its thumb's shadow, px.
const ROOM: f32 = 48.0;
/// The slider's height.
const HEIGHT: f32 = 40.0;
/// The native thumb's width, which sets where the value lies under the pointer.
const THUMB: f32 = 36.0;

/// The lifted thumb's lens (slider.tsx `OPTIC`).
const DEPTH: f32 = 0.3;
const BEND: f32 = 2.6;
const DISPERSION: f32 = -0.4;
const BLUR: f32 = 0.3;
const ZOOM: f32 = 1.08;
const RIM: f32 = 0.9;

/// A slider of glass.
#[derive(Clone, PartialEq)]
pub struct GlassSlider {
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    disabled: bool,
    on_change: Option<EventHandler<f32>>,
    key: DiffKey,
}

impl KeyExt for GlassSlider {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl GlassSlider {
    pub fn new(value: f32) -> Self {
        Self {
            value,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            disabled: false,
            on_change: None,
            key: DiffKey::None,
        }
    }

    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Into<EventHandler<f32>>) -> Self {
        self.on_change = Some(handler.into());
        self
    }
}

/// A value snapped to the step from `min` and kept in the range.
fn snap(value: f32, min: f32, max: f32, step: f32) -> f32 {
    let snapped = if step > 0.0 {
        min + ((value - min) / step).round() * step
    } else {
        value
    };
    let places = if step > 0.0 {
        (-(step.log10().floor())).max(0.0) as i32
    } else {
        6
    };
    let factor = 10f32.powi(places + 2);
    ((snapped * factor).round() / factor).clamp(min.min(max), max.max(min))
}

/// A native range's value under the pointer `x` px into a track `width` wide, snapped to `step`.
pub fn value_at(x: f32, width: f32, min: f32, max: f32, step: f32) -> f32 {
    let share = ((x - THUMB / 2.0) / (width - THUMB).max(1.0)).clamp(0.0, 1.0);
    snap(min + share * (max - min), min, max, step)
}

impl Component for GlassSlider {
    fn render(&self) -> impl IntoElement {
        let appearance = use_glass_appearance();
        let tokens = if appearance.increase_contrast {
            use_glass_tokens().contrasted()
        } else {
            use_glass_tokens()
        };
        let backdrop = try_use_glass_backdrop();
        let a11y = use_a11y();
        let focus = use_focus(a11y);
        // A ring round the thumb while it's focused from the keyboard (`:focus-visible`).
        let ring = *focus.read() == Focus::Keyboard;
        let mut width = use_state(|| 0.0f32);
        // The thumb lifts into a lens while held; with Reduce Motion, without overshoot.
        let damping = if appearance.reduce_motion {
            2.0 * 2000f32.sqrt()
        } else {
            80.0
        };
        let mut lift = use_spring(0.0, 2000.0, damping);
        lift.tune(2000.0, damping);
        // Where the press began (the slider's left edge in the window), and how far from the thumb's middle.
        let mut grab = use_state(|| None::<(f32, f32)>);

        let (min, max, step) = (self.min, self.max, self.step);
        let progress = if max > min {
            ((self.value - min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let amount = lift.value();
        let disabled = self.disabled;

        let on_change = self.on_change.clone();
        let emit = move |x: f32, width: f32| {
            if let Some(handler) = &on_change {
                handler.call(value_at(x, width, min, max, step));
            }
        };

        let w = width();
        let canvas = {
            let backdrop = backdrop.clone();
            RenderCallback::new(move |ctx| {
                let scale_factor = ctx.scale_factor;
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    let count = canvas.save();
                    canvas.translate((ROOM, ROOM));
                    super::skia::snap(canvas);
                    paint_slider(
                        canvas,
                        scale_factor,
                        w,
                        progress,
                        amount,
                        ring,
                        &tokens,
                        backdrop.as_ref(),
                    );
                    canvas.restore_to_count(count);
                }
            })
        };

        let emit_down = emit.clone();
        // A range's keys: the arrows a step, Page Up and Down a tenth of the range or a step, Home and End the ends.
        let value = self.value;
        let on_key = self.on_change.clone();
        let on_key_down = move |event: Event<KeyboardEventData>| {
            let big = ((max - min) / 10.0).max(step);
            let next = match &event.key {
                Key::Named(NamedKey::ArrowLeft) | Key::Named(NamedKey::ArrowDown) => value - step,
                Key::Named(NamedKey::ArrowRight) | Key::Named(NamedKey::ArrowUp) => value + step,
                Key::Named(NamedKey::PageDown) => value - big,
                Key::Named(NamedKey::PageUp) => value + big,
                Key::Named(NamedKey::Home) => min,
                Key::Named(NamedKey::End) => max,
                _ => return,
            };
            event.stop_propagation();
            let next = snap(next, min, max, step);
            if let (Some(handler), true) = (&on_key, next != value) {
                handler.call(next);
            }
        };
        rect()
            .a11y_id(a11y)
            .a11y_focusable(!disabled)
            .a11y_role(AccessibilityRole::Slider)
            .width(Size::fill())
            .height(Size::px(HEIGHT))
            .opacity(if disabled { 0.35 } else { 1.0 })
            .on_sized(move |event: Event<SizedEventData>| {
                let next = event.area.width();
                if *width.peek() != next {
                    width.set(next);
                }
            })
            .maybe(!disabled, |element| {
                element
                    .on_key_down(on_key_down)
                    .on_pointer_down(move |event: Event<PointerEventData>| {
                        a11y.request_focus();
                        let local = event.element_location();
                        let global = event.global_location();
                        let x = local.x as f32;
                        let width = *width.peek();
                        // Pressed on the thumb, a range keeps its value and drags the thumb from where it was held.
                        let middle = THUMB / 2.0 + progress * (width - THUMB);
                        let offset = if (x - middle).abs() <= THUMB / 2.0 {
                            x - middle
                        } else {
                            0.0
                        };
                        grab.set(Some((global.x as f32 - x, offset)));
                        lift.set(1.0, false, None);
                        if offset == 0.0 {
                            emit_down(x, width);
                        }
                    })
                    .on_global_pointer_move(move |event: Event<PointerEventData>| {
                        if let Some((left, offset)) = *grab.peek() {
                            emit(event.global_location().x as f32 - left - offset, *width.peek());
                        }
                    })
                    .on_global_pointer_up(move |_: Event<PointerEventData>| {
                        if grab.peek().is_some() {
                            grab.set(None);
                            lift.set(0.0, false, None);
                        }
                    })
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(-ROOM).top(-ROOM))
                    // The room around it is drawn on, never pressed (`pointer-events: none`).
                    .interactive(false)
                    .width(Size::px(w + 2.0 * ROOM))
                    .height(Size::px(HEIGHT + 2.0 * ROOM))
                    .background(Fill::Callback(canvas)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The magnified track's fill width (`.lg-slider-magnified .lg-slider-fill`): it gives way, within a few px of either
/// end, from the middle of the thumb to the end of the track.
fn magnified_fill(width: f32, progress: f32) -> f32 {
    let travel = (width - THUMB) * progress;
    travel + (18.0f32).min(travel * 4.0) + (18.0 - (width - THUMB - travel) * 4.0).max(0.0)
}

/// Paints the slider, `width` px wide, with its top left at the canvas's origin.
#[allow(clippy::too_many_arguments)]
pub fn paint_slider(
    canvas: &Canvas,
    scale_factor: f64,
    width: f32,
    progress: f32,
    lift: f32,
    ring: bool,
    tokens: &GlassTokens,
    backdrop: Option<&GlassBackdrop>,
) {
    if width <= 0.0 {
        return;
    }
    let lifted = lift.clamp(0.0, 1.0);
    let settled = 1.0 - lifted;
    let active = lift > 0.01;
    let scale = 0.6 + 0.4 * lift;

    // The thumb: 60 by 40, from 12px before the native thumb's left, scaled about its middle.
    let left = (width - THUMB) * progress - 12.0;
    let centre = (left + 30.0, 20.0);
    let thumb = SkRect::from_xywh(
        centre.0 - 30.0 * scale,
        centre.1 - 20.0 * scale,
        60.0 * scale,
        40.0 * scale,
    );

    // The track, cut away under a lifted thumb, which shows its own copy.
    let track = SkRect::from_xywh(0.0, 17.0, width, 6.0);
    let fill = SkRect::from_xywh(0.0, 17.0, (width - THUMB) * progress + 18.0, 6.0);
    let count = canvas.save_layer(&SaveLayerRec::default());
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(tokens.rail.sk());
    canvas.draw_rrect(RRect::new_rect_xy(track, 3.0, 3.0), &paint);
    paint.set_color(tokens.fill.sk());
    canvas.draw_rrect(RRect::new_rect_xy(fill, 3.0, 3.0), &paint);
    if active {
        let mut hole = Paint::default();
        hole.set_anti_alias(true);
        hole.set_blend_mode(BlendMode::DstOut);
        let radius = thumb.width().min(thumb.height()) / 2.0;
        canvas.draw_rrect(RRect::new_rect_xy(thumb, radius, radius), &hole);
    }
    canvas.restore_to_count(count);

    // The thumb, in its own px, scaled about its middle.
    let count = canvas.save();
    canvas.translate(centre);
    canvas.scale((scale, scale));
    canvas.translate((-30.0, -20.0));
    let own = RRect::new_rect_xy(SkRect::from_wh(60.0, 40.0), 20.0, 20.0);
    // `outline: 2px solid var(--lg-ring); outline-offset: 3px`, which scales with the thumb.
    if ring {
        let mut outline = Paint::default();
        outline.set_anti_alias(true);
        outline.set_style(skia_safe::PaintStyle::Stroke);
        outline.set_stroke_width(2.0);
        outline.set_color(tokens.ring.sk());
        canvas.draw_rrect(
            RRect::new_rect_xy(SkRect::from_wh(60.0, 40.0).with_outset((4.0, 4.0)), 24.0, 24.0),
            &outline,
        );
    }
    paint_box_shadow(
        canvas,
        &own,
        &BoxShadow::new(0.0, 6.0, 24.0, 0.0, rgba(0.0, 0.0, 0.0, 0.2), false),
    );
    canvas.clip_rrect(own, skia_safe::ClipOp::Intersect, true);

    // At rest its white face covers it whole: what's under the face can't be seen, and isn't drawn.
    let covered = lifted <= 0.0;
    // It frosts what's behind it: blur(2px settled, its frost lifted) brightness() saturate(1.5).
    let blur = 2.0 * settled + 0.5 * lifted;
    let frost = image_filters::blur((blur.max(0.01), blur.max(0.01)), skia_safe::TileMode::Clamp, None, None);
    if let (false, Some(filter)) = (covered, filters::finish(1.0 + 0.15 * settled, 1.5, frost)) {
        let bounds = SkRect::from_wh(60.0, 40.0);
        canvas.save_layer(&SaveLayerRec::default().bounds(&bounds).backdrop(&filter));
        canvas.restore();
    }
    for shadow in (!covered)
        .then_some([
            BoxShadow::new(0.0, 0.0, 0.0, 1.5, rgba(255.0, 255.0, 255.0, 0.5), true),
            BoxShadow::new(0.0, 2.0, 1.0, 0.0, rgba(255.0, 255.0, 255.0, 0.45), true),
            BoxShadow::new(2.0, 7.0, 24.0, 0.0, rgba(0.0, 0.0, 0.0, 0.09), true),
            BoxShadow::new(-2.0, -7.0, 24.0, 0.0, rgba(255.0, 255.0, 255.0, 0.16), true),
        ])
        .into_iter()
        .flatten()
    {
        paint_box_shadow(canvas, &own, &shadow);
    }

    // The lens: the track again, thicker as if magnified, bent through the thumb's rim.
    if active {
        let visual = Visual::of(canvas, 60.0, 40.0, scale_factor);
        let at = visual.size();
        let restore = visual.enter(canvas);
        let thickness = 8.0 * (0.6 + 0.4 * lifted);
        let magnified = SkRect::from_xywh(0.0, 20.0 - thickness / 2.0, width, thickness);
        let magnified_fill = SkRect::from_xywh(0.0, magnified.top, magnified_fill(width, progress), thickness);
        let layer = |rect: SkRect, colour: Rgba| OpticLayer {
            center: (rect.center_x() - thumb.left, rect.center_y() - thumb.top),
            half: (rect.width() / 2.0, rect.height() / 2.0),
            radius: (rect.width() / 2.0).min(rect.height() / 2.0),
            exponent: 2.0,
            paint: colour.unit(),
        };
        let shape = Shape::capsule(60.0, 40.0);
        let depth = DEPTH * shape.shorter() / 2.0;
        let optics = Optics {
            shape,
            drawn: at,
            depth,
            bend: BEND * depth,
            dispersion: DISPERSION,
            blur: BLUR,
            zoom: ZOOM,
            saturation: 1.5,
            gain: 1.0,
            rim: RIM,
            tint: [0.0, 0.0, 0.0, 0.0],
            layers: vec![layer(magnified, tokens.rail), layer(magnified_fill, tokens.fill)],
            density: density(scale_factor),
            field: None,
        };
        let behind = backdrop.and_then(|backdrop| super::glass::backdrop_under(Some(backdrop), &visual));
        draw_optics(
            canvas,
            &optics,
            behind.as_ref().map(|(picture, placed)| (&**picture, *placed)),
        );
        canvas.restore_to_count(restore);
    }

    // Its white face, fading as it lifts.
    let mut face = Paint::default();
    face.set_anti_alias(true);
    face.set_color(skia_safe::Color::WHITE);
    face.set_alpha_f(1.0 - 0.95 * lifted);
    canvas.draw_rrect(own, &face);
    canvas.restore_to_count(count);
}
