/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Springs, as glisse moves its glass (`internal/spring.ts`): solved exactly each frame for the time since the last,
//! so they move the same at any frame rate. A spring set while one is in flight keeps its speed.

use std::time::Instant;

use freya::prelude::*;

use super::motion::{SpringSpec, stretch_for, time_scale};

/// A spring's displacement `x` from its target and velocity `v` after `dt` seconds, solved exactly.
pub fn solve(x: f32, v: f32, stiffness: f32, damping: f32, dt: f32) -> (f32, f32) {
    let (dt, x, v) = (dt as f64, x as f64, v as f64);
    let half = damping as f64 / 2.0;
    let discriminant = half * half - stiffness as f64;
    let (value, velocity) = if discriminant.abs() < 1e-4 {
        let decay = (-half * dt).exp();
        let b = v + half * x;
        (decay * (x + b * dt), decay * (v - half * b * dt))
    } else if discriminant > 0.0 {
        let root = discriminant.sqrt();
        let r1 = -half + root;
        let r2 = -half - root;
        let a = (v - r2 * x) / (r1 - r2);
        let b = x - a;
        (
            a * (r1 * dt).exp() + b * (r2 * dt).exp(),
            a * r1 * (r1 * dt).exp() + b * r2 * (r2 * dt).exp(),
        )
    } else {
        let omega = (-discriminant).sqrt();
        let decay = (-half * dt).exp();
        let cos = (omega * dt).cos();
        let sin = (omega * dt).sin();
        (
            decay * (x * cos + ((v + half * x) / omega) * sin),
            decay * (v * cos - ((half * v + stiffness as f64 * x) / omega) * sin),
        )
    };
    (value as f32, velocity as f32)
}

/// The gel's stretch with a spring's speed: a second spring whose target follows how fast the first moves, so it
/// stretches as it speeds up and squashes once as it stops.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Jelly {
    pub value: f32,
    pub velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
    /// The speed (the spring's units a second) that counts as a px a second.
    pub per_px: f32,
}

/// A damped spring's state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringState {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
    /// When it was last sent somewhere, for [`SpringState::arrived`].
    pub sent: Option<Instant>,
    /// Its stretch with speed, if it has one.
    pub jelly: Option<Jelly>,
    /// Peak coordinate magnitude seen during the current motion so pixel-scale springs settle cleanly
    /// at sub-pixel precision without burning ~150 ms of invisible sub-0.01 px tail frames.
    peak_scale: f32,
}

impl SpringState {
    pub fn new(value: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.0,
            stiffness,
            damping,
            sent: None,
            jelly: None,
            peak_scale: 1.0,
        }
    }

    pub fn with_spec(value: f32, spec: SpringSpec) -> Self {
        Self::new(value, spec.stiffness(), spec.damping())
    }

    pub fn moving(&self) -> bool {
        self.value != self.target
            || self.velocity != 0.0
            || self
                .jelly
                .is_some_and(|jelly| jelly.value != 0.0 || jelly.velocity != 0.0)
    }

    /// Whether it has got where it was sent, as people see it: once its perceptual duration has passed (Apple's
    /// completion), not when the last of its tail settles.
    pub fn arrived(&self) -> bool {
        if self.value == self.target && self.velocity == 0.0 {
            return true;
        }
        let duration = SpringSpec::physics(self.stiffness, self.damping).duration();
        self.sent
            .is_some_and(|sent| sent.elapsed().as_secs_f32() * time_scale() >= duration)
    }

    /// Advances by `dt` seconds, settling once within a ten-thousandth of the target and nearly still.
    pub fn advance(&mut self, dt: f32) {
        if !self.moving() {
            return;
        }
        if self.value != self.target || self.velocity != 0.0 {
            self.peak_scale = self.peak_scale.max(self.value.abs()).max(self.target.abs());
            let (value, velocity) = solve(
                self.value - self.target,
                self.velocity,
                self.stiffness,
                self.damping,
                dt,
            );
            self.value = self.target + value;
            self.velocity = velocity;
            let pos_tol = (self.peak_scale * 2e-4).clamp(1e-4, 0.05);
            let vel_tol = (self.peak_scale * 2e-3).clamp(1e-3, 0.5);
            if (self.value - self.target).abs() < pos_tol && self.velocity.abs() < vel_tol {
                self.value = self.target;
                self.velocity = 0.0;
                self.peak_scale = 1.0;
            }
        }
        if let Some(jelly) = &mut self.jelly {
            let aim = stretch_for(self.velocity * jelly.per_px);
            let (value, velocity) = solve(jelly.value - aim, jelly.velocity, jelly.stiffness, jelly.damping, dt);
            jelly.value = aim + value;
            jelly.velocity = velocity;
            if aim == 0.0 && jelly.value.abs() < 1e-4 && jelly.velocity.abs() < 1e-3 {
                jelly.value = 0.0;
                jelly.velocity = 0.0;
            }
        }
    }
}

