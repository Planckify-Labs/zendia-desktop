/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native Skia agent motion primitives: [`WorkingOrb`], [`RollingText`], [`WorkingRow`], [`WorkingHeaderBeam`],
//! [`WorkingComposerAura`], [`AgentAvatarOrbit`], [`StreamingCursorOrb`], [`StepCardLiveOverlay`], and
//! [`AgentPageControlGlow`].
//!
//! - [`WorkingOrb`] is the agent's one working indicator: nine glowing dots dancing the [`OrbPhase`] choreography for
//!   what the agent is doing, gliding dot by dot from one choreography into the next.
//! - [`RollingText`] keeps shared prefix/suffix glyphs anchored while rolling changing middle glyphs per-glyph
//!   (staggered across 30% of `550 ms` with arriving & leaving glyphs, `±0.35 em` Y, `0.6↔1.0` scale, `±2°` rotation,
//!   and `200 ms` container width glide).
//! - [`WorkingRow`] is a card-less status row: a glowing dot orb whose choreography follows the status word
//!   ([`OrbPhase`]) and morphs dot by dot between words, the [`RollingText`] word, and the elapsed time.
//! - [`WorkingHeaderBeam`], [`WorkingComposerAura`], [`AgentAvatarOrbit`], [`StreamingCursorOrb`], and
//!   [`StepCardLiveOverlay`] bring the surrounding panel chrome alive while the agent works and run zero timers while
//!   idle or during deterministic gallery snapshots.

use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::skia::{linear, radial};
use crate::ui::panels::try_use_dock_state;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Canvas, Paint, PaintCap, PaintStyle, PathBuilder, SkColor, SkPathFillType};
use freya::prelude::*;
use skia_safe::{BlurStyle, ClipOp, Color4f, MaskFilter, Matrix, Point, RRect, Rect as SkRect, Shader, TileMode};
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};
use zendia_browser_core::agent::{format_duration_secs, shared_ends};
use zendia_browser_core::model::{ConversationStep, StepKind, StepStatus};

const FRAME_MS: u64 = 16; // ~60fps for the orb and page glow while they move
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
pub(crate) fn harmonic_accent(accent: Color, scheme: ResolvedScheme) -> Color {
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
// WorkingRow — Dot orb activity row (`AM-04`)
// ============================================================================

/// Number of dots every [`OrbPhase`] choreography draws, so any two phases can morph dot by dot.
pub(crate) const ORB_DOTS: usize = 9;

/// One dot of the working orb in orb space: `x`/`y` in `[-1, 1]`, `r` in px on a 24 px orb, `a` alpha, `tone` the
/// mix from the agent accent (`0`) to its harmonic companion (`1`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct OrbDot {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub a: f32,
    pub tone: f32,
}

