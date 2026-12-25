/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The load bar: a small pill in the gap over a page card's top edge that says what the page's load is doing
//! (`Zendia/Documentation/LoadBar.md`). The old Zendia had Zen's grey pill there; this one speaks Zendia's colours
//! and says more, each state in one look:
//!
//! - **Waiting** for the site: a short pill in the primary green, breathing.
//! - **Building** the page: the pill widens into a track and fills from the left.
//! - **Slow**: the fill turns the secondary orange and a sheen keeps sweeping through it.
//! - **Finished**: the fill runs to the end, brightens, and the pill shrinks away.
//! - **Stopped**: the pill greys out and fades.
//! - **Crashed**: the pill turns red and fades.
//!
//! A tab an agent is driving loads in the agent's colour instead of the primary, so you can tell who is loading it.
//! The pill never sits on the page: it lives in the gap above the card, and takes no clicks.

use crate::ui::core_view::use_core;
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::panels::{DOCK_OVERLAY_LEVEL, active_agent_accent};
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, Rgba, ThemeRole, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::model::TabId;
use zendia_browser_core::page_load::{LoadOutcome, LoadSignal, OUTCOME_LINGER, PageLoad, SLOW_TO_ANSWER, describe};

/// Width of the pill while it waits for an answer.
const WAITING_WIDTH: f32 = 28.0;
/// Width of the track once the page comes in.
const TRACK_WIDTH: f32 = 76.0;
/// Pill height where the gap above the card leaves room for it.
const PILL_HEIGHT: f32 = 5.0;
/// Pill height where the card sits right under a toolbar: it fits the toolbar's bottom margin.
const THIN_PILL_HEIGHT: f32 = 3.0;
/// How long the pill takes to widen once the site answers.
const WIDEN: Duration = Duration::from_millis(320);
/// How long the pill takes to show up when a load starts.
const ENTER: Duration = Duration::from_millis(260);
/// A stop is only final once no finish follows it this soon (the engine says "not loading" just before "finished").
const STOP_GRACE: Duration = Duration::from_millis(150);
/// One breath of the waiting pill, and one pass of the slow sheen.
const CYCLE: Duration = Duration::from_millis(1200);

/// The free height above the page card, which the window knows and split panes need: a pane on the top row puts its
/// bar in it, a pane lower down in the gap between panes.
#[derive(Clone, Copy, PartialEq)]
pub struct LoadBarGap(pub State<f32>);

impl LoadBarGap {
    /// Provides the gap to the page below; the window sets it each render.
    pub fn provide() -> Self {
        let gap = use_state(|| crate::ui::chrome::layout::ELEMENT_SEPARATION);
        use_provide_context(move || LoadBarGap(gap))
    }

    /// The gap above the card, or the usual separation where no window provides one (the gallery).
    pub fn current() -> f32 {
        try_consume_context::<LoadBarGap>()
            .map(|gap| *gap.0.read())
            .unwrap_or(crate::ui::chrome::layout::ELEMENT_SEPARATION)
    }

    pub fn set(mut self, gap: f32) {
        self.0.set_if_modified(gap);
    }
}

/// Where the bar goes: centred over a span of its parent, its middle `center_y` px from the parent's top (negative is
/// above it, in the gap over the card).
#[derive(Clone, PartialEq)]
pub struct PageLoadBar {
    pub tab_id: TabId,
    /// Inset from the parent's left edge of the span to centre on.
    pub left: f32,
    /// Inset from the parent's right edge of the span to centre on.
    pub right: f32,
    /// Where the card's top edge is, from the parent's top.
    pub top: f32,
    /// Free height above the card: the pill sits in its middle, thinner where it is narrow.
    pub gap: f32,
    /// Dims the pill, for a split pane that is not the active one.
    pub dim: bool,
}

fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn since(now: Instant, at: Instant) -> f32 {
    now.saturating_duration_since(at).as_secs_f32()
}

/// How the pill looks at a moment, in px and 0..1 shares.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PillFrame {
    width: f32,
    /// How much of the track the fill covers; the waiting pill is all fill.
    fill: f32,
    /// How strongly the track behind the fill shows.
    track: f32,
    opacity: f32,
    scale_x: f32,
    /// Where the slow sheen's middle is, as a share of the track, when it shows.
    sheen: Option<f32>,
    /// How much the finish brightens the fill.
    glow: f32,
    tone: Tone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Primary,
    Slow,
    Stopped,
    Crashed,
}

