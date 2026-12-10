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
//!
//! On top of glisse, Apple's slider physics (LiquidGlassMotion.md): the thumb keeps its momentum when let go, gliding
//! on to where a throw comes to rest; it stretches with its speed and squashes as it stops; and pulled past an end it
//! rubber-bands and springs back.

use freya::prelude::*;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::{BlendMode, Canvas, Paint, RRect, Rect as SkRect, image_filters};

use super::appearance::use_glass_appearance;
use super::filters;
use super::geometry::Shape;
use super::glass::{Visual, density};
use super::motion::{DECELERATION_FAST, VelocityTracker, project, rubber_clamp, tokens as feel};
use super::optics::{OpticLayer, Optics, draw_optics};
use super::picture::{GlassBackdrop, try_use_glass_backdrop};
use super::skia::{BoxShadow, paint_box_shadow};
use super::spring::use_spring_spec;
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
    /// Drawn this many times glisse's size (1.0: 40 px tall, a 60 by 40 thumb): smaller for compact surfaces such as
    /// the Picture-in-Picture window, with the same look, physics and lens.
    scale: f32,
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
            scale: 1.0,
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

    /// Draws the slider `scale` times its size (see [`GlassSlider::scale`]'s field).
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale.clamp(0.25, 2.0);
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
    snap(min + share_at(x, width).clamp(0.0, 1.0) * (max - min), min, max, step)
}

/// How far along the track the pointer `x` px into it is, 0 to 1 within the track, beyond it outside.
fn share_at(x: f32, width: f32) -> f32 {
    (x - THUMB / 2.0) / (width - THUMB).max(1.0)
}

