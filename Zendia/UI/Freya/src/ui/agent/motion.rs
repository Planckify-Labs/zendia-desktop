/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native Skia agent motion primitives: [`WorkingRing`], [`RollingText`], [`WorkingRow`], [`WorkingHeaderBeam`],
//! [`WorkingComposerAura`], [`AgentAvatarOrbit`], [`StreamingCursorOrb`], and [`StepCardLiveOverlay`].
//!
//! - [`WorkingRing`] paints the 8-dash circular ring on a 24×24 grid (`radius = 10 * unit`, `stroke = 2 * unit`),
//!   subtracts `cap_deg`, brightens stretched dashes up to 60% toward white/black by luminance (constant alpha), draws
//!   smooth Skia arcs at ~60 fps while active, and sleeps during the `0.9 s` rest interval instead of redrawing while
//!   still.
//! - [`RollingText`] keeps shared prefix/suffix glyphs anchored while rolling changing middle glyphs per-glyph
//!   (staggered across 30% of `550 ms` with arriving & leaving glyphs, `±0.35 em` Y, `0.6↔1.0` scale, `±2°` rotation,
//!   and `200 ms` container width glide).
//! - [`WorkingRow`] renders a living Skia aurora activity pill with an expanding wake-up ignition ripple on start,
//!   drifting accent aurora orbs, a sweeping specular top edge, [`WorkingRing`] with breathing halo, [`RollingText`]
//!   paired with harmonic kinetic pulse dots, and a frosted tabular elapsed-time badge.
//! - [`WorkingHeaderBeam`], [`WorkingComposerAura`], [`AgentAvatarOrbit`], [`StreamingCursorOrb`], and
//!   [`StepCardLiveOverlay`] bring the surrounding panel chrome alive while the agent works and run zero timers while
//!   idle or during deterministic gallery snapshots.

use crate::ui::liquid_glass::skia::{linear, radial};
use crate::ui::panels::try_use_dock_state;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Canvas, Paint, PaintCap, PaintStyle, PathBuilder, Rect, SkColor};
use freya::prelude::*;
use skia_safe::{BlurStyle, ClipOp, Color4f, MaskFilter, Matrix, Point, RRect, Rect as SkRect, Shader, TileMode};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};
use zendia_browser_core::agent::{RING_REST_SECS, RING_RUN_SECS, format_duration_secs, ring_dashes, shared_ends};

const RING_CYCLE_SECS: f32 = RING_RUN_SECS + RING_REST_SECS;
const RING_FRAME_MS: u64 = 16; // ~60fps while spinning; sleeps completely during rest
const AMBIENT_FRAME_MS: u64 = 24; // ~42fps for smooth aurora/beam shaders
const ROLL_STAGGER: f32 = 0.3;

// ============================================================================
// Pure Color & Animation Math Helpers
// ============================================================================

fn color4f(color: Color, alpha: f32) -> Color4f {
    Color4f::new(
        color.r() as f32 / 255.0,
        color.g() as f32 / 255.0,
        color.b() as f32 / 255.0,
        alpha.clamp(0.0, 1.0),
    )
}

fn sk_color_with_alpha(color: Color, alpha: f32) -> SkColor {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    SkColor::from_argb(a, color.r(), color.g(), color.b())
}

fn mix_rgb(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color::from_argb(
        (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
        (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
    )
}

/// Computes a luminous harmonic companion color for multi-stop aurora and comet-rim shaders.
fn harmonic_accent(accent: Color, scheme: ResolvedScheme) -> Color {
    let shifted = shift_hue_analogous(accent, 36.0, 250.0, scheme.is_dark());
    match scheme {
        ResolvedScheme::Dark => mix_rgb(shifted, Color::WHITE, 0.20),
        ResolvedScheme::Light => mix_rgb(shifted, Color::WHITE, 0.10),
    }
}

/// Normalized wake-up ignition ripple progress in `[0.0, 1.0]` for `elapsed_secs` since work began.
pub(crate) fn wake_ripple_progress(elapsed_secs: f32) -> f32 {
    let dur = motion::AGENT_WAKE_RIPPLE.as_secs_f32().max(0.001);
    (elapsed_secs / dur).clamp(0.0, 1.0)
}

/// Smooth organic positions `(cx, cy, radius)` for 3 drifting aurora orbs inside a `(width, height)` box.
pub(crate) fn aurora_orb_positions(time_secs: f32, width: f32, height: f32) -> [(f32, f32, f32); 3] {
    let w = width.max(1.0);
    let h = height.max(1.0);
    let x0 = w * (0.18 + 0.16 * (time_secs * 0.95).sin());
    let y0 = h * (0.50 + 0.24 * (time_secs * 0.65).cos());
    let r0 = (w * 0.36).max(h * 1.45);

    let x1 = w * (0.56 + 0.24 * (time_secs * 0.72 + 1.4).cos());
    let y1 = h * (0.45 + 0.26 * (time_secs * 0.88 + 0.5).sin());
    let r1 = (w * 0.42).max(h * 1.65);

    let x2 = w * (0.84 + 0.12 * (time_secs * 1.15 + 2.8).sin());
    let y2 = h * (0.55 + 0.22 * (time_secs * 0.78 + 1.9).cos());
    let r2 = (w * 0.30).max(h * 1.35);

    [(x0, y0, r0), (x1, y1, r1), (x2, y2, r2)]
}

/// Builds a rotated premultiplied sweep gradient shader centered at `center`.
fn sweep_shader(center: (f32, f32), angle_deg: f32, colours: &[Color4f], stops: &[f32]) -> Option<Shader> {
    use skia_safe::gradient::{Colors, Gradient, Interpolation, interpolation};
    let colors = Colors::new(colours, Some(stops), TileMode::Clamp, None);
    let gradient = Gradient::new(
        colors,
        Interpolation {
            in_premul: interpolation::InPremul::Yes,
            ..Interpolation::default()
        },
    );
    let matrix = Matrix::rotate_deg_pivot(angle_deg, Point::new(center.0, center.1));
    skia_safe::shaders::sweep_gradient(Point::new(center.0, center.1), (0.0, 360.0), &gradient, Some(&matrix))
}

/// Subtle glass-sheen vertical gradient background for user chat bubbles.
pub fn user_bubble_fill(user_rgba: Rgba, scheme: ResolvedScheme, radii: (f32, f32, f32, f32)) -> Fill {
    let base = user_rgba.to_color();
    let is_dark = scheme.is_dark();
    let (top_alpha, bot_alpha, rim_alpha) = if is_dark {
        (0.26f32, 0.17f32, 0.20f32)
    } else {
        (0.24f32, 0.16f32, 0.42f32)
    };
    let top_col = mix_rgb(base, Color::WHITE, if is_dark { 0.14 } else { 0.22 });
    let bot_col = base;
    let rim_top = Color4f::new(1.0, 1.0, 1.0, rim_alpha);
    let rim_bot = Color4f::new(1.0, 1.0, 1.0, 0.0);

    Fill::Callback(RenderCallback::new(move |ctx| {
        if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
            let w = ctx.size.width;
            let h = ctx.size.height;
            if w <= 0.5 || h <= 0.5 {
                return;
            }
            let bounds = SkRect::from_wh(w, h);
            let rrect = RRect::new_rect_radii(
                bounds,
                &[
                    Point::new(radii.0, radii.0),
                    Point::new(radii.1, radii.1),
                    Point::new(radii.2, radii.2),
                    Point::new(radii.3, radii.3),
                ],
            );
            let mut fill_paint = Paint::default();
            fill_paint.set_anti_alias(true);
            fill_paint.set_style(PaintStyle::Fill);
            if let Some(sh) = linear(
                (0.0, 0.0),
                (0.0, h),
                &[color4f(top_col, top_alpha), color4f(bot_col, bot_alpha)],
                &[0.0, 1.0],
            ) {
                fill_paint.set_shader(sh);
            } else {
                fill_paint.set_color(sk_color_with_alpha(base, top_alpha));
            }
            canvas.draw_rrect(rrect, &fill_paint);

            // Soft top inner specular highlight to give the bubble tactile glass depth.
            let inner = RRect::new_rect_radii(
                bounds.with_inset((0.5, 0.5)),
                &[
                    Point::new((radii.0 - 0.5).max(0.0), (radii.0 - 0.5).max(0.0)),
                    Point::new((radii.1 - 0.5).max(0.0), (radii.1 - 0.5).max(0.0)),
                    Point::new((radii.2 - 0.5).max(0.0), (radii.2 - 0.5).max(0.0)),
                    Point::new((radii.3 - 0.5).max(0.0), (radii.3 - 0.5).max(0.0)),
                ],
            );
            let mut rim_paint = Paint::default();
            rim_paint.set_anti_alias(true);
            rim_paint.set_style(PaintStyle::Stroke);
            rim_paint.set_stroke_width(1.0);
            if let Some(sh) = linear((0.0, 0.0), (0.0, h * 0.65), &[rim_top, rim_bot], &[0.0, 1.0]) {
                rim_paint.set_shader(sh);
                canvas.draw_rrect(inner, &rim_paint);
            }
        }
    }))
}

// ============================================================================
// WorkingRing (`AM-01`)
// ============================================================================

/// Eight-dash animated working ring rendered natively on Skia (`AM-01`).
#[derive(Clone, PartialEq)]
pub struct WorkingRing {
    pub size: f32,
    pub color: Option<Color>,
    /// Optional deterministic phase in `[0.0, 1.0)` (overrides live timer for gallery captures).
    pub pinned_phase: Option<f32>,
    /// Draws a soft breathing radial glow behind the ring when true.
    pub halo: bool,
    key: DiffKey,
}

impl KeyExt for WorkingRing {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WorkingRing {
    pub fn new(size: f32) -> Self {
        Self {
            size,
            color: None,
            pinned_phase: None,
            halo: false,
            key: DiffKey::None,
        }
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn pinned_phase(mut self, phase: Option<f32>) -> Self {
        self.pinned_phase = phase;
        self
    }

    pub fn halo(mut self, halo: bool) -> Self {
        self.halo = halo;
        self
    }
}

impl Component for WorkingRing {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let dock_state = try_use_dock_state();
        let mut live_phase = use_state(|| 0.28f32);

        let effective_pinned = self
            .pinned_phase
            .or_else(|| dock_state.and_then(|ds| *ds.pinned_ring_phase.read()));

        use_side_effect(move || {
            if effective_pinned.is_some() {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    let phase_secs = started.elapsed().as_secs_f32() % RING_CYCLE_SECS;
                    if phase_secs >= RING_RUN_SECS {
                        // AM-01: Rest is a still picture; paint rest pose once and sleep until next run.
                        live_phase.set(RING_RUN_SECS);
                        let remain = (RING_CYCLE_SECS - phase_secs).max(0.02);
                        timer(Duration::from_secs_f32(remain)).await;
                    } else {
                        live_phase.set(phase_secs);
                        timer(Duration::from_millis(RING_FRAME_MS)).await;
                    }
                }
            });
        });

        let phase_secs = effective_pinned
            .map(|p| p * RING_RUN_SECS)
            .unwrap_or_else(|| *live_phase.read());
        let color = self.color.unwrap_or_else(|| theme.color(ThemeRole::Accent));
        let sk_color = SkColor::from_argb(color.a(), color.r(), color.g(), color.b());
        let draw_halo = self.halo;

        let callback = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_working_ring(
                    canvas,
                    ctx.size.width,
                    ctx.size.height,
                    phase_secs,
                    sk_color,
                    color,
                    draw_halo,
                );
            }
        });

        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .background(Fill::Callback(callback))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Luminance-based RGB brightening up to 60% toward white (light ink) or black (dark ink) with constant alpha (`AM-01`).