/// A spring held in Freya state, moved a frame at a time while it's off its target.
#[derive(Clone, Copy, PartialEq)]
pub struct Spring {
    state: State<SpringState>,
    running: State<bool>,
}

impl Spring {
    /// The value now, read reactively.
    pub fn value(&self) -> f32 {
        self.state.read().value
    }

    pub fn peek(&self) -> SpringState {
        *self.state.peek()
    }

    /// How fast it's moving, units a second.
    pub fn velocity(&self) -> f32 {
        self.state.peek().velocity
    }

    /// How far its gel has stretched with its speed (a share of its length; below 0 while it squashes), read
    /// reactively. 0 unless [`Spring::jelly`] gave it one.
    pub fn stretch(&self) -> f32 {
        self.state.read().jelly.map(|jelly| jelly.value).unwrap_or(0.0)
    }

    /// Whether it has got where it was last sent, as people see it (its perceptual duration has passed), read
    /// reactively.
    pub fn arrived(&self) -> bool {
        self.state.read().arrived()
    }

    /// Moves on `spec` from now on.
    pub fn spec(&mut self, spec: SpringSpec) {
        self.tune(spec.stiffness(), spec.damping());
    }

    /// Gives it a gel that stretches with its speed and settles on `spec` (`None` takes it away). `per_px` turns its
    /// units into px: the px one unit spans.
    pub fn jelly(&mut self, spec: Option<SpringSpec>, per_px: f32) {
        let next = spec.map(|spec| (spec.stiffness(), spec.damping(), per_px));
        let now = self
            .state
            .peek()
            .jelly
            .map(|jelly| (jelly.stiffness, jelly.damping, jelly.per_px));
        if next == now {
            return;
        }
        let mut state = self.state.write();
        state.jelly = next.map(|(stiffness, damping, per_px)| Jelly {
            value: state.jelly.map(|jelly| jelly.value).unwrap_or(0.0),
            velocity: state.jelly.map(|jelly| jelly.velocity).unwrap_or(0.0),
            stiffness,
            damping,
            per_px,
        });
    }

    pub fn tune(&mut self, stiffness: f32, damping: f32) {
        {
            let state = self.state.peek();
            if state.stiffness == stiffness && state.damping == damping {
                return;
            }
        }
        let mut state = self.state.write();
        state.stiffness = stiffness;
        state.damping = damping;
    }

    /// Heads for `target`: at once if `instant`, and thrown at `velocity` (units a second) when given.
    pub fn set(&mut self, target: f32, instant: bool, velocity: Option<f32>) {
        {
            let mut state = self.state.write();
            if state.target != target || velocity.is_some() {
                state.sent = Some(Instant::now());
            }
            state.target = target;
            if let Some(velocity) = velocity {
                state.velocity = velocity;
            }
            if instant {
                state.value = target;
                state.velocity = 0.0;
                state.peak_scale = 1.0;
                if let Some(jelly) = &mut state.jelly {
                    jelly.value = 0.0;
                    jelly.velocity = 0.0;
                }
                return;
            }
        }
        self.run();
    }

    fn run(&mut self) {
        if *self.running.peek() || !self.state.peek().moving() {
            return;
        }
        self.running.set(true);
        let mut state = self.state;
        let mut running = self.running;
        // Read where frames come from here, not in the task: there the window may not be known.
        let ticker = RenderingTicker::get();
        let platform = Platform::get().current_window();
        spawn(async move {
            platform.send(UserEvent::RequestRedraw);
            let mut last = Instant::now();
            loop {
                ticker.tick().await;
                let now = Instant::now();
                let dt = (now - last).as_secs_f32().clamp(0.0, 0.1) * time_scale();
                last = now;
                let still = {
                    let mut spring = state.write();
                    spring.advance(dt);
                    !spring.moving()
                };
                if still {
                    break;
                }
                platform.send(UserEvent::RequestRedraw);
            }
            running.set(false);
        });
    }
}