/// The pill while the load runs (also a stop's first moments, until the stop is final).
fn running_frame(load: &PageLoad, now: Instant, reduce_motion: bool) -> PillFrame {
    let at_end = load.ended.map(|(_, at)| at);
    let clock = at_end.map_or(now, |at| at.min(now));
    let running = PageLoad { ended: None, ..*load };
    let signal = running.signal(clock).unwrap_or(LoadSignal::Waiting);
    let cycle = (since(now, load.started) / CYCLE.as_secs_f32()).fract();
    // A load that was slow to answer already shows the whole track; it keeps it once the answer comes.
    let answered_late = load
        .answered
        .is_some_and(|at| at.saturating_duration_since(load.started) >= SLOW_TO_ANSWER);
    let widened = if answered_late {
        1.0
    } else {
        load.answered
            .map_or(0.0, |at| ease_out(since(clock, at) / WIDEN.as_secs_f32()))
    };
    let slow = signal == LoadSignal::Slow;
    let width = if slow {
        TRACK_WIDTH
    } else {
        WAITING_WIDTH + (TRACK_WIDTH - WAITING_WIDTH) * widened
    };
    let breath = if reduce_motion {
        1.0
    } else {
        let tri = (2.0 * cycle - 1.0).abs();
        0.5 + 0.5 * smooth(tri)
    };
    let (fill, track, opacity) = match signal {
        LoadSignal::Waiting => (1.0, 0.0, breath),
        _ => {
            let fill = running.estimate(clock);
            // While waiting turns into building, the waiting pill becomes the start of the fill.
            let start = WAITING_WIDTH / width.max(1.0);
            let fill = start + (fill - start) * widened.max(if slow { 1.0 } else { 0.0 });
            (fill, if slow { 1.0 } else { widened }, 1.0)
        }
    };
    PillFrame {
        width,
        fill: fill.clamp(0.0, 1.0),
        track,
        opacity,
        scale_x: 1.0,
        sheen: (slow && !reduce_motion).then_some(-0.2 + 1.4 * cycle),
        glow: 0.0,
        tone: if slow { Tone::Slow } else { Tone::Primary },
    }
}

/// The pill at `now`, or `None` when it shows nothing.
fn frame(load: &PageLoad, now: Instant, reduce_motion: bool) -> Option<PillFrame> {
    let entered = smooth(since(now, load.started) / ENTER.as_secs_f32());
    let Some((outcome, at)) = load.ended else {
        let mut f = running_frame(load, now, reduce_motion);
        f.opacity *= entered;
        f.scale_x = 0.6 + 0.4 * entered;
        return Some(f);
    };
    let t = since(now, at);
    if t > OUTCOME_LINGER.as_secs_f32() {
        return None;
    }
    let before = running_frame(load, at, reduce_motion);
    Some(match outcome {
        LoadOutcome::Finished => {
            // Run the fill to the end (0.22 s), hold it bright (to 0.42 s), then shrink away to its middle.
            let run = ease_out(t / 0.22);
            let leave = smooth((t - 0.42) / (OUTCOME_LINGER.as_secs_f32() - 0.42));
            PillFrame {
                width: before.width + (TRACK_WIDTH - before.width) * run,
                fill: before.fill + (1.0 - before.fill) * run,
                track: before.track,
                opacity: 1.0 - leave,
                scale_x: 1.0 - 0.75 * leave,
                sheen: None,
                glow: run * (1.0 - leave),
                tone: Tone::Primary,
            }
        }
        LoadOutcome::Stopped if t < STOP_GRACE.as_secs_f32() => running_frame(load, now, reduce_motion),
        LoadOutcome::Stopped => {
            let fade = smooth((t - STOP_GRACE.as_secs_f32()) / 0.45);
            PillFrame {
                opacity: 1.0 - fade,
                scale_x: 1.0 - 0.3 * fade,
                sheen: None,
                tone: Tone::Stopped,
                ..before
            }
        }
        LoadOutcome::Crashed => {
            let fade = smooth((t - 0.3) / 0.6);
            PillFrame {
                width: TRACK_WIDTH,
                fill: 1.0,
                track: 1.0,
                opacity: 1.0 - fade,
                scale_x: 1.0,
                sheen: None,
                glow: 0.0,
                tone: Tone::Crashed,
            }
        }
    })
}