fn orb_dot(x: f32, y: f32, r: f32, a: f32, tone: f32) -> OrbDot {
    OrbDot {
        x,
        y,
        r,
        a: a.clamp(0.0, 1.0),
        tone: tone.clamp(0.0, 1.0),
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The dot choreography for each working status word, so the orb tells you what the agent is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbPhase {
    /// Scattered dots gather into a ring.
    Starting,
    /// A ring of dots with a pulse running around it and a beating centre.
    Thinking,
    /// A 3×3 grid lit in reading order, line by line.
    Reading,
    /// Two dots in a slow binary orbit inside a faint ring of satellites.
    Pondering,
    /// Two meshed gears of dots turning against each other; a spark where they meet.
    Tinkering,
    /// A chain whose head is yanked and springs back, the rest trailing.
    Yanking,
    /// Dots falling through a sieve, shrinking as they pass.
    Sifting,
    /// Two strands interlacing like a helix.
    Weaving,
    /// A constellation lit star by star.
    Plotting,
    /// A melody line of bouncing note dots.
    Composing,
    /// Tangled dots straightening into a line and back.
    Untangling,
    /// A ring condensing into a drop that falls.
    Distilling,
    /// A pen dot tracing a figure eight with a fading trail.
    Sketching,
    /// The classic spinner ring with a fading tail.
    Buffering,
    /// Dots hopping across, lighting the ground where they land.
    Hopping,
    /// A needle dot passing through a turning ring.
    Threading,
    /// Bubbles drifting up.
    Musing,
}

impl OrbPhase {
    #[cfg(test)]
    pub(crate) const ALL: [OrbPhase; 17] = [
        OrbPhase::Starting,
        OrbPhase::Thinking,
        OrbPhase::Reading,
        OrbPhase::Pondering,
        OrbPhase::Tinkering,
        OrbPhase::Yanking,
        OrbPhase::Sifting,
        OrbPhase::Weaving,
        OrbPhase::Plotting,
        OrbPhase::Composing,
        OrbPhase::Untangling,
        OrbPhase::Distilling,
        OrbPhase::Sketching,
        OrbPhase::Buffering,
        OrbPhase::Hopping,
        OrbPhase::Threading,
        OrbPhase::Musing,
    ];

    /// Picks the choreography for a status word such as `"Distilling…"`; unknown words think.
    pub(crate) fn from_status(word: &str) -> Self {
        let word = word.trim().trim_end_matches('…').trim_end_matches('.').trim();
        match word.to_ascii_lowercase().as_str() {
            "starting" => OrbPhase::Starting,
            "reading" => OrbPhase::Reading,
            "pondering" => OrbPhase::Pondering,
            "tinkering" => OrbPhase::Tinkering,
            "yanking" => OrbPhase::Yanking,
            "sifting" => OrbPhase::Sifting,
            "weaving" => OrbPhase::Weaving,
            "plotting" => OrbPhase::Plotting,
            "composing" => OrbPhase::Composing,
            "untangling" => OrbPhase::Untangling,
            "distilling" => OrbPhase::Distilling,
            "sketching" => OrbPhase::Sketching,
            "buffering" => OrbPhase::Buffering,
            "hopping" => OrbPhase::Hopping,
            "threading" => OrbPhase::Threading,
            "musing" => OrbPhase::Musing,
            _ => OrbPhase::Thinking,
        }
    }

    /// Picks the choreography for a tool call from what its name says it does (`page_observe` reads, `grep` sifts,
    /// `page_navigate` hops); tools that say nothing think.
    pub(crate) fn for_tool(tool: &str) -> Self {
        let tool = tool.to_ascii_lowercase();
        let says = |words: &[&str]| words.iter().any(|word| tool.contains(word));
        if says(&["screenshot", "capture", "draw", "sketch", "image"]) {
            OrbPhase::Sketching
        } else if says(&["wait", "retry", "sleep", "poll"]) {
            OrbPhase::Buffering
        } else if says(&["search", "find", "grep", "glob", "query", "filter", "match"]) {
            OrbPhase::Sifting
        } else if says(&[
            "read",
            "observe",
            "extract",
            "snapshot",
            "serialized",
            "state",
            "fetch",
            "get",
            "view",
            "list",
        ]) {
            OrbPhase::Reading
        } else if says(&[
            "navigate", "open", "goto", "tab", "back", "forward", "reload", "url", "visit",
        ]) {
            OrbPhase::Hopping
        } else if says(&["plan", "todo", "task", "outline"]) {
            OrbPhase::Plotting
        } else if says(&[
            "act", "click", "type", "fill", "press", "select", "set", "edit", "write", "bash", "exec", "run", "patch",
        ]) {
            OrbPhase::Tinkering
        } else {
            OrbPhase::Thinking
        }
    }

    /// The choreography for what a conversation is doing now: its latest running step, or thinking between steps.
    pub(crate) fn for_conversation(steps: &[ConversationStep]) -> Self {
        steps
            .iter()
            .rev()
            .find(|s| {
                s.status == StepStatus::Running && matches!(s.kind, StepKind::ToolCall { .. } | StepKind::Thinking)
            })
            .map_or(OrbPhase::Thinking, |s| OrbPhase::for_step(&s.kind))
    }

    /// The choreography for a running conversation step: tool calls by their tool, thinking ponders.
    pub(crate) fn for_step(kind: &StepKind) -> Self {
        match kind {
            StepKind::ToolCall { tool } => OrbPhase::for_tool(tool),
            StepKind::Thinking => OrbPhase::Pondering,
            _ => OrbPhase::Thinking,
        }
    }
}

/// The orb's dots for `phase` at `t` seconds of row time; `local` is the time since this phase began.
pub(crate) fn orb_dots(phase: OrbPhase, t: f32, local: f32) -> [OrbDot; ORB_DOTS] {
    let mut dots = [OrbDot::default(); ORB_DOTS];
    let n = ORB_DOTS as f32;
    match phase {
        OrbPhase::Starting => {
            let k = smoothstep(0.0, 0.9, local);
            let ring = 0.62 + 0.08 * (t * 3.0).sin();
            for (i, d) in dots.iter_mut().take(8).enumerate() {
                let fi = i as f32;
                let ang = fi * TAU / 8.0 + t * 0.9;
                let scatter = fi * 2.399_963 + 0.7;
                let x = 0.98 * scatter.cos() * (1.0 - k) + ring * ang.cos() * k;
                let y = 0.98 * scatter.sin() * (1.0 - k) + ring * ang.sin() * k;
                *d = orb_dot(x, y, 1.2 + 0.4 * k, 0.25 + 0.6 * k, fi / 7.0);
            }
            dots[8] = orb_dot(0.0, 0.0, 2.4 * k * (0.8 + 0.2 * (t * 4.0).sin()), k, 0.0);
        }
        OrbPhase::Thinking => {
            for (i, d) in dots.iter_mut().take(8).enumerate() {
                let fi = i as f32;
                let ang = fi * TAU / 8.0 + t * 0.9;
                let bump = (0.5 + 0.5 * (TAU * (fi / 8.0 - t * 0.8)).cos()).powi(4);
                *d = orb_dot(
                    0.74 * ang.cos(),
                    0.74 * ang.sin(),
                    1.2 + 1.1 * bump,
                    0.3 + 0.7 * bump,
                    bump,
                );
            }
            dots[8] = orb_dot(0.0, 0.0, 1.7 + 0.6 * (t * 3.0).sin(), 0.85, 0.0);
        }
        OrbPhase::Reading => {
            // Nine grid slots plus one rest slot at the end of each pass.
            let cursor = (t * 2.6).rem_euclid(10.0);
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let (row, col) = ((i / 3) as f32, (i % 3) as f32);
                let lit = (1.0 - (fi - cursor).abs()).max(0.0);
                let read = if fi < cursor { 0.15 } else { 0.0 };
                *d = orb_dot(
                    -0.62 + 0.62 * col + 0.08 * lit,
                    -0.55 + 0.55 * row,
                    1.1 + 1.0 * lit,
                    0.25 + read + 0.65 * lit,
                    row / 2.0,
                );
            }
        }
        OrbPhase::Pondering => {
            let (cx, cy) = (0.18 * (t * 0.5).cos(), 0.18 * (t * 0.7).sin());
            let ang = t * 1.6;
            let (ox, oy) = (0.42 * ang.cos(), 0.42 * ang.sin());
            dots[0] = orb_dot(cx + ox, cy + oy, 2.3, 0.95, 0.0);
            dots[1] = orb_dot(cx - ox, cy - oy, 1.8, 0.8, 1.0);
            for (i, d) in dots.iter_mut().skip(2).enumerate() {
                let fi = i as f32;
                let a = fi * TAU / 7.0 - t * 0.35;
                *d = orb_dot(
                    0.88 * a.cos(),
                    0.88 * a.sin(),
                    0.8,
                    0.18 + 0.12 * (t * 1.3 + fi).sin(),
                    0.5,
                );
            }
        }
        OrbPhase::Tinkering => {
            for (i, d) in dots.iter_mut().take(8).enumerate() {
                let fi = (i % 4) as f32;
                let (cx, ang, tone) = if i < 4 {
                    (-0.5, fi * TAU / 4.0 + t * 2.2, 0.0)
                } else {
                    (0.5, fi * TAU / 4.0 + PI / 4.0 - t * 2.2, 1.0)
                };
                *d = orb_dot(cx + 0.34 * ang.cos(), 0.34 * ang.sin(), 1.3, 0.8, tone);
            }
            let spark = (0.5 + 0.5 * (4.0 * t * 2.2).cos()).powi(6);
            dots[8] = orb_dot(0.0, 0.0, 0.6 + 1.6 * spark, spark, 0.5);
        }
        OrbPhase::Yanking => {
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let v = (t - fi * 0.06).rem_euclid(1.5) / 1.5;
                let pull = if v < 0.18 {
                    motion::zendia_ease_out(v / 0.18, Ease::Out)
                } else {
                    let w = (v - 0.18) / 0.82;
                    (-5.0 * w).exp() * (w * 14.0).cos()
                };
                let base = -0.85 + 0.175 * fi;
                let lead = fi / (n - 1.0);
                *d = orb_dot(
                    base + (0.12 + 0.25 * lead) * pull,
                    0.08 * (base * 3.0 + t * 2.0).sin(),
                    1.1 + 0.6 * lead,
                    0.35 + 0.6 * lead,
                    lead,
                );
            }
        }
        OrbPhase::Sifting => {
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let col = (i % 3) as f32;
                let f = (t * 0.55 + fi * 0.37 + col * 0.13).fract();
                let y = -0.9 + 1.8 * f;
                *d = orb_dot(
                    -0.5 + 0.5 * col + 0.06 * (t * 2.0 + fi).sin(),
                    y,
                    1.0 + 0.7 * smoothstep(0.1, -0.1, y),
                    (PI * f).sin() * 0.9,
                    f,
                );
            }
        }
        OrbPhase::Weaving => {
            for (i, d) in dots.iter_mut().enumerate() {
                let strand = (i % 2) as f32;
                let x = -0.85 + 1.7 * (i as f32 / (n - 1.0));
                let ph = TAU * (x * 0.3 - t * 0.6) + strand * PI;
                let z = 0.5 + 0.5 * ph.cos();
                *d = orb_dot(x, 0.55 * ph.sin(), 1.0 + 0.8 * z, 0.3 + 0.65 * z, strand);
            }
        }
        OrbPhase::Plotting => {
            const STARS: [(f32, f32); ORB_DOTS] = [
                (-0.70, -0.35),
                (-0.30, -0.75),
                (0.20, -0.50),
                (0.68, -0.70),
                (0.75, -0.05),
                (0.35, 0.30),
                (0.62, 0.75),
                (-0.10, 0.65),
                (-0.62, 0.45),
            ];
            let cursor = (t * 2.2).rem_euclid(n + 2.0);
            for (i, (d, (sx, sy))) in dots.iter_mut().zip(STARS).enumerate() {
                let fi = i as f32;
                let age = cursor - fi;
                let b = if age >= 0.0 { (-age * 0.55).exp() } else { 0.0 };
                let drift = 0.03 * (t * 1.1 + fi * 1.9).sin();
                *d = orb_dot(sx + drift, sy - drift, 0.9 + 1.4 * b, 0.18 + 0.8 * b, fi / (n - 1.0));
            }
        }
        OrbPhase::Composing => {
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let ph = t * 3.0 + fi * 0.8;
                let swell = 0.5 + 0.5 * (ph + PI / 2.0).sin();
                *d = orb_dot(
                    -0.85 + 0.2125 * fi,
                    0.5 * ph.sin() * (0.6 + 0.4 * (t * 1.3 + fi * 0.35).sin()),
                    1.3 + 0.6 * swell,
                    0.5 + 0.45 * swell,
                    fi / (n - 1.0),
                );
            }
        }
        OrbPhase::Untangling => {
            let v = (t / 3.2).fract();
            let s = smoothstep(0.05, 0.35, v) * (1.0 - smoothstep(0.65, 0.95, v));
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let tx = 0.72 * (t * 1.3 * (1.0 + fi * 0.17) + fi).sin();
                let ty = 0.72 * (t * 1.7 * (1.0 + fi * 0.11) + fi * 2.0).cos();
                let (lx, ly) = (-0.8 + 0.2 * fi, 0.0);
                *d = orb_dot(
                    tx + (lx - tx) * s,
                    ty + (ly - ty) * s,
                    1.4,
                    0.45 + 0.45 * s,
                    fi / (n - 1.0),
                );
            }
        }
        OrbPhase::Distilling => {
            let v = (t / 1.8).fract();
            let squeeze = motion::zendia_ease_out((v / 0.6).min(1.0), Ease::InOut);
            let rad = 0.85 * (1.0 - 0.75 * squeeze);
            let fade = smoothstep(0.0, 0.12, v) * (1.0 - smoothstep(0.62, 0.72, v));
            for (i, d) in dots.iter_mut().take(8).enumerate() {
                let ang = i as f32 * TAU / 8.0 + t * 0.6;
                *d = orb_dot(
                    rad * ang.cos(),
                    rad * ang.sin(),
                    1.1 + 0.6 * squeeze,
                    (0.35 + 0.55 * squeeze) * fade,
                    squeeze,
                );
            }
            dots[8] = if v < 0.55 {
                let g = v / 0.55;
                orb_dot(0.0, 0.0, 0.6 + 1.6 * g, g, 0.0)
            } else {
                let w = (v - 0.55) / 0.45;
                orb_dot(0.0, 0.75 * w * w, 2.2 * (1.0 - 0.4 * w), (1.0 - w).sqrt(), w)
            };
        }
        OrbPhase::Sketching => {
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let tau = t * 2.0 - fi * 0.16;
                *d = orb_dot(
                    0.8 * tau.sin(),
                    0.45 * (2.0 * tau).sin(),
                    2.2 * (1.0 - fi / 10.0),
                    (1.0 - fi / n).powf(1.4),
                    fi / (n - 1.0),
                );
            }
        }
        OrbPhase::Buffering => {
            let head = (t * 11.2).rem_euclid(8.0);
            for (i, d) in dots.iter_mut().take(8).enumerate() {
                let fi = i as f32;
                let ang = fi * TAU / 8.0 - PI / 2.0;
                let b = (1.0 - (head - fi).rem_euclid(8.0) / 8.0).powi(2);
                *d = orb_dot(0.7 * ang.cos(), 0.7 * ang.sin(), 1.0 + 1.1 * b, 0.15 + 0.85 * b, b);
            }
            dots[8] = orb_dot(0.0, 0.0, 0.0, 0.0, 0.0);
        }
        OrbPhase::Hopping => {
            let mut hoppers = [(0.0f32, 0.0f32); 3];
            for (k, hop) in hoppers.iter_mut().enumerate() {
                let f = (t * 0.5 + k as f32 / 3.0).fract();
                let x = -0.85 + 1.7 * f;
                let lift = (PI * f * 3.0).sin().abs();
                *hop = (x, lift);
                dots[k] = orb_dot(x, 0.42 - 0.75 * lift, 1.8, (PI * f).sin().sqrt() * 0.95, k as f32 / 2.0);
            }
            for j in 0..6 {
                let x = -0.85 + 0.34 * j as f32;
                let glow = hoppers
                    .iter()
                    .map(|&(hx, lift)| (-((x - hx) / 0.15).powi(2)).exp() * (1.0 - lift))
                    .fold(0.0f32, f32::max);
                dots[3 + j] = orb_dot(x, 0.62, 0.8 + 0.6 * glow, 0.2 + 0.6 * glow, 0.5);
            }
        }
        OrbPhase::Threading => {
            for (i, d) in dots.iter_mut().take(7).enumerate() {
                let theta = i as f32 * TAU / 7.0 + t * 1.6;
                let z = 0.5 + 0.5 * theta.cos();
                *d = orb_dot(
                    0.2 * theta.cos(),
                    0.72 * theta.sin(),
                    1.1 + 0.6 * z,
                    0.3 + 0.5 * z,
                    1.0 - z,
                );
            }
            let f = (t * 0.6).fract();
            let x = -0.95 + 1.9 * f;
            let a = (PI * f).sin();
            dots[7] = orb_dot(x, 0.0, 2.0, a, 0.0);
            dots[8] = orb_dot((x - 0.22).max(-1.0), 0.0, 1.3, a * 0.5, 0.0);
        }
        OrbPhase::Musing => {
            for (i, d) in dots.iter_mut().enumerate() {
                let fi = i as f32;
                let f = (t * 0.22 + fi / n).fract();
                *d = orb_dot(
                    0.55 * (t * 0.8 + fi * 1.7).sin() * (0.4 + 0.6 * f),
                    0.9 - 1.8 * f,
                    0.8 + 1.6 * f,
                    (PI * f).sin() * 0.75,
                    f,
                );
            }
        }
    }
    dots
}