fn brightened_ring_color(base: SkColor, glow: f32) -> SkColor {
    let r = base.r() as f32;
    let g = base.g() as f32;
    let b = base.b() as f32;
    let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0;
    let target = if lum > 0.5 { 255.0 } else { 0.0 };
    let t = (0.6 * glow).clamp(0.0, 0.6);
    let nr = (r + (target - r) * t).round().clamp(0.0, 255.0) as u8;
    let ng = (g + (target - g) * t).round().clamp(0.0, 255.0) as u8;
    let nb = (b + (target - b) * t).round().clamp(0.0, 255.0) as u8;
    SkColor::from_argb(base.a(), nr, ng, nb)
}

fn paint_working_ring(
    canvas: &Canvas,
    width: f32,
    height: f32,
    phase_secs: f32,
    color: SkColor,
    raw_color: Color,
    draw_halo: bool,
) {
    // 24-unit grid matching ZendiaAgentMotion.sys.mjs:617-639: radius 10, constant stroke 2, capDegrees subtracted.
    let unit = width.min(height) / 24.0;
    if unit <= 0.0 {
        return;
    }
    let cx = width * 0.5;
    let cy = height * 0.5;
    let dashes = ring_dashes(phase_secs);

    if draw_halo {
        let peak_glow = dashes.iter().map(|d| d.glow).fold(0.0f32, f32::max);
        let halo_r = (width.min(height) * 0.62).max(6.0);
        let halo_alpha = 0.14 + 0.16 * peak_glow;
        if let Some(sh) = radial(
            (cx, cy),
            halo_r,
            &[color4f(raw_color, halo_alpha), color4f(raw_color, 0.0)],
            &[0.0, 1.0],
        ) {
            let mut halo_paint = Paint::default();
            halo_paint.set_anti_alias(true);
            halo_paint.set_shader(sh);
            canvas.draw_circle((cx, cy), halo_r, &halo_paint);
        }
    }

    let radius = 10.0 * unit;
    let cap_deg = (unit / radius) * (180.0 / PI);
    let oval = Rect::from_xywh(cx - radius, cy - radius, radius * 2.0, radius * 2.0);

    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_cap(PaintCap::Round);
    paint.set_stroke_width((2.0 * unit).max(1.2));

    for dash in dashes {
        let half = (dash.half_deg - cap_deg).max(0.01);
        let start_deg = dash.centre_deg - half - 90.0;
        let sweep_deg = (half * 2.0).max(0.02);
        paint.set_color(brightened_ring_color(color, dash.glow));

        let mut pb = PathBuilder::new();
        pb.arc_to(oval, start_deg, sweep_deg, true);
        let path = pb.detach();
        canvas.draw_path(&path, &paint);
    }
}

// ============================================================================
// RollingText (`AM-03`)
// ============================================================================

/// Rolling status text (`AM-03`) keeping shared prefix/suffix characters anchored while per-glyph staggering arriving
/// and leaving middle glyphs across `motion::AGENT_ROLL` (`550 ms`) and gliding width over `motion::AGENT_ROLL_GLIDE`.
#[derive(Clone, PartialEq)]
pub struct RollingText {
    pub text: String,
    pub font_size: f32,
    pub font_weight: FontWeight,
    pub color: Option<Color>,
    pub max_width: Option<f32>,
    key: DiffKey,
}

impl KeyExt for RollingText {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl RollingText {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            font_size: 12.5,
            font_weight: FontWeight::MEDIUM,
            color: None,
            max_width: None,
            key: DiffKey::None,
        }
    }

    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = size;
        self
    }

    pub fn font_weight(mut self, weight: FontWeight) -> Self {
        self.font_weight = weight;
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    pub fn max_width(mut self, max_width: f32) -> Self {
        self.max_width = Some(max_width.max(16.0));
        self
    }
}

impl Component for RollingText {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut prev_text = use_state(|| self.text.clone());
        let mut curr_text = use_state(|| self.text.clone());
        let mut measured_w = use_state(|| None::<f32>);
        let mut prev_w = use_state(|| None::<f32>);

        if *curr_text.peek() != self.text {
            let old = curr_text.peek().clone();
            prev_text.set(old);
            prev_w.set(*measured_w.peek());
            curr_text.set(self.text.clone());
        }