/// A spring starting at `value`, with glisse's stiffness and damping.
pub fn use_spring(value: f32, stiffness: f32, damping: f32) -> Spring {
    let state = use_state(|| SpringState::new(value, stiffness, damping));
    let running = use_state(|| false);
    Spring { state, running }
}

/// A spring starting at `value`, moving on `spec`.
pub fn use_spring_spec(value: f32, spec: SpringSpec) -> Spring {
    use_spring(value, spec.stiffness(), spec.damping())
}

/// Runs `step` once a frame (given the seconds since the last) for as long as it says something still moves, and
/// asks for a frame after each. Starts nothing if `running` says a loop already runs.
pub fn drive<S: 'static>(mut state: State<S>, mut running: State<bool>, step: fn(&mut S, f32) -> bool) {
    if *running.peek() {
        return;
    }
    running.set(true);
    let ticker = RenderingTicker::get();
    let platform = Platform::get().current_window();
    spawn(async move {
        platform.send(UserEvent::RequestRedraw);
        let mut last = Instant::now();
        loop {
            ticker.tick().await;
            let now = Instant::now();
            let dt = (now - last).as_secs_f32().clamp(0.0, 0.1) * time_scale();
            last = now;
            let moving = step(&mut state.write(), dt);
            if !moving {
                break;
            }
            platform.send(UserEvent::RequestRedraw);
        }
        running.set(false);
    });
}

/// CSS's `cubic-bezier(x1, y1, x2, y2)` timing function at `t`.
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let bezier = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // Solve x(s) = t by bisection: exact enough at any frame.
    let (mut low, mut high) = (0.0f32, 1.0f32);
    let mut s = t;
    for _ in 0..40 {
        let x = bezier(x1, x2, s);
        if (x - t).abs() < 1e-6 {
            break;
        }
        if x < t {
            low = s;
        } else {
            high = s;
        }
        s = (low + high) / 2.0;
    }
    bezier(y1, y2, s)
}

/// A CSS transition between values: from where it was when it began to its target, over `duration`, eased.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionState {
    pub from: f32,
    pub to: f32,
    pub value: f32,
    pub started: Option<Instant>,
    pub duration: f32,
    pub ease: [f32; 4],
}

/// A value that follows its target as a CSS `transition` does.
#[derive(Clone, Copy, PartialEq)]
pub struct Transition {
    state: State<TransitionState>,
    running: State<bool>,
}

/// CSS's `ease`.
pub const EASE: [f32; 4] = [0.25, 0.1, 0.25, 1.0];
/// CSS's `ease-in-out`.
pub const EASE_IN_OUT: [f32; 4] = [0.42, 0.0, 0.58, 1.0];

impl Transition {
    pub fn value(&self) -> f32 {
        self.state.read().value
    }

    pub fn peek(&self) -> f32 {
        self.state.peek().value
    }

    /// Where it's heading.
    pub fn target(&self) -> f32 {
        self.state.peek().to
    }

    /// Heads for `to` over `seconds` with the given easing; 0 seconds jumps. Setting the target it already has does
    /// nothing, so a render may call this every time without rendering again.
    pub fn set(&mut self, to: f32, seconds: f32, ease: [f32; 4]) {
        {
            let unchanged = {
                let state = self.state.peek();
                state.to == to && (state.started.is_some() || state.value == to)
            };
            if unchanged {
                return;
            }
            let mut state = self.state.write();
            state.from = state.value;
            state.to = to;
            state.duration = seconds;
            state.ease = ease;
            if seconds <= 0.0 {
                state.value = to;
                state.started = None;
                return;
            }
            state.started = Some(Instant::now());
        }
        if *self.running.peek() {
            return;
        }
        self.running.set(true);
        let mut state = self.state;
        let mut running = self.running;
        let ticker = RenderingTicker::get();
        let platform = Platform::get().current_window();
        spawn(async move {
            platform.send(UserEvent::RequestRedraw);
            loop {
                ticker.tick().await;
                let done = {
                    let mut transition = state.write();
                    match transition.started {
                        None => true,
                        Some(started) => {
                            let t = (started.elapsed().as_secs_f32() * time_scale() / transition.duration).min(1.0);
                            let [x1, y1, x2, y2] = transition.ease;
                            transition.value =
                                transition.from + (transition.to - transition.from) * cubic_bezier(x1, y1, x2, y2, t);
                            if t >= 1.0 {
                                transition.value = transition.to;
                                transition.started = None;
                                true
                            } else {
                                false
                            }
                        }
                    }
                };
                if done {
                    break;
                }
                platform.send(UserEvent::RequestRedraw);
            }
            running.set(false);
        });
    }
}