/// Blends two dot sets index by index for the morph between phases.
pub(crate) fn lerp_orb_dots(from: &[OrbDot; ORB_DOTS], to: &[OrbDot; ORB_DOTS], k: f32) -> [OrbDot; ORB_DOTS] {
    let k = k.clamp(0.0, 1.0);
    let mix = |a: f32, b: f32| a + (b - a) * k;
    let mut out = [OrbDot::default(); ORB_DOTS];
    for (o, (a, b)) in out.iter_mut().zip(from.iter().zip(to)) {
        *o = OrbDot {
            x: mix(a.x, b.x),
            y: mix(a.y, b.y),
            r: mix(a.r, b.r),
            a: mix(a.a, b.a),
            tone: mix(a.tone, b.tone),
        };
    }
    out
}

const ORB_MORPH_SECS: f32 = 0.5;

/// A glowing orb of [`ORB_DOTS`] dots dancing the [`OrbPhase`] choreography for what the agent is doing; when the phase
/// changes the dots glide into the new formation. It is the agent's one working indicator: the status row, a live step
/// group and a running step all use it. Runs no timer when idle or in a pinned gallery snapshot; under Reduce Motion
/// phases swap without the glide.
#[derive(Clone, PartialEq)]
pub struct WorkingOrb {
    pub phase: OrbPhase,
    pub accent: Color,
    pub size: f32,
    key: DiffKey,
}