        let total_ms = (motion::AGENT_ROLL.as_secs_f32() * (1.0 + ROLL_STAGGER)).round() as u64;
        let roll = use_animation_with_dependencies(&self.text, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(total_ms.max(1)))
                .function(Function::Linear)
        });

        let glide = use_animation_with_dependencies(&self.text, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::AGENT_ROLL_GLIDE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let raw_t = roll.get().value().clamp(0.0, 1.0);
        let text_color = self.color.unwrap_or_else(|| theme.color(ThemeRole::TextMuted));
        let prev = prev_text.read().clone();
        let curr = curr_text.read().clone();
        let est_new_w = (curr.chars().count() as f32 * self.font_size * 0.56).max(8.0);
        let exceeds_max = self.max_width.is_some_and(|mw| est_new_w > mw);

        if raw_t >= 0.995 || prev == curr || exceeds_max {
            let mut lbl = label()
                .text(curr)
                .font_size(self.font_size)
                .font_weight(self.font_weight)
                .color(text_color)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis);
            if let Some(mw) = self.max_width {
                lbl = lbl.max_width(Size::px(mw));
            }
            let mut wrap = rect()
                .overflow(Overflow::Clip)
                .on_sized(move |e: Event<SizedEventData>| {
                    let w = e.area.width();
                    if w > 0.0 && measured_w.peek().is_none_or(|old| (old - w).abs() > 0.5) {
                        measured_w.set(Some(w));
                    }
                });
            if let Some(mw) = self.max_width {
                wrap = wrap.max_width(Size::px(mw));
            }
            return wrap.child(lbl).into_element();
        }

        let (prefix_chars, suffix_chars) = shared_ends(&prev, &curr);
        let old_chars: Vec<char> = prev.chars().collect();
        let new_chars: Vec<char> = curr.chars().collect();
        let prefix: String = new_chars.iter().take(prefix_chars).collect();
        let old_mid_end = old_chars.len().saturating_sub(suffix_chars);
        let new_mid_end = new_chars.len().saturating_sub(suffix_chars);
        let old_mid = &old_chars[prefix_chars.min(old_mid_end)..old_mid_end];
        let new_mid = &new_chars[prefix_chars.min(new_mid_end)..new_mid_end];
        let suffix: String = new_chars[new_mid_end..].iter().collect();

        let roll_dur = motion::AGENT_ROLL.as_secs_f32();
        let elapsed = raw_t * (roll_dur * (1.0 + ROLL_STAGGER));
        let shift_em = self.font_size * 0.35;

        let glyph_progress = |i: usize, count: usize| -> f32 {
            let delay = if count == 0 {
                0.0
            } else {
                (roll_dur * ROLL_STAGGER * i as f32) / count as f32
            };
            let local = ((elapsed - delay) / roll_dur).clamp(0.0, 1.0);
            motion::zendia_ease_out(local, Ease::Out)
        };

        let mut arriving_row = rect().direction(Direction::Horizontal).cross_align(Alignment::center());
        for (i, ch) in new_mid.iter().enumerate() {
            let p = glyph_progress(i, new_mid.len());
            arriving_row = arriving_row.child(
                rect()
                    .offset_y((1.0 - p) * shift_em)
                    .scale(0.6 + 0.4 * p)
                    .rotate((1.0 - p) * 2.0)
                    .opacity(p)
                    .child(
                        label()
                            .text(ch.to_string())
                            .font_size(self.font_size)
                            .font_weight(self.font_weight)
                            .color(text_color),
                    ),
            );
        }

        let leaving_overlay = (!old_mid.is_empty()).then(|| {
            let mut row = rect()
                .position(Position::new_absolute().top(0.0).left(0.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center());
            for (i, ch) in old_mid.iter().enumerate() {
                let p = glyph_progress(i, old_mid.len());
                row = row.child(
                    rect()
                        .offset_y(-p * shift_em)
                        .scale(1.0 - 0.4 * p)
                        .rotate(-p * 2.0)
                        .opacity((1.0 - p).max(0.0))
                        .child(
                            label()
                                .text(ch.to_string())
                                .font_size(self.font_size)
                                .font_weight(self.font_weight)
                                .color(text_color),
                        ),
                );
            }
            row
        });

        let middle_stack = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .child(arriving_row)
            .maybe_child(leaving_overlay);

        let glide_t = glide.get().value().clamp(0.0, 1.0);
        let mut container = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .overflow(Overflow::Clip);
        if let Some(mw) = self.max_width {
            container = container.max_width(Size::px(mw));
        }
        if let Some(old_w) = *prev_w.read()
            && (est_new_w - old_w).abs() > 0.5
        {
            let target_w = self.max_width.map_or(est_new_w, |mw| est_new_w.min(mw));
            let start_w = self.max_width.map_or(old_w, |mw| old_w.min(mw));
            container = container.min_width(Size::px(start_w + (target_w - start_w) * glide_t));
        }

        container
            .maybe_child((!prefix.is_empty()).then(|| {
                label()
                    .text(prefix)
                    .font_size(self.font_size)
                    .font_weight(self.font_weight)
                    .color(text_color)
            }))
            .child(middle_stack)
            .maybe_child((!suffix.is_empty()).then(|| {
                label()
                    .text(suffix)
                    .font_size(self.font_size)
                    .font_weight(self.font_weight)
                    .color(text_color)
            }))
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// WorkingRow — Living Aurora Activity Pill (`AM-04`)
// ============================================================================

/// Live status pill shown at the bottom of the conversation trace while the agent is working (`AM-04`).
///
/// Features a spring entrance, an initial expanding wake-up ripple radiating from the [`WorkingRing`], organic
/// drifting accent aurora orbs, a sweeping specular top edge, kinetic wave dots, and a frosted elapsed clock badge.
#[derive(Clone, PartialEq)]
pub struct WorkingRow {
    pub status_word: String,
    pub elapsed_secs: u64,
    pub accent: Color,
    pub shown: bool,
    key: DiffKey,
}

impl KeyExt for WorkingRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WorkingRow {
    pub fn new(status_word: impl Into<String>, elapsed_secs: u64, accent: Color) -> Self {
        Self {
            status_word: status_word.into(),
            elapsed_secs,
            accent,
            shown: true,
            key: DiffKey::None,
        }
    }

    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }
}