/// A press or drag on the slider.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grab {
    /// The slider's left edge in the window.
    left: f32,
    /// How far from the thumb's middle it was held.
    offset: f32,
    tracker: VelocityTracker,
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
        let motion = !appearance.reduce_motion;
        // The thumb lifts into a lens while held; with Reduce Motion, without overshoot.
        let lift_spec = feel::THUMB_LIFT.motion(!motion);
        let mut lift = use_spring_spec(0.0, lift_spec);
        lift.spec(lift_spec);
        let mut grab = use_state(|| None::<Grab>);

        let (min, max, step) = (self.min, self.max, self.step);
        let progress = if max > min {
            ((self.value - min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let amount = lift.value();
        let disabled = self.disabled;
        // Everything below is in the slider's own units (glisse's size); `k` turns them into px.
        let k = self.scale;
        let shown_width = width();
        let w = shown_width / k;
        let travel = (w - THUMB).max(1.0);

        // Where the thumb is shown, as a share of the track: it follows the pointer on a spring stiff enough to feel
        // attached, so it has a speed to stretch with and to carry on with when let go.
        let mut shown = use_spring_spec(progress, feel::FOLLOW);
        shown.jelly(motion.then_some(feel::JELLY), travel);
        // A value from outside (the keys, or the page) slides the thumb there.
        if grab.peek().is_none() && shown.peek().target != progress {
            shown.spec(feel::SELECT.motion(!motion));
            shown.set(progress, !motion, None);
        }
        let place = shown.value();
        let stretch = shown.stretch();

        let on_change = self.on_change.clone();
        let emit = move |share: f32| {
            if let Some(handler) = &on_change {
                handler.call(snap(min + share.clamp(0.0, 1.0) * (max - min), min, max, step));
            }
        };
        // The thumb follows the pointer at `share` along the track, rubber-banding past the ends.
        let mut follow = move |share: f32| {
            let held = if motion {
                rubber_clamp(share, 0.0, 1.0, THUMB / 2.0 / travel)
            } else {
                share.clamp(0.0, 1.0)
            };
            shown.spec(feel::FOLLOW);
            shown.set(held, !motion, None);
        };
        let canvas = {
            let backdrop = backdrop.clone();
            RenderCallback::new(move |ctx| {
                let scale_factor = ctx.scale_factor;
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    let count = canvas.save();
                    canvas.translate((ROOM * k, ROOM * k));
                    canvas.scale((k, k));
                    super::skia::snap(canvas);
                    paint_slider(
                        canvas,
                        scale_factor,
                        w,
                        place,
                        stretch,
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
        let emit_up = emit.clone();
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
            .height(Size::px(HEIGHT * k))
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
                        let x = local.x as f32 / k;
                        let width = *width.peek() / k;
                        // Pressed on the thumb, a range keeps its value and drags the thumb from where it was held
                        // (where it's shown: it may still be gliding).
                        let middle = THUMB / 2.0 + shown.peek().value.clamp(0.0, 1.0) * (width - THUMB);
                        let offset = if (x - middle).abs() <= THUMB / 2.0 {
                            x - middle
                        } else {
                            0.0
                        };
                        let mut tracker = VelocityTracker::default();
                        tracker.add(global.x as f32, global.y as f32);
                        grab.set(Some(Grab {
                            left: global.x as f32 - local.x as f32,
                            offset,
                            tracker,
                        }));
                        lift.set(1.0, false, None);
                        if offset == 0.0 {
                            let share = share_at(x, width);
                            follow(share);
                            emit_down(share);
                        }
                    })
                    .on_global_pointer_move(move |event: Event<PointerEventData>| {
                        let Some(mut now) = *grab.peek() else {
                            return;
                        };
                        let global = event.global_location();
                        now.tracker.add(global.x as f32, global.y as f32);
                        grab.set(Some(now));
                        let share = share_at((global.x as f32 - now.left) / k - now.offset, *width.peek() / k);
                        follow(share);
                        emit(share);
                    })
                    .on_global_pointer_up(move |event: Event<PointerEventData>| {
                        let Some(mut now) = *grab.peek() else {
                            return;
                        };
                        let global = event.global_location();
                        let thrown = now.tracker.release(global.x as f32, global.y as f32).0 / k;
                        grab.set(None);
                        lift.set(0.0, false, None);
                        let travel = (*width.peek() / k - THUMB).max(1.0);
                        let pulled = share_at((global.x as f32 - now.left) / k - now.offset, *width.peek() / k);
                        let at = pulled.clamp(0.0, 1.0);
                        // It keeps its momentum: on to where the throw would come to rest, as a small control slows.
                        let velocity = if motion { thrown / travel } else { 0.0 };
                        let rest = (at + project(velocity, DECELERATION_FAST)).clamp(0.0, 1.0);
                        let value = snap(min + rest * (max - min), min, max, step);
                        let target = if max > min { (value - min) / (max - min) } else { 0.0 };
                        // Pulled past an end, it springs back with a bounce; otherwise it glides to rest.
                        let spring = if pulled < 0.0 || pulled > 1.0 {
                            feel::REBOUND
                        } else {
                            feel::GLIDE
                        };
                        shown.spec(spring.motion(!motion));
                        shown.set(target, !motion, motion.then_some(velocity));
                        emit_up(rest);
                    })
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(-ROOM * k).top(-ROOM * k))
                    // The room around it is drawn on, never pressed (`pointer-events: none`).
                    .interactive(false)
                    .width(Size::px(shown_width + 2.0 * ROOM * k))
                    .height(Size::px((HEIGHT + 2.0 * ROOM) * k))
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

/// Paints the slider, `width` px wide, with its top left at the canvas's origin: the thumb at `place` along the track
/// (a little past either end while pulled there), stretched along the track by `stretch`.
#[allow(clippy::too_many_arguments)]
pub fn paint_slider(
    canvas: &Canvas,
    scale_factor: f64,
    width: f32,
    place: f32,
    stretch: f32,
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
    // Stretched along the track and thinned across it, keeping its area.
    let along = (1.0 + stretch).max(0.5);
    let (scale_x, scale_y) = (scale * along, scale / along);
    let progress = place.clamp(0.0, 1.0);

    // The thumb: 60 by 40, from 12px before the native thumb's left, scaled about its middle.
    let left = (width - THUMB) * place - 12.0;
    let centre = (left + 30.0, 20.0);
    let thumb = SkRect::from_xywh(
        centre.0 - 30.0 * scale_x,
        centre.1 - 20.0 * scale_y,
        60.0 * scale_x,
        40.0 * scale_y,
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
    canvas.scale((scale_x, scale_y));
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