impl Component for PageLoadBar {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let (load, host, driven_accent) = {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::PAGE | SliceMask::TABS | SliceMask::PANELS);
            let load = model.page_loads.get(&self.tab_id).copied();
            let host = model.tab(self.tab_id).map(|tab| host_of(&tab.url)).unwrap_or_default();
            let driven = model.driving_tabs.contains_key(&self.tab_id);
            (load, host, driven.then(|| active_agent_accent(&model, &theme)))
        };

        // Redraws every frame while the load runs, and through its ending once; then stops asking for frames.
        let key = load.map(|load| (load.seq, load.ended.map(|(outcome, _)| outcome)));
        let ticker = use_animation_with_dependencies(&key, move |conf, key| {
            let running = key.is_some_and(|(_, ended)| ended.is_none());
            if running {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::restart());
            } else if key.is_some() {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
            } else {
                conf.on_creation(OnCreation::Finish);
            }
            AnimNum::new(0.0, 1.0)
                .duration(if running {
                    CYCLE
                } else {
                    OUTCOME_LINGER + Duration::from_millis(60)
                })
                .function(Function::Linear)
        });
        let _ = ticker.get().value();

        let now = Instant::now();
        let shown = load.and_then(|load| frame(&load, now, reduce_motion).map(|f| (load, f)));
        let Some((load, f)) = shown else {
            return rect().into_element();
        };
        let signal = load.signal(now).unwrap_or(LoadSignal::Finished);

        let primary = driven_accent
            .map(|c| Rgba::new(c.r(), c.g(), c.b(), c.a()))
            .unwrap_or_else(|| theme.rgba(ThemeRole::Accent));
        let fill_rgba = match f.tone {
            Tone::Primary => primary,
            Tone::Slow => theme.rgba(ThemeRole::Warning),
            Tone::Stopped => theme.rgba(ThemeRole::TextMuted),
            Tone::Crashed => theme.rgba(ThemeRole::Danger),
        };
        let fill_rgba = if f.glow > 0.0 {
            fill_rgba.mix(Rgba::rgb(255, 255, 255), 0.35 * f.glow)
        } else {
            fill_rgba
        };
        let fill_color = fill_rgba.to_color();
        let track_color = theme.rgba(ThemeRole::Text).with_alpha(0.16 * f.track).to_color();

        let roomy = self.gap >= PILL_HEIGHT + 2.0;
        let height = if roomy { PILL_HEIGHT } else { THIN_PILL_HEIGHT };
        let center_y = if roomy { -self.gap / 2.0 } else { -(height / 2.0) - 0.5 };
        let opacity = (f.opacity * if self.dim { 0.6 } else { 1.0 }).clamp(0.0, 1.0);

        let fill = rect()
            .width(Size::px((f.width * f.fill).max(height)))
            .height(Size::fill())
            .corner_radius(CornerRadius::new_all(999.0))
            .background(fill_color)
            .shadow(
                Shadow::new()
                    .blur(6.0 * f.glow)
                    .color(fill_rgba.with_alpha(0.7 * f.glow).to_color()),
            );
        let sheen = f.sheen.map(|middle| {
            let half = 0.22;
            let x = (middle - half) * f.width;
            rect()
                .position(Position::new_absolute().left(x).top(0.0))
                .width(Size::px(f.width * half * 2.0))
                .height(Size::percent(100.0))
                .background(
                    LinearGradient::new()
                        .angle(90.0)
                        .stop((Color::from_argb(0, 255, 255, 255), 0.0))
                        .stop((Color::from_argb(150, 255, 255, 255), 50.0))
                        .stop((Color::from_argb(0, 255, 255, 255), 100.0)),
                )
        });

        let pill = rect()
            .width(Size::px(f.width))
            .height(Size::px(height))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(track_color)
            .overflow(Overflow::Clip)
            .opacity(opacity)
            .scale((f.scale_x, 1.0))
            .a11y_role(AccessibilityRole::ProgressIndicator)
            .a11y_alt(describe(signal, &host))
            .child(fill)
            .maybe_child(sheen);

        rect()
            .position(
                Position::new_absolute()
                    .left(0.0)
                    .top(self.top + center_y - height / 2.0),
            )
            // With no gap, the card sits right under a toolbar whose address field reaches its edge: the pill then rides
            // over the field's bottom edge, above the toolbar, instead of hiding under it or covering the page.
            .layer(Layer::OverlayLevel(if roomy {
                DOCK_OVERLAY_LEVEL
            } else {
                CHROME_OVERLAY_LEVEL
            }))
            .width(Size::percent(100.0))
            .height(Size::px(height))
            .padding(Gaps::new(0.0, self.right, 0.0, self.left))
            .interactive(Interactive::No)
            .center()
            .child(pill)
            .into_element()
    }
}