impl Component for WorkingRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let dock_state = try_use_dock_state();
        let static_snapshot = dock_state.is_some_and(|ds| ds.pinned_ring_phase.read().is_some());

        // Spring rise-in on creation/show, smooth 160ms fade-out on hide.
        let enter_anim = use_animation_with_dependencies(&(self.shown, static_snapshot), |conf, (shown, snap)| {
            if *snap {
                conf.on_creation(OnCreation::Finish);
            } else {
                conf.on_creation(if *shown { OnCreation::Run } else { OnCreation::Finish });
                conf.on_change(OnChange::Rerun);
            }
            if *shown {
                AnimNum::new(0.0, 1.0)
                    .duration(motion::AGENT_WORK_ENTER)
                    .ease(Ease::Out)
                    .function(motion::spring_fn())
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(Duration::from_millis(160))
                    .ease(Ease::Out)
                    .function(motion::css_ease_out_fn())
            }
        });

        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let run_live = self.shown && !static_snapshot;
        use_side_effect_with_deps(&run_live, move |&active| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !active {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(AMBIENT_FRAME_MS)).await;
                }
            });
        });

        let has_clock = self.elapsed_secs > 0;
        let clock_fade = use_animation_with_dependencies(&(has_clock, static_snapshot), |conf, (show, snap)| {
            if *snap {
                conf.on_creation(OnCreation::Finish);
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Rerun);
            }
            let (from, to) = if *show { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(Duration::from_millis(180))
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let enter_raw = if static_snapshot {
            if self.shown { 1.0 } else { 0.0 }
        } else {
            enter_anim.get().value()
        };
        let opacity = enter_raw.clamp(0.0, 1.0);
        let rise_y = (1.0 - enter_raw.clamp(0.0, 1.04)) * 8.0;
        let scale = 0.965 + 0.035 * enter_raw.clamp(0.0, 1.02);

        let time_s = if static_snapshot { 1.15 } else { *anim_secs.read() };
        let accent = self.accent;
        let companion = harmonic_accent(accent, theme.scheme);
        let is_dark = theme.scheme.is_dark();

        let pill_bg_cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_working_pill_aurora(
                    canvas,
                    ctx.size.width,
                    ctx.size.height,
                    time_s,
                    accent,
                    companion,
                    is_dark,
                );
            }
        });

        let wave_dots_cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_kinetic_wave_dots(canvas, ctx.size.width, ctx.size.height, time_s, accent, companion);
            }
        });

        let mut row_w = use_state(|| 280.0f32);
        let clock = has_clock.then(|| format_duration_secs(self.elapsed_secs));
        let clock_reserve = clock.as_ref().map_or(68.0, |c| 82.0 + c.chars().count() as f32 * 7.2);
        let max_status_w = (*row_w.read() - clock_reserve).max(68.0);
        let status_color = mix_rgb(theme.color(ThemeRole::Text), accent, if is_dark { 0.20 } else { 0.25 });
        let clock_bg = if is_dark {
            Color::from_argb(26, 255, 255, 255)
        } else {
            Color::from_argb(18, 20, 24, 38)
        };
        let clock_border = if is_dark {
            Color::from_argb(30, 255, 255, 255)
        } else {
            Color::from_argb(24, 20, 24, 38)
        };
        let clock_opacity = if static_snapshot {
            1.0
        } else {
            clock_fade.get().value().clamp(0.0, 1.0)
        };

        rect()
            .width(Size::fill())
            .offset_y(rise_y)
            .scale(scale)
            .opacity(opacity)
            .padding(Gaps::new(2.0, 0.0, 2.0, 0.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(38.0))
                    .corner_radius(CornerRadius::new_all(14.0))
                    .overflow(Overflow::Clip)
                    .background(Fill::Callback(pill_bg_cb))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .main_align(Alignment::SpaceBetween)
                    .spacing(8.0)
                    .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                    .on_sized(move |e: Event<SizedEventData>| {
                        let w = e.area.width();
                        if w > 40.0 && (*row_w.peek() - w).abs() > 1.0 {
                            row_w.set(w);
                        }
                    })
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .overflow(Overflow::Clip)
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                rect()
                                    .width(Size::px(22.0))
                                    .height(Size::px(22.0))
                                    .center()
                                    .child(WorkingRing::new(17.0).color(self.accent).halo(true)),
                            )
                            .child(
                                RollingText::new(self.status_word.clone())
                                    .font_size(12.5)
                                    .font_weight(FontWeight::MEDIUM)
                                    .max_width(max_status_w)
                                    .color(status_color),
                            )
                            .child(
                                rect()
                                    .width(Size::px(18.0))
                                    .height(Size::px(12.0))
                                    .background(Fill::Callback(wave_dots_cb)),
                            ),
                    )
                    .maybe_child(clock.map(|c| {
                        rect()
                            .opacity(clock_opacity)
                            .padding(Gaps::new(2.0, 8.0, 2.0, 8.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(clock_bg)
                            .border(
                                Border::new()
                                    .width(0.5)
                                    .alignment(BorderAlignment::Inner)
                                    .fill(clock_border),
                            )
                            .child(
                                label()
                                    .text(c)
                                    .font_size(11.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(theme.color(ThemeRole::TextMuted))
                                    .max_lines(1),
                            )
                    })),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn paint_working_pill_aurora(
    canvas: &Canvas,
    w: f32,
    h: f32,
    time_s: f32,
    accent: Color,
    companion: Color,
    is_dark: bool,
) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let radius = 14.0f32.min(h * 0.5);
    let bounds = SkRect::from_wh(w, h);
    let rrect = RRect::new_rect_xy(bounds, radius, radius);

    let saved = canvas.save();
    canvas.clip_rrect(rrect, ClipOp::Intersect, true);

    // 1. Base translucent glass-tinted surface.
    let mut base_paint = Paint::default();
    base_paint.set_anti_alias(true);
    let base_alpha = if is_dark { 0.13 } else { 0.08 };
    base_paint.set_color(sk_color_with_alpha(accent, base_alpha));
    canvas.draw_rect(bounds, &base_paint);

    // 2. Three gently drifting organic radial aurora orbs.
    let orbs = aurora_orb_positions(time_s, w, h);
    let orb_specs = [
        (orbs[0], accent, if is_dark { 0.22 } else { 0.14 }),
        (orbs[1], companion, if is_dark { 0.16 } else { 0.11 }),
        (
            orbs[2],
            mix_rgb(accent, Color::WHITE, 0.35),
            if is_dark { 0.11 } else { 0.09 },
        ),
    ];
    for ((cx, cy, r), col, alpha) in orb_specs {
        if let Some(sh) = radial((cx, cy), r, &[color4f(col, alpha), color4f(col, 0.0)], &[0.0, 1.0]) {
            let mut orb_paint = Paint::default();
            orb_paint.set_anti_alias(true);
            orb_paint.set_shader(sh);
            canvas.draw_rect(bounds, &orb_paint);
        }
    }

    // 3. Initial wake-up ignition ripple radiating from the WorkingRing center when work starts.
    let ripple_t = wake_ripple_progress(time_s);
    if ripple_t < 0.995 {
        let ease = motion::zendia_ease_out(ripple_t, Ease::Out);
        let origin = (21.0f32, h * 0.5);
        let max_r = w * 0.72;
        let r1 = 8.0 + max_r * ease;
        let a1 = (1.0 - ripple_t).powi(2) * if is_dark { 0.55 } else { 0.42 };
        let mut ring_paint = Paint::default();
        ring_paint.set_anti_alias(true);
        ring_paint.set_style(PaintStyle::Stroke);
        ring_paint.set_stroke_width(2.0 * (1.0 - 0.5 * ease));
        ring_paint.set_color(sk_color_with_alpha(mix_rgb(accent, Color::WHITE, 0.25), a1));
        canvas.draw_circle(origin, r1, &ring_paint);

        if ripple_t > 0.14 {
            let t2 = ((ripple_t - 0.14) / 0.86).clamp(0.0, 1.0);
            let e2 = motion::zendia_ease_out(t2, Ease::Out);
            let r2 = 6.0 + max_r * 0.65 * e2;
            let a2 = (1.0 - t2).powi(2) * if is_dark { 0.34 } else { 0.26 };
            ring_paint.set_stroke_width(1.3);
            ring_paint.set_color(sk_color_with_alpha(companion, a2));
            canvas.draw_circle(origin, r2, &ring_paint);
        }
    }

    // 4. Sweeping diagonal specular sheen every 2.8s.
    let sweep_cycle = (time_s / 2.8).fract();
    let sheen_x = -w * 0.35 + (w * 1.70) * sweep_cycle;
    let sheen_w = (w * 0.32).max(56.0);
    let sheen_alpha = if is_dark { 0.10 } else { 0.28 };
    if let Some(sh) = linear(
        (sheen_x - sheen_w, 0.0),
        (sheen_x + sheen_w, h * 0.45),
        &[
            Color4f::new(1.0, 1.0, 1.0, 0.0),
            Color4f::new(1.0, 1.0, 1.0, sheen_alpha),
            Color4f::new(1.0, 1.0, 1.0, 0.0),
        ],
        &[0.0, 0.5, 1.0],
    ) {
        let mut sheen_paint = Paint::default();
        sheen_paint.set_anti_alias(true);
        sheen_paint.set_shader(sh);
        canvas.draw_rect(bounds, &sheen_paint);
    }

    canvas.restore_to_count(saved);

    // 5. Crisp perimeter border with traveling luminous comet sweep.
    let inset_rect = bounds.with_inset((0.5, 0.5));
    let border_rrect = RRect::new_rect_xy(inset_rect, (radius - 0.5).max(0.0), (radius - 0.5).max(0.0));
    let mut base_border = Paint::default();
    base_border.set_anti_alias(true);
    base_border.set_style(PaintStyle::Stroke);
    base_border.set_stroke_width(1.0);
    base_border.set_color(sk_color_with_alpha(accent, if is_dark { 0.26 } else { 0.22 }));
    canvas.draw_rrect(border_rrect, &base_border);

    let angle = (time_s * 96.0) % 360.0;
    let bright = mix_rgb(accent, Color::WHITE, if is_dark { 0.42 } else { 0.22 });
    if let Some(sh) = sweep_shader(
        (w * 0.5, h * 0.5),
        angle,
        &[
            color4f(accent, 0.0),
            color4f(companion, if is_dark { 0.36 } else { 0.28 }),
            color4f(bright, if is_dark { 0.78 } else { 0.62 }),
            color4f(accent, 0.0),
            color4f(accent, 0.0),
        ],
        &[0.0, 0.14, 0.24, 0.36, 1.0],
    ) {
        let mut comet = Paint::default();
        comet.set_anti_alias(true);
        comet.set_style(PaintStyle::Stroke);
        comet.set_stroke_width(1.25);
        comet.set_shader(sh);
        canvas.draw_rrect(border_rrect, &comet);
    }
}

/// Paints three tiny breathing harmonic dots that ripple left-to-right beside the status word.
fn paint_kinetic_wave_dots(canvas: &Canvas, w: f32, h: f32, time_s: f32, accent: Color, companion: Color) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let cy = h * 0.5 + 1.0;
    let spacing = 5.0;
    let start_x = 3.0;
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Fill);

    for i in 0..3 {
        let phase = time_s * 4.6 - (i as f32) * 0.75;
        let wave = 0.5 + 0.5 * phase.sin();
        let lift = wave * 2.3;
        let r = 1.25 + 0.45 * wave;
        let col = mix_rgb(accent, companion, (i as f32) * 0.4);
        paint.set_color(sk_color_with_alpha(col, 0.32 + 0.58 * wave));
        canvas.draw_circle((start_x + i as f32 * spacing, cy - lift), r, &paint);
    }
}

// ============================================================================
// WorkingHeaderBeam — Living luminous divider under panel header
// ============================================================================