pub fn use_transition(value: f32) -> Transition {
    let state = use_state(|| TransitionState {
        from: value,
        to: value,
        value,
        started: None,
        duration: 0.0,
        ease: EASE,
    });
    let running = use_state(|| false);
    Transition { state, running }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_settles_on_target() {
        let mut spring = SpringState::new(0.0, 676.0, 47.8);
        spring.target = 1.0;
        for _ in 0..240 {
            spring.advance(1.0 / 60.0);
        }
        assert_eq!(spring.value, 1.0);
        assert_eq!(spring.velocity, 0.0);
    }

    #[test]
    fn spring_matches_the_exact_solution_at_any_frame_rate() {
        // An underdamped spring from 0 to 1: x(t) = 1 - e^(-ζωt) (cos ω_d t + ζω/ω_d sin ω_d t).
        let spec = SpringSpec::new(0.4, 0.3);
        let (k, c) = (spec.stiffness() as f64, spec.damping() as f64);
        let exact = |t: f64| {
            let omega = k.sqrt();
            let zeta = c / (2.0 * omega);
            let damped = omega * (1.0 - zeta * zeta).sqrt();
            1.0 - (-zeta * omega * t).exp() * ((damped * t).cos() + zeta * omega / damped * (damped * t).sin())
        };
        for hz in [60.0f32, 144.0, 240.0] {
            let mut spring = SpringState::with_spec(0.0, spec);
            spring.target = 1.0;
            let frames = (0.3 * hz).round() as usize;
            for _ in 0..frames {
                spring.advance(1.0 / hz);
            }
            let t = frames as f64 / hz as f64;
            assert!((spring.value as f64 - exact(t)).abs() < 1e-3, "{hz} Hz");
        }
    }

    #[test]
    fn jelly_stretches_with_speed_and_settles() {
        let mut spring = SpringState::with_spec(0.0, SpringSpec::new(0.3, 0.0));
        spring.jelly = Some(Jelly {
            value: 0.0,
            velocity: 0.0,
            stiffness: SpringSpec::new(0.3, 0.3).stiffness(),
            damping: SpringSpec::new(0.3, 0.3).damping(),
            per_px: 1.0,
        });
        spring.target = 300.0;
        let mut most = 0.0f32;
        let mut least = 0.0f32;
        for _ in 0..240 {
            spring.advance(1.0 / 120.0);
            let jelly = spring.jelly.unwrap().value;
            most = most.max(jelly);
            least = least.min(jelly);
        }
        assert!(most > 0.05, "stretched {most}");
        assert!(least < 0.0, "squashed once as it stopped: {least}");
        for _ in 0..600 {
            spring.advance(1.0 / 120.0);
        }
        assert!(!spring.moving());
    }

    #[test]
    fn arrives_at_its_perceptual_duration() {
        let mut spring = SpringState::with_spec(0.0, SpringSpec::new(0.3, 0.3));
        assert!(spring.arrived());
        spring.target = 1.0;
        spring.sent = Some(Instant::now());
        assert!(!spring.arrived());
        spring.sent = Some(Instant::now() - std::time::Duration::from_millis(310));
        assert!(spring.moving() && spring.arrived());
    }

    #[test]
    fn bezier_ends() {
        assert_eq!(cubic_bezier(0.3, 1.4, 0.5, 1.0, 0.0), 0.0);
        assert_eq!(cubic_bezier(0.3, 1.4, 0.5, 1.0, 1.0), 1.0);
        // That curve overshoots.
        assert!(cubic_bezier(0.3, 1.4, 0.5, 1.0, 0.6) > 1.0);
    }
}