/// The host a URL names, for the bar's spoken description.
fn host_of(url: &str) -> String {
    url.split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default()
        .trim_start_matches("www.")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_browser_core::page_load::SLOW_TO_BUILD;

    #[test]
    fn waiting_is_a_short_full_pill() {
        let t0 = Instant::now();
        let load = PageLoad::new(1, t0);
        let f = frame(&load, t0 + Duration::from_millis(400), false).unwrap();
        assert_eq!(f.width, WAITING_WIDTH);
        assert_eq!(f.fill, 1.0);
        assert_eq!(f.tone, Tone::Primary);
    }

    #[test]
    fn building_widens_and_fills_from_the_waiting_pill() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        load.answer(t0 + Duration::from_millis(500));
        let at_answer = frame(&load, t0 + Duration::from_millis(500), false).unwrap();
        assert!(
            (at_answer.width * at_answer.fill - WAITING_WIDTH).abs() < 0.5,
            "no jump at the answer"
        );
        let later = frame(&load, t0 + Duration::from_millis(1500), false).unwrap();
        assert_eq!(later.width, TRACK_WIDTH);
        assert!(later.fill > 0.4 && later.fill < 0.95);
    }

    #[test]
    fn slow_loads_turn_secondary_and_sweep() {
        let t0 = Instant::now();
        let load = PageLoad::new(1, t0);
        let f = frame(&load, t0 + SLOW_TO_ANSWER, false).unwrap();
        assert_eq!(f.tone, Tone::Slow);
        assert!(f.sheen.is_some());
        assert!(
            frame(&load, t0 + SLOW_TO_ANSWER, true).unwrap().sheen.is_none(),
            "no sweep with reduced motion"
        );
        let mut building = PageLoad::new(2, t0);
        building.answer(t0);
        assert_eq!(frame(&building, t0 + SLOW_TO_BUILD, false).unwrap().tone, Tone::Slow);
    }

    #[test]
    fn a_late_answer_keeps_the_whole_track() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        let answer = t0 + SLOW_TO_ANSWER + Duration::from_millis(500);
        load.answer(answer);
        let f = frame(&load, answer, false).unwrap();
        assert_eq!(f.width, TRACK_WIDTH);
        assert_eq!(f.tone, Tone::Primary, "the answer turns it back to building");
    }

    #[test]
    fn a_finish_runs_to_the_end_then_leaves() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        load.answer(t0);
        let end = t0 + Duration::from_millis(900);
        load.end(LoadOutcome::Finished, end);
        let full = frame(&load, end + Duration::from_millis(300), false).unwrap();
        assert_eq!(full.fill, 1.0);
        assert!(full.glow > 0.5);
        assert!(frame(&load, end + OUTCOME_LINGER + Duration::from_millis(1), false).is_none());
    }

    #[test]
    fn a_stop_waits_for_a_finish_before_greying() {
        let t0 = Instant::now();
        let mut load = PageLoad::new(1, t0);
        load.answer(t0);
        load.end(LoadOutcome::Stopped, t0 + Duration::from_millis(500));
        let early = frame(&load, t0 + Duration::from_millis(550), false).unwrap();
        assert_eq!(early.tone, Tone::Primary);
        let late = frame(&load, t0 + Duration::from_millis(800), false).unwrap();
        assert_eq!(late.tone, Tone::Stopped);
    }

    #[test]
    fn hosts_drop_scheme_path_and_www() {
        assert_eq!(host_of("https://www.example.com/a?b"), "example.com");
        assert_eq!(host_of("about:blank"), "about:blank");
    }
}