/// Header bottom divider that transforms into a flowing luminous accent ribbon while the agent works.
#[derive(Clone, PartialEq)]
pub struct WorkingHeaderBeam {
    pub active: bool,
    pub accent: Color,
    pub static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for WorkingHeaderBeam {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WorkingHeaderBeam {
    pub fn new(active: bool, accent: Color) -> Self {
        Self {
            active,
            accent,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for WorkingHeaderBeam {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fade = use_animation_with_dependencies(&(self.active, self.static_snapshot), |conf, (active, snap)| {
            if *snap {
                conf.on_creation(OnCreation::Finish);
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Rerun);
            }
            if *active {
                AnimNum::new(0.0, 1.0)
                    .duration(motion::AGENT_AURA_FADE_IN)
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn())
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(motion::AGENT_AURA_FADE_OUT)
                    .ease(Ease::Out)
                    .function(motion::css_ease_out_fn())
            }
        });

        let presence = if self.static_snapshot {
            if self.active { 1.0 } else { 0.0 }
        } else {
            fade.get().value().clamp(0.0, 1.0)
        };

        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let run_live = self.active && !self.static_snapshot;
        use_side_effect_with_deps(&run_live, move |&active| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !active {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(AMBIENT_FRAME_MS)).await;
                }
            });
        });

        let border_col = theme.color(ThemeRole::BorderSubtle);
        if presence <= 0.005 {
            return rect().width(Size::fill()).height(Size::px(1.0)).background(border_col);
        }

        let time_s = if self.static_snapshot { 0.9 } else { *anim_secs.read() };
        let accent = self.accent;
        let companion = harmonic_accent(accent, theme.scheme);
        let is_dark = theme.scheme.is_dark();

        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let w = ctx.size.width;
                let h = ctx.size.height;
                if w <= 1.0 || h <= 0.1 {
                    return;
                }
                // Subtle hairline base.
                let mut base = Paint::default();
                base.set_color(SkColor::from_argb(
                    border_col.a(),
                    border_col.r(),
                    border_col.g(),
                    border_col.b(),
                ));
                canvas.draw_rect(SkRect::from_xywh(0.0, 0.0, w, 1.0), &base);

                // Soft full-width ambient accent tint.
                let mut tint = Paint::default();
                tint.set_color(sk_color_with_alpha(accent, presence * if is_dark { 0.25 } else { 0.20 }));
                canvas.draw_rect(SkRect::from_wh(w, h), &tint);

                // Start-of-work wake flash expanding from center outward.
                let wake_t = wake_ripple_progress(time_s);
                if wake_t < 0.99 {
                    let ease = motion::zendia_ease_out(wake_t, Ease::Out);
                    let half = (w * 0.5 * ease).max(4.0);
                    let alpha = (1.0 - wake_t) * presence * 0.85;
                    if let Some(sh) = linear(
                        (w * 0.5 - half, 0.0),
                        (w * 0.5 + half, 0.0),
                        &[
                            color4f(accent, 0.0),
                            color4f(mix_rgb(accent, Color::WHITE, 0.35), alpha),
                            color4f(accent, 0.0),
                        ],
                        &[0.0, 0.5, 1.0],
                    ) {
                        let mut wp = Paint::default();
                        wp.set_shader(sh);
                        canvas.draw_rect(SkRect::from_wh(w, h), &wp);
                    }
                }

                // Continuous gliding luminous comet ribbon.
                let cycle = (time_s * 0.55).fract();
                let comet_x = -w * 0.28 + w * 1.56 * cycle;
                let comet_half = (w * 0.28).max(48.0);
                let bright = mix_rgb(accent, Color::WHITE, if is_dark { 0.45 } else { 0.25 });
                if let Some(sh) = linear(
                    (comet_x - comet_half, 0.0),
                    (comet_x + comet_half, 0.0),
                    &[
                        color4f(accent, 0.0),
                        color4f(companion, 0.60 * presence),
                        color4f(bright, 0.95 * presence),
                        color4f(accent, 0.55 * presence),
                        color4f(accent, 0.0),
                    ],
                    &[0.0, 0.28, 0.55, 0.80, 1.0],
                ) {
                    let mut cp = Paint::default();
                    cp.set_shader(sh);
                    canvas.draw_rect(SkRect::from_wh(w, h), &cp);
                }
            }
        });

        rect()
            .width(Size::fill())
            .height(Size::px(1.0 + presence))
            .background(Fill::Callback(cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// WorkingComposerAura — Flowing luminous border + ambient breath on composer
// ============================================================================

/// Non-interactive animated Skia overlay laid over the composer card while the agent is working.
///
/// Paints a subtle wake-up glow wash when work starts, a soft breathing top interior glow, and a dual-comet
/// sweeping gradient trace around the composer's rounded perimeter.
#[derive(Clone, PartialEq)]
pub struct WorkingComposerAura {
    pub active: bool,
    pub accent: Color,
    pub radius: f32,
    pub static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for WorkingComposerAura {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WorkingComposerAura {
    pub fn new(active: bool, accent: Color, radius: f32) -> Self {
        Self {
            active,
            accent,
            radius,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for WorkingComposerAura {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fade = use_animation_with_dependencies(&(self.active, self.static_snapshot), |conf, (active, snap)| {
            if *snap {
                conf.on_creation(OnCreation::Finish);
            } else {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Rerun);
            }
            if *active {
                AnimNum::new(0.0, 1.0)
                    .duration(motion::AGENT_AURA_FADE_IN)
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn())
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(motion::AGENT_AURA_FADE_OUT)
                    .ease(Ease::Out)
                    .function(motion::css_ease_out_fn())
            }
        });

        let presence = if self.static_snapshot {
            if self.active { 1.0 } else { 0.0 }
        } else {
            fade.get().value().clamp(0.0, 1.0)
        };

        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let run_live = self.active && !self.static_snapshot;
        use_side_effect_with_deps(&run_live, move |&active| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !active {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(AMBIENT_FRAME_MS)).await;
                }
            });
        });

        if presence <= 0.005 {
            return rect().interactive(false);
        }

        let time_s = if self.static_snapshot { 1.0 } else { *anim_secs.read() };
        let accent = self.accent;
        let companion = harmonic_accent(accent, theme.scheme);
        let is_dark = theme.scheme.is_dark();
        let radius = self.radius;

        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let w = ctx.size.width;
                let h = ctx.size.height;
                if w <= 2.0 || h <= 2.0 {
                    return;
                }
                let bounds = SkRect::from_wh(w, h);
                let rrect = RRect::new_rect_xy(bounds, radius, radius);

                // 1. Subtle breathing ambient wash along the top inside edge of the composer.
                let saved = canvas.save();
                canvas.clip_rrect(rrect, ClipOp::Intersect, true);
                let breath = 0.72 + 0.28 * (time_s * 2.0).sin();
                let glow_x = w * (0.5 + 0.24 * (time_s * 0.85).sin());
                let glow_r = (w * 0.52).max(96.0);
                let glow_alpha = presence * breath * if is_dark { 0.14 } else { 0.09 };
                if let Some(sh) = radial(
                    (glow_x, 0.0),
                    glow_r,
                    &[color4f(accent, glow_alpha), color4f(accent, 0.0)],
                    &[0.0, 1.0],
                ) {
                    let mut gp = Paint::default();
                    gp.set_anti_alias(true);
                    gp.set_shader(sh);
                    canvas.draw_rect(bounds, &gp);
                }

                // Initial soft wake shimmer when the agent starts working.
                let wake_t = wake_ripple_progress(time_s);
                if wake_t < 0.99 {
                    let ease = motion::zendia_ease_out(wake_t, Ease::Out);
                    let wash_alpha = (1.0 - wake_t).powi(2) * presence * if is_dark { 0.18 } else { 0.12 };
                    if let Some(sh) = radial(
                        (w * 0.5, 0.0),
                        (w * 0.9 * ease).max(12.0),
                        &[color4f(companion, wash_alpha), color4f(accent, 0.0)],
                        &[0.0, 1.0],
                    ) {
                        let mut wp = Paint::default();
                        wp.set_anti_alias(true);
                        wp.set_shader(sh);
                        canvas.draw_rect(bounds, &wp);
                    }
                }
                canvas.restore_to_count(saved);

                // 2. Dual-comet sweeping luminous perimeter trace.
                let inset = 0.85f32;
                let border_rrect = RRect::new_rect_xy(
                    bounds.with_inset((inset, inset)),
                    (radius - inset).max(0.0),
                    (radius - inset).max(0.0),
                );
                let angle = (time_s * 74.0) % 360.0;
                let bright = mix_rgb(accent, Color::WHITE, if is_dark { 0.42 } else { 0.20 });
                let peak_a = presence * if is_dark { 0.88 } else { 0.72 };
                let tail_a = presence * if is_dark { 0.34 } else { 0.24 };
                if let Some(sh) = sweep_shader(
                    (w * 0.5, h * 0.5),
                    angle,
                    &[
                        color4f(accent, 0.08 * presence),
                        color4f(companion, tail_a),
                        color4f(bright, peak_a),
                        color4f(accent, 0.08 * presence),
                        color4f(accent, 0.06 * presence),
                        color4f(companion, tail_a * 0.85),
                        color4f(accent, 0.08 * presence),
                    ],
                    &[0.0, 0.10, 0.20, 0.32, 0.55, 0.68, 1.0],
                ) {
                    let mut stroke = Paint::default();
                    stroke.set_anti_alias(true);
                    stroke.set_style(PaintStyle::Stroke);
                    stroke.set_stroke_width(1.5);
                    stroke.set_shader(sh);
                    canvas.draw_rrect(border_rrect, &stroke);
                }
            }
        });

        rect()
            .interactive(false)
            .position(Position::new_absolute().top(0.0).left(0.0).right(0.0).bottom(0.0))
            .background(Fill::Callback(cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// AgentAvatarOrbit — Living energy orbit around agent emblem
// ============================================================================

/// Paints a rotating luminous comet ring + soft breathing halo around an agent badge while active, or a gentle
/// ambient breathing aura when `ambient_only` is set (for the empty state hero emblem).
#[derive(Clone, PartialEq)]
pub struct AgentAvatarOrbit {
    pub active: bool,
    pub ambient_only: bool,
    pub accent: Color,
    pub size: f32,
    pub static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for AgentAvatarOrbit {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AgentAvatarOrbit {
    pub fn working(active: bool, accent: Color, size: f32) -> Self {
        Self {
            active,
            ambient_only: false,
            accent,
            size,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn ambient(accent: Color, size: f32) -> Self {
        Self {
            active: true,
            ambient_only: true,
            accent,
            size,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for AgentAvatarOrbit {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let run_live = self.active && !self.static_snapshot;
        let frame_ms = if self.ambient_only { 33 } else { AMBIENT_FRAME_MS };
        use_side_effect_with_deps(&run_live, move |&active| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !active {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(frame_ms)).await;
                }
            });
        });

        if !self.active {
            return rect().interactive(false);
        }

        let time_s = if self.static_snapshot { 0.85 } else { *anim_secs.read() };
        let accent = self.accent;
        let companion = harmonic_accent(accent, theme.scheme);
        let is_dark = theme.scheme.is_dark();
        let ambient_only = self.ambient_only;

        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let w = ctx.size.width;
                let h = ctx.size.height;
                let cx = w * 0.5;
                let cy = h * 0.5;
                let min_d = w.min(h);
                if min_d <= 2.0 {
                    return;
                }

                if ambient_only {
                    // Slow breathing concentric aura for the empty-state hero emblem.
                    let breath = 0.5 + 0.5 * (time_s * 1.45).sin();
                    let halo_r = min_d * (0.42 + 0.06 * breath);
                    if let Some(sh) = radial(
                        (cx, cy),
                        halo_r,
                        &[
                            color4f(accent, (0.20 + 0.10 * breath) * if is_dark { 1.15 } else { 0.85 }),
                            color4f(companion, (0.09 + 0.06 * breath) * if is_dark { 1.1 } else { 0.75 }),
                            color4f(accent, 0.0),
                        ],
                        &[0.0, 0.55, 1.0],
                    ) {
                        let mut p = Paint::default();
                        p.set_anti_alias(true);
                        p.set_shader(sh);
                        canvas.draw_circle((cx, cy), halo_r, &p);
                    }
                    let ring_r = min_d * (0.33 + 0.025 * breath);
                    let mut rp = Paint::default();
                    rp.set_anti_alias(true);
                    rp.set_style(PaintStyle::Stroke);
                    rp.set_stroke_width(1.0);
                    rp.set_color(sk_color_with_alpha(accent, 0.16 + 0.14 * breath));
                    canvas.draw_circle((cx, cy), ring_r, &rp);
                } else {
                    // Crisp rotating comet orbit around a working agent badge.
                    let breath = 0.5 + 0.5 * (time_s * 3.1).sin();
                    let halo_r = min_d * 0.5;
                    if let Some(sh) = radial(
                        (cx, cy),
                        halo_r,
                        &[color4f(accent, 0.24 + 0.12 * breath), color4f(accent, 0.0)],
                        &[0.45, 1.0],
                    ) {
                        let mut gp = Paint::default();
                        gp.set_anti_alias(true);
                        gp.set_shader(sh);
                        canvas.draw_circle((cx, cy), halo_r, &gp);
                    }

                    let ring_r = (min_d * 0.5 - 1.5).max(4.0);
                    let angle = (time_s * 240.0) % 360.0;
                    let bright = mix_rgb(accent, Color::WHITE, 0.35);
                    if let Some(sh) = sweep_shader(
                        (cx, cy),
                        angle,
                        &[
                            color4f(accent, 0.0),
                            color4f(companion, 0.45),
                            color4f(bright, 0.96),
                            color4f(accent, 0.0),
                        ],
                        &[0.0, 0.35, 0.62, 0.72],
                    ) {
                        let mut stroke = Paint::default();
                        stroke.set_anti_alias(true);
                        stroke.set_style(PaintStyle::Stroke);
                        stroke.set_stroke_width(1.65);
                        stroke.set_stroke_cap(PaintCap::Round);
                        stroke.set_shader(sh);
                        canvas.draw_circle((cx, cy), ring_r, &stroke);
                    }
                }
            }
        });

        rect()
            .interactive(false)
            .position(Position::new_absolute().top(0.0).left(0.0))
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .background(Fill::Callback(cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// StepCardLiveOverlay — Sweeping luminous accent border for live step cards
// ============================================================================

/// Subtle animated border & top-edge shimmer laid over an active live `StepGroupView` card.
#[derive(Clone, PartialEq)]
pub struct StepCardLiveOverlay {
    pub active: bool,
    pub accent: Color,
    pub radius: f32,
    pub static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for StepCardLiveOverlay {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl StepCardLiveOverlay {
    pub fn new(active: bool, accent: Color, radius: f32) -> Self {
        Self {
            active,
            accent,
            radius,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for StepCardLiveOverlay {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let run_live = self.active && !self.static_snapshot;
        use_side_effect_with_deps(&run_live, move |&active| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !active {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(33)).await;
                }
            });
        });

        if !self.active {
            return rect().interactive(false);
        }

        let time_s = if self.static_snapshot { 0.8 } else { *anim_secs.read() };
        let accent = self.accent;
        let companion = harmonic_accent(accent, theme.scheme);
        let is_dark = theme.scheme.is_dark();
        let radius = self.radius;

        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let w = ctx.size.width;
                let h = ctx.size.height;
                if w <= 2.0 || h <= 2.0 {
                    return;
                }
                let bounds = SkRect::from_wh(w, h);
                let border_rrect = RRect::new_rect_xy(
                    bounds.with_inset((0.5, 0.5)),
                    (radius - 0.5).max(0.0),
                    (radius - 0.5).max(0.0),
                );
                let angle = (time_s * 54.0) % 360.0;
                let bright = mix_rgb(accent, Color::WHITE, if is_dark { 0.35 } else { 0.18 });
                if let Some(sh) = sweep_shader(
                    (w * 0.5, h * 0.5),
                    angle,
                    &[
                        color4f(accent, if is_dark { 0.16 } else { 0.14 }),
                        color4f(companion, if is_dark { 0.40 } else { 0.30 }),
                        color4f(bright, if is_dark { 0.68 } else { 0.52 }),
                        color4f(accent, if is_dark { 0.16 } else { 0.14 }),
                    ],
                    &[0.0, 0.16, 0.28, 0.45],
                ) {
                    let mut p = Paint::default();
                    p.set_anti_alias(true);
                    p.set_style(PaintStyle::Stroke);
                    p.set_stroke_width(1.0);
                    p.set_shader(sh);
                    canvas.draw_rrect(border_rrect, &p);
                }
            }
        });

        rect()
            .interactive(false)
            .position(Position::new_absolute().top(0.0).left(0.0).right(0.0).bottom(0.0))
            .background(Fill::Callback(cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// StreamingCursorOrb — Gentle breathing pulse beneath streaming text
// ============================================================================

/// Subtle animated orb + twin trailing sparks shown while an assistant answer is actively streaming.
#[derive(Clone, PartialEq)]
pub struct StreamingCursorOrb {
    pub accent: Color,
    pub static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for StreamingCursorOrb {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl StreamingCursorOrb {
    pub fn new(accent: Color) -> Self {
        Self {
            accent,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for StreamingCursorOrb {
    fn render(&self) -> impl IntoElement {
        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let run_live = !self.static_snapshot;
        use_side_effect_with_deps(&run_live, move |&active| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !active {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(AMBIENT_FRAME_MS)).await;
                }
            });
        });

        let time_s = if self.static_snapshot { 0.4 } else { *anim_secs.read() };
        let accent = self.accent;
        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                let w = ctx.size.width;
                let h = ctx.size.height;
                let cy = h * 0.5;
                let pulse = 0.5 + 0.5 * (time_s * TAU * 0.75).sin();
                let halo_r = 5.0 + 2.5 * pulse;
                let cx = 7.0;
                if let Some(sh) = radial(
                    (cx, cy),
                    halo_r,
                    &[color4f(accent, 0.34 * (0.6 + 0.4 * pulse)), color4f(accent, 0.0)],
                    &[0.0, 1.0],
                ) {
                    let mut hp = Paint::default();
                    hp.set_anti_alias(true);
                    hp.set_shader(sh);
                    canvas.draw_circle((cx, cy), halo_r, &hp);
                }
                let mut dot = Paint::default();
                dot.set_anti_alias(true);
                dot.set_color(sk_color_with_alpha(accent, 0.72 + 0.28 * pulse));
                canvas.draw_circle((cx, cy), 2.8 + 0.6 * pulse, &dot);

                // Subtle trailing shimmer bar.
                let bar_w = (w - 18.0).max(0.0);
                if bar_w > 4.0 {
                    let bx = 15.0;
                    let sweep = 0.5 + 0.5 * (time_s * 3.0).sin();
                    if let Some(sh) = linear(
                        (bx, cy),
                        (bx + bar_w, cy),
                        &[
                            color4f(accent, 0.30 * sweep),
                            color4f(accent, 0.10),
                            color4f(accent, 0.0),
                        ],
                        &[0.0, 0.55, 1.0],
                    ) {
                        let mut bp = Paint::default();
                        bp.set_anti_alias(true);
                        bp.set_shader(sh);
                        let r = RRect::new_rect_xy(SkRect::from_xywh(bx, cy - 1.5, bar_w, 3.0), 1.5, 1.5);
                        canvas.draw_rrect(r, &bp);
                    }
                }
            }
        });

        rect()
            .width(Size::px(54.0))
            .height(Size::px(14.0))
            .background(Fill::Callback(cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

// ============================================================================
// AgentPageControlGlow — Life-like multi-layer gradient halo surrounding page
// ============================================================================

/// Converts RGB `(0..=255)` to HSL `(h in 0..360, s in 0..=1, l in 0..=1)`.
fn rgb_to_hsl(color: Color) -> (f32, f32, f32) {
    let r = color.r() as f32 / 255.0;
    let g = color.g() as f32 / 255.0;
    let b = color.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-5 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if (max - r).abs() < 1e-5 {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) * 60.0
    } else if (max - g).abs() < 1e-5 {
        ((b - r) / d + 2.0) * 60.0
    } else {
        ((r - g) / d + 4.0) * 60.0
    };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0))
}

/// Converts HSL `(h in 0..360, s in 0..=1, l in 0..=1)` to opaque `Color`.
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Color {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let l = l.clamp(0.0, 1.0);
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c * 0.5;
    let (r1, g1, b1) = if h < 60.0 {
        (c, x, 0.0)
    } else if h < 120.0 {
        (x, c, 0.0)
    } else if h < 180.0 {
        (0.0, c, x)
    } else if h < 240.0 {
        (0.0, x, c)
    } else if h < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    Color::from_argb(
        255,
        ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

/// Shifts a brand accent by `delta_deg` around the hue wheel while ensuring lively saturation so every agent
/// (even neutral-gray ones like Cursor) gets a luminous, vibrant living aurora gradient.
pub(crate) fn shift_hue_analogous(accent: Color, delta_deg: f32, fallback_hue: f32, is_dark: bool) -> Color {
    let (h, s, l) = rgb_to_hsl(accent);
    let base_h = if s < 0.10 { fallback_hue } else { h };
    let next_h = (base_h + delta_deg).rem_euclid(360.0);
    let next_s = s.max(0.72).min(0.94);
    let next_l = if is_dark {
        l.clamp(0.54, 0.68)
    } else {
        l.clamp(0.46, 0.58)
    };
    hsl_to_rgb(next_h, next_s, next_l)
}

/// Builds the 4-color living iridescent palette `[primary, warm_neighbor, cool_neighbor, pearlescent_core]`
/// anchored in the active agent's brand color.
pub(crate) fn page_glow_palette(accent: Color, is_dark: bool) -> [Color; 4] {
    let primary = shift_hue_analogous(accent, 0.0, 215.0, is_dark);
    let warm = shift_hue_analogous(accent, 38.0, 253.0, is_dark);
    let cool = shift_hue_analogous(accent, -40.0, 175.0, is_dark);
    let pearl = mix_rgb(
        shift_hue_analogous(accent, 16.0, 230.0, is_dark),
        Color::WHITE,
        if is_dark { 0.46 } else { 0.34 },
    );
    [primary, warm, cool, pearl]
}

/// Smooth ignition envelope `[0.0, 1.0]` peaking around ~220ms and dissolving by 850ms when the agent takes control.
pub(crate) fn page_ignition_envelope(elapsed_secs: f32) -> f32 {
    const IGNITION_SECS: f32 = 0.85;
    if elapsed_secs <= 0.0 || elapsed_secs >= IGNITION_SECS {
        return 0.0;
    }
    let u = (elapsed_secs / IGNITION_SECS).clamp(0.0, 1.0);
    (PI * u.powf(0.62)).sin().clamp(0.0, 1.0)
}

/// Rich multi-layer Skia gradient animation surrounding a browser page card while an AI agent is actively controlling
/// it (`DF-15`).
///
/// Combines:
/// 1. An unmistakable ignition wave when the agent first takes control.
/// 2. Four organically drifting edge-hugging aurora light pools along all 4 sides.
/// 3. A velvety rotating multi-stop blurred inner halo that reads clearly over both light and dark web pages.
/// 4. A crisp liquid-light perimeter border with counter-gliding pearlescent specular filaments.
///
/// Renders nothing and runs zero timers while dormant (`!active` after fade-out).
#[derive(Clone, PartialEq)]
pub struct AgentPageControlGlow {
    pub active: bool,
    pub accent: Color,
    pub radius: f32,
    pub layer_z: i16,
    pub static_snapshot: bool,
    key: DiffKey,
}

impl KeyExt for AgentPageControlGlow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AgentPageControlGlow {
    pub fn new(active: bool, accent: Color, radius: f32) -> Self {
        Self {
            active,
            accent,
            radius,
            layer_z: 37,
            static_snapshot: false,
            key: DiffKey::None,
        }
    }

    pub fn layer_z(mut self, layer_z: i16) -> Self {
        self.layer_z = layer_z;
        self
    }

    pub fn static_snapshot(mut self, static_snapshot: bool) -> Self {
        self.static_snapshot = static_snapshot;
        self
    }
}

impl Component for AgentPageControlGlow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fade = use_animation_with_dependencies(&(self.active, self.static_snapshot), |conf, (active, snap)| {
            if *snap {
                conf.on_creation(OnCreation::Finish);
            } else {
                conf.on_creation(if *active { OnCreation::Run } else { OnCreation::Finish });
                conf.on_change(OnChange::Rerun);
            }
            if *active {
                AnimNum::new(0.0, 1.0)
                    .duration(Duration::from_millis(420))
                    .ease(Ease::Out)
                    .function(motion::ease_out_fn())
            } else {
                AnimNum::new(1.0, 0.0)
                    .duration(Duration::from_millis(340))
                    .ease(Ease::Out)
                    .function(motion::css_ease_out_fn())
            }
        });

        let presence = if self.static_snapshot {
            if self.active { 1.0 } else { 0.0 }
        } else {
            fade.get().value().clamp(0.0, 1.0)
        };

        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        let mut was_active = use_state(|| false);
        let mut started_at = use_state(Instant::now);

        if self.active && !*was_active.peek() {
            was_active.set(true);
            started_at.set(Instant::now());
            anim_secs.set(0.0);
        } else if !self.active && *was_active.peek() {
            was_active.set(false);
        }

        let keep_ticking = (self.active || presence > 0.005) && !self.static_snapshot;
        use_side_effect_with_deps(&keep_ticking, move |&ticking| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if !ticking {
                return;
            }
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    let origin = *started_at.peek();
                    anim_secs.set(origin.elapsed().as_secs_f32());
                    timer(Duration::from_millis(RING_FRAME_MS)).await;
                }
            });
        });

        if presence <= 0.005 {
            return rect().interactive(Interactive::No);
        }

        let time_s = if self.static_snapshot { 1.35 } else { *anim_secs.read() };
        let accent = self.accent;
        let radius = self.radius;
        let is_dark = theme.scheme.is_dark();

        let cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_page_control_glow(
                    canvas,
                    ctx.size.width,
                    ctx.size.height,
                    radius,
                    time_s,
                    presence,
                    accent,
                    is_dark,
                );
            }
        });

        rect()
            .layer(Layer::Relative(self.layer_z))
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(Interactive::No)
            .background(Fill::Callback(cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_page_control_glow(
    canvas: &Canvas,
    w: f32,
    h: f32,
    radius: f32,
    time_s: f32,
    presence: f32,
    accent: Color,
    is_dark: bool,
) {
    if w <= 8.0 || h <= 8.0 || presence <= 0.005 {
        return;
    }
    let bounds = SkRect::from_wh(w, h);
    let r = radius.clamp(0.0, (w.min(h) * 0.5).max(0.0));
    let outer_rrect = RRect::new_rect_xy(bounds, r, r);
    let [c_primary, c_warm, c_cool, c_pearl] = page_glow_palette(accent, is_dark);

    let breath = 0.84 + 0.16 * (time_s * 1.95).sin();
    let ignition = page_ignition_envelope(time_s);

    let saved = canvas.save();
    canvas.clip_rrect(outer_rrect, ClipOp::Intersect, true);

    // 1. Ignition wake-up wash: a dramatic soft luminous veil that flares inward when control starts.
    if ignition > 0.005 {
        let wash_inset = 3.0;
        let wash_rrect = RRect::new_rect_xy(
            bounds.with_inset((wash_inset, wash_inset)),
            (r - wash_inset).max(0.0),
            (r - wash_inset).max(0.0),
        );
        let wash_angle = (time_s * 140.0) % 360.0;
        if let Some(sh) = sweep_shader(
            (w * 0.5, h * 0.5),
            wash_angle,
            &[
                color4f(c_primary, 0.52 * ignition * presence),
                color4f(c_pearl, 0.65 * ignition * presence),
                color4f(c_warm, 0.50 * ignition * presence),
                color4f(c_cool, 0.55 * ignition * presence),
                color4f(c_primary, 0.52 * ignition * presence),
            ],
            &[0.0, 0.24, 0.52, 0.78, 1.0],
        ) {
            let mut wp = Paint::default();
            wp.set_anti_alias(true);
            wp.set_style(PaintStyle::Stroke);
            wp.set_stroke_width(34.0 * (0.65 + 0.55 * ignition));
            wp.set_shader(sh);
            if let Some(blur) = MaskFilter::blur(BlurStyle::Normal, 20.0, false) {
                wp.set_mask_filter(blur);
            }
            canvas.draw_rrect(wash_rrect, &wp);
        }
    }

    // 2. Four organically wandering edge-hugging aurora light pools (one per side, incommensurate frequencies).
    // Clipped to an inner frame ring so center page content stays crystal clear.
    let band = (28.0 + 6.0 * breath).min(w.min(h) * 0.16);
    let inner_hole = RRect::new_rect_xy(
        bounds.with_inset((band, band)),
        (r - band * 0.5).max(0.0),
        (r - band * 0.5).max(0.0),
    );
    let pools = [
        // Top edge
        (
            w * (0.50 + 0.34 * (time_s * 0.61 + 0.3).sin()),
            -6.0,
            (w * 0.34).clamp(140.0, 420.0),
            c_warm,
            0.32 + 0.10 * (time_s * 1.13).sin(),
        ),
        // Right edge
        (
            w + 6.0,
            h * (0.50 + 0.34 * (time_s * 0.83 + 1.9).cos()),
            (h * 0.36).clamp(140.0, 380.0),
            c_cool,
            0.30 + 0.10 * (time_s * 0.97 + 1.1).sin(),
        ),
        // Bottom edge
        (
            w * (0.50 + 0.34 * (time_s * 0.71 + 3.4).cos()),
            h + 6.0,
            (w * 0.34).clamp(140.0, 420.0),
            c_primary,
            0.30 + 0.10 * (time_s * 1.27 + 2.2).sin(),
        ),
        // Left edge
        (
            -6.0,
            h * (0.50 + 0.34 * (time_s * 0.91 + 4.7).sin()),
            (h * 0.36).clamp(140.0, 380.0),
            c_pearl,
            0.26 + 0.10 * (time_s * 1.07 + 3.5).cos(),
        ),
    ];

    let pool_saved = canvas.save();
    canvas.clip_rrect(inner_hole, ClipOp::Difference, true);
    let mist_boost = if is_dark { 1.05 } else { 0.92 };
    for (px, py, pr, col, alpha) in pools {
        let a = (alpha * mist_boost * presence).clamp(0.0, 0.65);
        if let Some(sh) = radial(
            (px, py),
            pr,
            &[color4f(col, a), color4f(col, a * 0.38), color4f(col, 0.0)],
            &[0.0, 0.48, 1.0],
        ) {
            let mut pp = Paint::default();
            pp.set_anti_alias(true);
            pp.set_shader(sh);
            canvas.draw_rect(bounds, &pp);
        }
    }
    canvas.restore_to_count(pool_saved);

    // 3. Velvety continuous rotating multi-stop inner halo hugging all 4 edges & corners.
    let halo_angle = (time_s * 48.0) % 360.0;
    let halo_alpha = presence * breath * if is_dark { 0.72 } else { 0.62 };
    let halo_rrect = RRect::new_rect_xy(bounds.with_inset((2.0, 2.0)), (r - 2.0).max(0.0), (r - 2.0).max(0.0));
    if let Some(sh) = sweep_shader(
        (w * 0.5, h * 0.5),
        halo_angle,
        &[
            color4f(c_primary, halo_alpha),
            color4f(c_warm, halo_alpha * 0.95),
            color4f(c_pearl, (halo_alpha * 1.12).min(0.92)),
            color4f(c_cool, halo_alpha * 0.95),
            color4f(c_primary, halo_alpha * 0.85),
            color4f(c_warm, halo_alpha * 0.95),
            color4f(c_primary, halo_alpha),
        ],
        &[0.0, 0.16, 0.33, 0.52, 0.70, 0.86, 1.0],
    ) {
        let mut hp = Paint::default();
        hp.set_anti_alias(true);
        hp.set_style(PaintStyle::Stroke);
        hp.set_stroke_width(10.0 + 3.0 * breath + 4.0 * ignition);
        hp.set_shader(sh);
        if let Some(blur) = MaskFilter::blur(BlurStyle::Normal, 8.5, false) {
            hp.set_mask_filter(blur);
        }
        canvas.draw_rrect(halo_rrect, &hp);
    }

    // 4. Crisp liquid-light perimeter frame (`2.8 px` smooth multi-color gradient border).
    let rim_inset = 1.4f32;
    let rim_rrect = RRect::new_rect_xy(
        bounds.with_inset((rim_inset, rim_inset)),
        (r - rim_inset).max(0.0),
        (r - rim_inset).max(0.0),
    );
    let rim_angle = (time_s * 38.0) % 360.0;
    let rim_alpha = presence * (0.86 + 0.14 * breath);
    if let Some(sh) = sweep_shader(
        (w * 0.5, h * 0.5),
        rim_angle,
        &[
            color4f(c_primary, rim_alpha),
            color4f(c_warm, rim_alpha),
            color4f(c_pearl, rim_alpha),
            color4f(c_cool, rim_alpha),
            color4f(c_primary, rim_alpha * 0.88),
            color4f(c_warm, rim_alpha),
            color4f(c_primary, rim_alpha),
        ],
        &[0.0, 0.17, 0.34, 0.52, 0.69, 0.85, 1.0],
    ) {
        let mut rp = Paint::default();
        rp.set_anti_alias(true);
        rp.set_style(PaintStyle::Stroke);
        rp.set_stroke_width(2.8);
        rp.set_shader(sh);
        canvas.draw_rrect(rim_rrect, &rp);
    }

    // 5. Counter-gliding pearlescent specular filaments racing around the rim in opposite direction.
    let spec_angle = (360.0 - (time_s * 76.0) % 360.0) % 360.0;
    let spec_peak = (presence * if is_dark { 0.96 } else { 0.88 }).clamp(0.0, 1.0);
    if let Some(sh) = sweep_shader(
        (w * 0.5, h * 0.5),
        spec_angle,
        &[
            color4f(c_pearl, 0.0),
            color4f(c_pearl, spec_peak * 0.45),
            Color4f::new(1.0, 1.0, 1.0, spec_peak),
            color4f(c_pearl, 0.0),
            color4f(c_pearl, 0.0),
            color4f(c_cool, spec_peak * 0.55),
            Color4f::new(1.0, 1.0, 1.0, spec_peak * 0.85),
            color4f(c_pearl, 0.0),
            color4f(c_pearl, 0.0),
        ],
        &[0.0, 0.06, 0.12, 0.19, 0.48, 0.54, 0.60, 0.67, 1.0],
    ) {
        let mut sp = Paint::default();
        sp.set_anti_alias(true);
        sp.set_style(PaintStyle::Stroke);
        sp.set_stroke_width(1.6);
        sp.set_shader(sh);
        canvas.draw_rrect(rim_rrect, &sp);
    }

    canvas.restore_to_count(saved);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wake_ripple_clamps_to_unit_interval() {
        assert_eq!(wake_ripple_progress(-0.2), 0.0);
        assert_eq!(wake_ripple_progress(0.0), 0.0);
        let mid = wake_ripple_progress(motion::AGENT_WAKE_RIPPLE.as_secs_f32() * 0.5);
        assert!((mid - 0.5).abs() < 1e-4);
        assert_eq!(wake_ripple_progress(2.0), 1.0);
    }

    #[test]
    fn aurora_orbs_stay_finite_and_bounded() {
        for step in 0..20 {
            let t = step as f32 * 0.37;
            let orbs = aurora_orb_positions(t, 320.0, 38.0);
            for (x, y, r) in orbs {
                assert!(x.is_finite() && y.is_finite() && r.is_finite());
                assert!(x >= 0.0 && x <= 320.0);
                assert!(y >= 0.0 && y <= 38.0);
                assert!(r >= 38.0);
            }
        }
    }

    #[test]
    fn page_glow_palette_produces_distinct_luminous_neighbors() {
        // Test chromatic agent (Claude coral) and neutral agent (Cursor gray).
        for accent in [Color::from_rgb(0xd9, 0x77, 0x57), Color::from_rgb(0xa3, 0xa3, 0xa3)] {
            let [p, w, c, pearl] = page_glow_palette(accent, true);
            assert_ne!(p, w);
            assert_ne!(p, c);
            assert_ne!(w, c);
            assert_ne!(pearl, p);
        }
    }

    #[test]
    fn page_ignition_envelope_peaks_and_dissolves() {
        assert_eq!(page_ignition_envelope(0.0), 0.0);
        assert!(page_ignition_envelope(0.22) > 0.85);
        assert_eq!(page_ignition_envelope(0.90), 0.0);
    }
}
