/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Springs, as glisse moves its glass (`internal/spring.ts`): solved exactly each frame for the time since the last,
//! so they move the same at any frame rate. A spring set while one is in flight keeps its speed.

use std::time::Instant;

use freya::prelude::*;

/// A damped spring's state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringState {
    pub value: f32,
    pub target: f32,
    pub velocity: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl SpringState {
    pub fn new(value: f32, stiffness: f32, damping: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.0,
            stiffness,
            damping,
        }
    }

    pub fn moving(&self) -> bool {
        self.value != self.target || self.velocity != 0.0
    }

    /// Advances by `dt` seconds, settling once within a ten-thousandth of the target and nearly still.
    pub fn advance(&mut self, dt: f32) {
        if !self.moving() {
            return;
        }
        let (dt, x, v) = (dt as f64, (self.value - self.target) as f64, self.velocity as f64);
        let half = self.damping as f64 / 2.0;
        let discriminant = half * half - self.stiffness as f64;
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
                decay * (v * cos - ((half * v + self.stiffness as f64 * x) / omega) * sin),
            )
        };
        self.value = self.target + value as f32;
        self.velocity = velocity as f32;
        if (self.value - self.target).abs() < 1e-4 && self.velocity.abs() < 1e-3 {
            self.value = self.target;
            self.velocity = 0.0;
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
            state.target = target;
            if let Some(velocity) = velocity {
                state.velocity = velocity;
            }
            if instant {
                state.value = target;
                state.velocity = 0.0;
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
                let dt = (now - last).as_secs_f32().clamp(0.0, 0.1);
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
                            let t = (started.elapsed().as_secs_f32() / transition.duration).min(1.0);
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
    fn bezier_ends() {
        assert_eq!(cubic_bezier(0.3, 1.4, 0.5, 1.0, 0.0), 0.0);
        assert_eq!(cubic_bezier(0.3, 1.4, 0.5, 1.0, 1.0), 1.0);
        // That curve overshoots.
        assert!(cubic_bezier(0.3, 1.4, 0.5, 1.0, 0.6) > 1.0);
    }
}