impl KeyExt for WorkingOrb {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl WorkingOrb {
    pub(crate) fn new(phase: OrbPhase, accent: Color) -> Self {
        Self {
            phase,
            accent,
            size: 26.0,
            key: DiffKey::None,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

impl Component for WorkingOrb {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let static_snapshot = try_use_dock_state().is_some_and(|ds| *ds.freeze_motion.read());

        let mut anim_secs = use_state(|| 0.0f32);
        let mut clock_gen = use_state(|| 0u64);
        use_side_effect_with_deps(&static_snapshot, move |&snap| {
            let epoch = clock_gen.peek().wrapping_add(1);
            clock_gen.set(epoch);
            if snap {
                return;
            }
            let started = Instant::now();
            spawn(async move {
                loop {
                    if *clock_gen.peek() != epoch {
                        break;
                    }
                    anim_secs.set(started.elapsed().as_secs_f32());
                    timer(Duration::from_millis(FRAME_MS)).await;
                }
            });
        });
        let time_s = if static_snapshot { 1.15 } else { *anim_secs.read() };

        // `(from, to, switched_at, from_since)`: the phase the dots are leaving, the one they settle into, when the
        // phase changed, and when the leaving phase began (for its local clock).
        let phase = self.phase;
        let mut morph = use_state(|| (phase, phase, -ORB_MORPH_SECS, 0.0f32));
        let mut current = *morph.peek();
        if current.1 != phase {
            current = (current.1, phase, time_s, current.2.max(0.0));
            morph.set(current);
        }
        let (from, to, switched_at, from_since) = current;
        let morph_k = if static_snapshot || reduce_motion {
            1.0
        } else {
            motion::zendia_ease_out(((time_s - switched_at) / ORB_MORPH_SECS).clamp(0.0, 1.0), Ease::InOut)
        };
        let target = orb_dots(to, time_s, (time_s - switched_at.max(0.0)).max(0.0));
        let dots = if morph_k >= 1.0 {
            target
        } else {
            lerp_orb_dots(&orb_dots(from, time_s, time_s - from_since), &target, morph_k)
        };

        let accent = self.accent;
        let companion = harmonic_accent(accent, theme.scheme);
        let is_dark = theme.scheme.is_dark();
        let orb_cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_working_orb(
                    canvas,
                    ctx.size.width,
                    ctx.size.height,
                    &dots,
                    time_s,
                    accent,
                    companion,
                    is_dark,
                );
            }
        });

        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .interactive(Interactive::No)
            .background(Fill::Callback(orb_cb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Live status row shown at the bottom of the conversation trace while the agent is working (`AM-04`).
///
/// No card: a small orb of glowing dots, the rolling status word and the elapsed time. Each status word has its own dot
/// choreography ([`OrbPhase`]), and when the word changes the dots glide from one formation into the next.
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
        let static_snapshot = dock_state.is_some_and(|ds| *ds.freeze_motion.read());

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

        let accent = self.accent;
        let is_dark = theme.scheme.is_dark();

        let mut row_w = use_state(|| 280.0f32);
        let clock = has_clock.then(|| format_duration_secs(self.elapsed_secs));
        let clock_reserve = clock.as_ref().map_or(48.0, |c| 58.0 + c.chars().count() as f32 * 7.0);
        let max_status_w = (*row_w.read() - clock_reserve).max(68.0);
        let status_color = mix_rgb(theme.color(ThemeRole::Text), accent, if is_dark { 0.20 } else { 0.25 });
        let clock_opacity = if static_snapshot {
            1.0
        } else {
            clock_fade.get().value().clamp(0.0, 1.0)
        };

        rect()
            .width(Size::fill())
            .offset_y(rise_y)
            .opacity(opacity)
            .padding(Gaps::new(2.0, 2.0, 2.0, 0.0))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(30.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .on_sized(move |e: Event<SizedEventData>| {
                        let w = e.area.width();
                        if w > 40.0 && (*row_w.peek() - w).abs() > 1.0 {
                            row_w.set(w);
                        }
                    })
                    .child(WorkingOrb::new(OrbPhase::from_status(&self.status_word), accent).size(26.0))
                    .child(
                        rect().width(Size::flex(1.0)).overflow(Overflow::Clip).child(
                            RollingText::new(self.status_word.clone())
                                .font_size(12.5)
                                .font_weight(FontWeight::MEDIUM)
                                .max_width(max_status_w)
                                .color(status_color),
                        ),
                    )
                    .maybe_child(clock.map(|c| {
                        label()
                            .opacity(clock_opacity)
                            .text(c)
                            .font_size(11.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                    })),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Paints the working orb: a faint breathing accent glow, then each dot as a soft halo under a luminous core.
#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_working_orb(
    canvas: &Canvas,
    w: f32,
    h: f32,
    dots: &[OrbDot; ORB_DOTS],
    time_s: f32,
    accent: Color,
    companion: Color,
    is_dark: bool,
) {
    if w <= 1.0 || h <= 1.0 {
        return;
    }
    let (cx, cy) = (w * 0.5, h * 0.5);
    let half = w.min(h) * 0.5;
    let reach = half * 0.86;
    // Dots shrink slower than the orb so a small orb in a step row still reads as dots, not specks.
    let unit = (w.min(h) / 24.0).powf(0.6);
    let halo_spread = 2.0 + 0.8 * (w.min(h) / 26.0).min(1.0);

    let breath = 0.5 + 0.5 * (time_s * 1.7).sin();
    let glow_alpha = if is_dark {
        0.12 + 0.06 * breath
    } else {
        0.09 + 0.05 * breath
    };
    if let Some(sh) = radial(
        (cx, cy),
        half * 1.05,
        &[color4f(accent, glow_alpha), color4f(accent, 0.0)],
        &[0.0, 1.0],
    ) {
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(sh);
        canvas.draw_circle((cx, cy), half * 1.05, &paint);
    }

    let core_lift = if is_dark { 0.28 } else { 0.0 };
    let halo_alpha = if is_dark { 0.30 } else { 0.16 };
    for dot in dots {
        if dot.a <= 0.01 || dot.r <= 0.05 {
            continue;
        }
        let (x, y) = (cx + dot.x * reach, cy + dot.y * reach);
        let r = dot.r * unit;
        let col = mix_rgb(accent, companion, dot.tone);
        // On light surfaces pale dots vanish: deepen the tone and lift faint dots so the quiet ones still read.
        let (col, core_a) = if is_dark {
            (col, dot.a)
        } else {
            (mix_rgb(col, Color::BLACK, 0.14), dot.a.powf(0.6))
        };
        let halo_r = r * halo_spread;
        if let Some(sh) = radial(
            (x, y),
            halo_r,
            &[color4f(col, dot.a * halo_alpha), color4f(col, 0.0)],
            &[0.0, 1.0],
        ) {
            let mut halo = Paint::default();
            halo.set_anti_alias(true);
            halo.set_shader(sh);
            canvas.draw_circle((x, y), halo_r, &halo);
        }
        let mut core = Paint::default();
        core.set_anti_alias(true);
        core.set_color(sk_color_with_alpha(
            mix_rgb(col, Color::WHITE, core_lift * dot.a),
            core_a,
        ));
        canvas.draw_circle((x, y), r, &core);
    }
}

// ============================================================================
// WorkingHeaderBeam — A light under the panel header while the agent works
// ============================================================================

/// A light that glides along under the header while the agent works. At rest there is nothing to see: what scrolls
/// there dissolves instead of meeting a line (`SoftScroll`).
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

        if presence <= 0.005 {
            return rect().width(Size::fill()).height(Size::px(1.0));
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
    let s = if l > 0.5 {
        d / (2.0 - max - min)
    } else {
        d / (max + min)
    };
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
/// Three soft aurora bands (deep swell, curtain, liquid rim) pour in from the page edge. Each band's inner edge
/// undulates with interfering travelling waves and its colours slowly rotate, so the light moves like a tide instead
/// of framing the page as a fixed-width box. The tide surges inward when the agent takes control and recedes into
/// the edge as it fades out.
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
                    timer(Duration::from_millis(FRAME_MS)).await;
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

/// Point on the perimeter of a `w`×`h` rounded rect (corner radius `rad`) at arclength `s`, walked clockwise from the
/// top-left end of the top edge. Returns `(x, y, inward_nx, inward_ny, max_inset)`: on a corner arc an inset deeper
/// than `max_inset` would cross the arc's centre and fold the contour back on itself.
pub(crate) fn rrect_perimeter_point(w: f32, h: f32, rad: f32, s: f32) -> (f32, f32, f32, f32, f32) {
    let top = (w - 2.0 * rad).max(0.0);
    let side = (h - 2.0 * rad).max(0.0);
    let arc = 0.5 * PI * rad;
    let total = 2.0 * (top + side) + 4.0 * arc;
    let mut s = if total > 0.0 { s.rem_euclid(total) } else { 0.0 };
    let corner = |cx: f32, cy: f32, a: f32| {
        let (sin, cos) = a.sin_cos();
        (cx + rad * cos, cy + rad * sin, -cos, -sin, rad)
    };
    if s < top {
        return (rad + s, 0.0, 0.0, 1.0, f32::MAX);
    }
    s -= top;
    if s < arc {
        return corner(w - rad, rad, -0.5 * PI + s / rad);
    }
    s -= arc;
    if s < side {
        return (w, rad + s, -1.0, 0.0, f32::MAX);
    }
    s -= side;
    if s < arc {
        return corner(w - rad, h - rad, s / rad);
    }
    s -= arc;
    if s < top {
        return (w - rad - s, h, 0.0, -1.0, f32::MAX);
    }
    s -= top;
    if s < arc {
        return corner(rad, h - rad, 0.5 * PI + s / rad);
    }
    s -= arc;
    if s < side {
        return (0.0, h - rad - s, 1.0, 0.0, f32::MAX);
    }
    s -= side;
    if s < arc {
        return corner(rad, rad, PI + s / rad);
    }
    (rad, 0.0, 0.0, 1.0, f32::MAX)
}

/// One travelling wave running around the page perimeter: `wavelength` px, `speed` px/s (sign picks the direction).
#[derive(Clone, Copy)]
pub(crate) struct PerimeterWave {
    pub wavelength: f32,
    pub speed: f32,
    pub weight: f32,
    pub phase: f32,
}

/// One soft aurora band hugging the page edge; its inner edge undulates with the sum of `waves`.
struct GlowBand {
    depth: f32,
    swing: f32,
    blur: f32,
    alpha: f32,
    spin_deg_per_s: f32,
    waves: [PerimeterWave; 3],
}

/// Normalised sum of travelling waves at arclength `s` in `[-1, 1]`. Every wave fits a whole number of cycles into the
/// perimeter `total`, so the contour closes without a seam.
pub(crate) fn perimeter_wave(s: f32, total: f32, time_s: f32, waves: &[PerimeterWave]) -> f32 {
    let mut sum = 0.0;
    let mut weight = 0.0;
    for wave in waves {
        let cycles = (total / wave.wavelength.max(1.0)).round().max(1.0);
        sum += wave.weight * (TAU * cycles * (s - wave.speed * time_s) / total.max(1.0) + wave.phase).sin();
        weight += wave.weight.abs();
    }
    if weight > 0.0 { sum / weight } else { 0.0 }
}

/// Living page-control glow: soft aurora bands whose inner edge ripples in travelling waves, so the light pours in from
/// the page edge like a tide rather than framing it with a fixed-width box.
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

    let breath = 0.5 + 0.5 * (time_s * 1.1).sin();
    let ignition = page_ignition_envelope(time_s);
    // The tide surges inward when control starts, and recedes into the edge as the glow fades out.
    let reach = (0.35 + 0.65 * presence) * (1.0 + 0.7 * ignition);
    let max_depth = w.min(h) * 0.22;
    let light = if is_dark { 1.0 } else { 0.86 };

    let wave = |wavelength: f32, speed: f32, weight: f32, phase: f32| PerimeterWave {
        wavelength,
        speed,
        weight,
        phase,
    };
    let bands = [
        // Deep aurora: long, slow swells that drift one way while a shorter swell crosses them.
        GlowBand {
            depth: 24.0 + 6.0 * breath,
            swing: 30.0,
            blur: 14.0,
            alpha: 0.56,
            spin_deg_per_s: 21.0,
            waves: [
                wave(640.0, 58.0, 1.0, 0.0),
                wave(330.0, -41.0, 0.6, 1.7),
                wave(1500.0, 23.0, 0.8, 4.1),
            ],
        },
        // Curtain: tighter ripples running against the swells, so the two interfere and never repeat visibly.
        GlowBand {
            depth: 12.0 + 3.0 * breath,
            swing: 11.0,
            blur: 6.0,
            alpha: 0.58,
            spin_deg_per_s: -33.0,
            waves: [
                wave(290.0, -96.0, 1.0, 0.9),
                wave(170.0, 64.0, 0.5, 2.6),
                wave(820.0, 37.0, 0.6, 5.3),
            ],
        },
        // Liquid rim: a thin bright lip whose thickness ripples quickly; never fully gone, never uniform.
        GlowBand {
            depth: 3.6,
            swing: 2.6,
            blur: 1.8,
            alpha: 0.92,
            spin_deg_per_s: 47.0,
            waves: [
                wave(210.0, 132.0, 1.0, 0.4),
                wave(120.0, -84.0, 0.45, 3.2),
                wave(560.0, 51.0, 0.5, 1.1),
            ],
        },
    ];

    let saved = canvas.save();
    canvas.clip_rrect(outer_rrect, ClipOp::Intersect, true);

    let rotations: [[Color; 4]; 3] = [
        [c_primary, c_warm, c_cool, c_pearl],
        [c_warm, c_cool, c_pearl, c_primary],
        [c_pearl, c_primary, c_warm, c_cool],
    ];
    for (band, cols) in bands.iter().zip(rotations) {
        let deepest = ((band.depth + band.swing) * reach).min(max_depth);
        // A corner radius at least as deep as the band keeps its inner edge a smooth curve around the corners.
        let rad = r.max(deepest * 0.75).min(w.min(h) * 0.5);
        let total = 2.0 * ((w - 2.0 * rad).max(0.0) + (h - 2.0 * rad).max(0.0)) + 2.0 * PI * rad;
        let samples = ((total / 5.0).ceil() as usize).clamp(48, 1600);

        let pad = band.blur * 3.0 + 4.0;
        let mut pb = PathBuilder::new();
        pb.set_fill_type(SkPathFillType::EvenOdd);
        pb.move_to((-pad, -pad));
        pb.line_to((w + pad, -pad));
        pb.line_to((w + pad, h + pad));
        pb.line_to((-pad, h + pad));
        pb.close();
        for i in 0..samples {
            let s = total * i as f32 / samples as f32;
            let (x, y, nx, ny, limit) = rrect_perimeter_point(w, h, rad, s);
            let ripple = perimeter_wave(s, total, time_s, &band.waves);
            let depth = ((band.depth + band.swing * ripple) * reach)
                .clamp(0.6, max_depth)
                .min(limit);
            let p = (x + nx * depth, y + ny * depth);
            if i == 0 {
                pb.move_to(p);
            } else {
                pb.line_to(p);
            }
        }
        pb.close();
        let path = pb.detach();

        let a = (band.alpha * light * presence).clamp(0.0, 1.0);
        let spin = (time_s * band.spin_deg_per_s).rem_euclid(360.0);
        let [c0, c1, c2, c3] = cols;
        let Some(shader) = sweep_shader(
            (w * 0.5, h * 0.5),
            spin,
            &[
                color4f(c0, a),
                color4f(c1, a * 0.72),
                color4f(c3, a),
                color4f(c2, a * 0.62),
                color4f(c1, a * 0.95),
                color4f(c3, a * 0.70),
                color4f(c0, a),
            ],
            &[0.0, 0.15, 0.31, 0.47, 0.64, 0.82, 1.0],
        ) else {
            continue;
        };
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(shader);
        if let Some(blur) = MaskFilter::blur(BlurStyle::Normal, band.blur, false) {
            paint.set_mask_filter(blur);
        }
        canvas.draw_path(&path, &paint);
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
    fn every_orb_phase_stays_finite_and_inside_the_orb() {
        for phase in OrbPhase::ALL {
            for step in 0..240 {
                let t = step as f32 * 0.071;
                for dot in orb_dots(phase, t, t) {
                    assert!(
                        dot.x.is_finite() && dot.y.is_finite() && dot.r.is_finite(),
                        "{phase:?} at {t}"
                    );
                    assert!(
                        dot.x.abs() <= 1.05 && dot.y.abs() <= 1.05,
                        "{phase:?} dot {dot:?} at {t}"
                    );
                    assert!((0.0..=3.0).contains(&dot.r), "{phase:?} radius {} at {t}", dot.r);
                    assert!((0.0..=1.0).contains(&dot.a) && (0.0..=1.0).contains(&dot.tone));
                }
            }
        }
    }

    #[test]
    fn status_words_pick_their_own_orb_phase() {
        assert_eq!(OrbPhase::from_status("Starting…"), OrbPhase::Starting);
        assert_eq!(OrbPhase::from_status("Distilling…"), OrbPhase::Distilling);
        assert_eq!(OrbPhase::from_status("Reading..."), OrbPhase::Reading);
        assert_eq!(OrbPhase::from_status("Something new…"), OrbPhase::Thinking);
        // Every phase except the fallback is reachable from its own word.
        for phase in OrbPhase::ALL {
            let word = format!("{phase:?}…");
            assert_eq!(OrbPhase::from_status(&word), phase);
        }
    }

    #[test]
    fn tool_calls_pick_an_orb_phase_from_what_they_do() {
        assert_eq!(OrbPhase::for_tool("page_observe"), OrbPhase::Reading);
        assert_eq!(OrbPhase::for_tool("page.extract_links"), OrbPhase::Reading);
        assert_eq!(OrbPhase::for_tool("Grep"), OrbPhase::Sifting);
        assert_eq!(OrbPhase::for_tool("page.find_query"), OrbPhase::Sifting);
        assert_eq!(OrbPhase::for_tool("page_navigate"), OrbPhase::Hopping);
        assert_eq!(OrbPhase::for_tool("tab.activate"), OrbPhase::Hopping);
        assert_eq!(OrbPhase::for_tool("page_act"), OrbPhase::Tinkering);
        assert_eq!(OrbPhase::for_tool("Bash"), OrbPhase::Tinkering);
        assert_eq!(OrbPhase::for_tool("page_screenshot"), OrbPhase::Sketching);
        assert_eq!(OrbPhase::for_tool("page_wait"), OrbPhase::Buffering);
        assert_eq!(OrbPhase::for_tool("browser_retry"), OrbPhase::Buffering);
        assert_eq!(OrbPhase::for_tool("TodoWrite"), OrbPhase::Plotting);
        assert_eq!(OrbPhase::for_tool("mystery"), OrbPhase::Thinking);
        assert_eq!(OrbPhase::for_step(&StepKind::Thinking), OrbPhase::Pondering);
    }

    #[test]
    fn orb_morph_hits_both_ends() {
        let a = orb_dots(OrbPhase::Buffering, 0.4, 0.4);
        let b = orb_dots(OrbPhase::Weaving, 0.4, 0.4);
        let close = |x: &[OrbDot; ORB_DOTS], y: &[OrbDot; ORB_DOTS]| {
            x.iter().zip(y).all(|(p, q)| {
                [p.x - q.x, p.y - q.y, p.r - q.r, p.a - q.a, p.tone - q.tone]
                    .iter()
                    .all(|d| d.abs() < 1e-5)
            })
        };
        assert!(close(&lerp_orb_dots(&a, &b, 0.0), &a));
        assert!(close(&lerp_orb_dots(&a, &b, 1.0), &b));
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
    fn rrect_perimeter_walk_is_continuous_and_closes() {
        let (w, h, rad) = (900.0f32, 600.0f32, 40.0f32);
        let total = 2.0 * ((w - 2.0 * rad) + (h - 2.0 * rad)) + 2.0 * PI * rad;
        let steps = 4000;
        let mut prev = rrect_perimeter_point(w, h, rad, 0.0);
        for i in 1..=steps {
            let p = rrect_perimeter_point(w, h, rad, total * i as f32 / steps as f32);
            let gap = ((p.0 - prev.0).powi(2) + (p.1 - prev.1).powi(2)).sqrt();
            assert!(gap < total / steps as f32 * 1.5, "jump of {gap} at step {i}");
            assert!((p.2.hypot(p.3) - 1.0).abs() < 1e-3);
            // The inward normal points into the rect.
            assert!(p.0 + p.2 * 5.0 >= 0.0 && p.0 + p.2 * 5.0 <= w);
            assert!(p.1 + p.3 * 5.0 >= 0.0 && p.1 + p.3 * 5.0 <= h);
            prev = p;
        }
    }

    #[test]
    fn perimeter_wave_is_seamless_and_bounded() {
        let waves = [
            PerimeterWave {
                wavelength: 290.0,
                speed: -96.0,
                weight: 1.0,
                phase: 0.9,
            },
            PerimeterWave {
                wavelength: 170.0,
                speed: 64.0,
                weight: 0.5,
                phase: 2.6,
            },
        ];
        let total = 3137.0;
        for t in [0.0, 0.7, 5.3] {
            let start = perimeter_wave(0.0, total, t, &waves);
            let end = perimeter_wave(total, total, t, &waves);
            assert!((start - end).abs() < 1e-3);
            for i in 0..200 {
                let v = perimeter_wave(total * i as f32 / 200.0, total, t, &waves);
                assert!((-1.0..=1.0).contains(&v));
            }
        }
    }

    #[test]
    fn page_ignition_envelope_peaks_and_dissolves() {
        assert_eq!(page_ignition_envelope(0.0), 0.0);
        assert!(page_ignition_envelope(0.22) > 0.85);
        assert_eq!(page_ignition_envelope(0.90), 0.0);
    }
}
