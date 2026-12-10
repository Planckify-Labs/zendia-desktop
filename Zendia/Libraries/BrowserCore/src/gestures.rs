/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Touchpad gesture state machines for history swipe navigation and pinch-to-zoom.
//!
//! Thresholds, velocity physics, twitch tolerance, and indicator metrics follow Firefox 160's
//! `SwipeTracker.cpp` (`widget.swipe.*`), `browser-gestureSupport.js` (`browser.swipe.navigation-icon-*`),
//! and `firefox.js` (`browser.gesture.pinch.*`), while rendering and spring motion live in Freya.

use crate::model::TabId;

/// Distance in logical CSS pixels equal to a full `1.0` swipe gesture (`widget.swipe.whole-page-pixel-size`).
pub const SWIPE_WHOLE_PAGE_PIXEL_SIZE: f64 = 200.0;
/// Normalized swipe amount required to commit history navigation (`kSwipeSuccessThreshold` in `SwipeTracker.cpp`
/// and `browser-gestureSupport.js:852`).
pub const SWIPE_SUCCESS_THRESHOLD: f64 = 0.25;
/// Weight (in seconds) of finger velocity in commit evaluation (`widget.swipe.success-velocity-contribution`).
pub const SWIPE_SUCCESS_VELOCITY_CONTRIBUTION: f64 = 0.05;
/// Reverse-velocity threshold above which lifting aborts the swipe (`widget.swipe.velocity-twitch-tolerance`).
pub const SWIPE_VELOCITY_TWITCH_TOLERANCE: f64 = 1e-7;

/// Edge indicator horizontal start offset (`browser.swipe.navigation-icon-start-position`: `-40 px`).
pub const SWIPE_NAV_ICON_START_POS: f32 = -40.0;
/// Edge indicator horizontal end offset (`browser.swipe.navigation-icon-end-position`: `60 px`).
pub const SWIPE_NAV_ICON_END_POS: f32 = 60.0;
/// Edge indicator minimum circle radius (`browser.swipe.navigation-icon-min-radius`: `12 px`).
pub const SWIPE_NAV_ICON_MIN_RADIUS: f32 = 12.0;
/// Edge indicator maximum circle radius (`browser.swipe.navigation-icon-max-radius`: `20 px`).
pub const SWIPE_NAV_ICON_MAX_RADIUS: f32 = 20.0;

/// Minimum cumulative pinch magnification in thousandths before zoom activates (`browser.gesture.pinch.threshold`: `25`).
pub const PINCH_THRESHOLD: f64 = 25.0;
/// Scale-delta deadzone equivalent to [`PINCH_THRESHOLD`] (`25 / 1000 = 0.025`, i.e. 2.5% scale change).
pub const PINCH_SCALE_DEADZONE: f64 = PINCH_THRESHOLD / 1000.0;

/// Finger travel in logical pixels before locking a touchpad scroll to horizontal vs vertical.
const AXIS_LOCK_PX: f64 = 4.0;
/// Horizontal travel must exceed vertical travel by this factor to start a history swipe.
const AXIS_DOMINANCE: f64 = 1.5;
/// Maximum gap (in ms) between consecutive events considered part of the same unphased gesture.
const GESTURE_GAP_MS: u64 = 250;
/// Pause (in ms) after which stored velocity decays to zero (user stopped fingers before lifting).
const VELOCITY_STALE_MS: u64 = 120;
/// Exponential smoothing factor for velocity updates.
const VELOCITY_SMOOTHING: f64 = 0.45;

/// Platform-neutral touchpad gesture phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GesturePhase {
    Started,
    Moved,
    Momentum,
    Ended,
    Cancelled,
}

/// Engine answer from `view_finish_handling_mouse_event`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelHandlingResult {
    /// Page did not scroll and did not cancel the wheel event; browser may treat it as a gesture.
    Accepted,
    /// Page or a scrollable container scrolled; gesture belongs to page scrolling.
    Handled,
    /// Page JS listener called `preventDefault()`; gesture belongs to the page.
    Cancelled,
    /// Document inactive / event dropped.
    Dropped,
}

/// History navigation direction for a horizontal touchpad swipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeDirection {
    /// Swiping fingers rightward (revealing the left-edge Back indicator).
    Back,
    /// Swiping fingers leftward (revealing the right-edge Forward indicator).
    Forward,
}

impl SwipeDirection {
    /// Signed target value matching Firefox's `SwipeSuccessTargetValue()`: `+1.0` for Back, `-1.0` for Forward.
    pub fn target_sign(self) -> f64 {
        match self {
            Self::Back => 1.0,
            Self::Forward => -1.0,
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Back => "back",
            Self::Forward => "forward",
        }
    }
}

/// Eligibility context captured when a wheel step is sent for a page surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwipeContext {
    pub tab_id: TabId,
    pub view_id: u64,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// True when the target surface is inside Glance (swipe navigation is disabled in Glance).
    pub in_glance: bool,
    /// User setting `"gestures.swipe_navigation"` (on by default).
    pub enabled: bool,
}

/// Visual state for Zendia's glass edge swipe navigation indicator.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwipeIndicatorState {
    pub tab_id: TabId,
    pub view_id: u64,
    pub direction: SwipeDirection,
    /// Normalized progress in `0.0..=1.0`, reaching `1.0` at [`SWIPE_SUCCESS_THRESHOLD`] (`0.25`).
    pub progress: f32,
    /// Horizontal offset from the pane edge (`-40 px` to `+60 px`, matching `browser.swipe.navigation-icon-*`).
    pub translate_px: f32,
    /// Indicator circle radius (`12 px` to `20 px`, matching `browser.swipe.navigation-icon-*`).
    pub radius_px: f32,
    /// True when releasing the fingers right now will navigate.
    pub will_navigate: bool,
}

impl SwipeIndicatorState {
    /// Builds indicator geometry from a normalized gesture amount and commit readiness.
    pub fn from_amount(
        tab_id: TabId,
        view_id: u64,
        direction: SwipeDirection,
        amount: f64,
        will_navigate: bool,
    ) -> Self {
        // Match `SwipeTracker-cpp.patch`: never display the ready threshold if reverse velocity would abort navigation.
        let mut display_amount = amount;
        if !will_navigate && display_amount.abs() >= SWIPE_SUCCESS_THRESHOLD {
            display_amount = 0.999 * SWIPE_SUCCESS_THRESHOLD * display_amount.signum();
        }
        let progress = ((display_amount.abs() / SWIPE_SUCCESS_THRESHOLD) as f32).clamp(0.0, 1.0);
        let translate_px = SWIPE_NAV_ICON_START_POS + progress * (SWIPE_NAV_ICON_END_POS - SWIPE_NAV_ICON_START_POS);
        let radius_px = SWIPE_NAV_ICON_MIN_RADIUS + progress * (SWIPE_NAV_ICON_MAX_RADIUS - SWIPE_NAV_ICON_MIN_RADIUS);
        Self {
            tab_id,
            view_id,
            direction,
            progress,
            translate_px,
            radius_px,
            will_navigate,
        }
    }
}

/// Result emitted by [`SwipeNavigationTracker`] after processing one completed wheel event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SwipeOutcome {
    /// No visible swipe state change.
    None,
    /// Swipe indicator is active and should be rendered at this progress.
    Updated(SwipeIndicatorState),
    /// Fingers lifted past threshold or with sufficient flick velocity: navigate!
    Committed {
        tab_id: TabId,
        view_id: u64,
        direction: SwipeDirection,
    },
    /// Swipe was aborted or lifted below threshold: spring the indicator away.
    Cancelled {
        tab_id: TabId,
        view_id: u64,
        direction: SwipeDirection,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TrackerMode {
    Idle,
    /// Accumulating early deltas before locking horizontal vs vertical.
    Pending {
        tab_id: TabId,
        view_id: u64,
        travel_x: f64,
        travel_y: f64,
        last_time_ms: u64,
    },
    /// Page scrolled (`Handled`), cancelled (`Cancelled`), or gesture was vertical: ignore rest of gesture.
    Blocked {
        last_time_ms: u64,
    },
    /// Actively tracking a horizontal history swipe.
    Swiping {
        tab_id: TabId,
        view_id: u64,
        direction: SwipeDirection,
        can_go_back: bool,
        can_go_forward: bool,
        amount: f64,
        velocity: f64,
        last_time_ms: u64,
    },
}

/// Evaluates whether a swipe at `(amount, velocity)` for `direction` succeeds according to Firefox's `SwipeTracker`.
pub fn compute_swipe_success(amount: f64, velocity: f64, direction: SwipeDirection) -> bool {
    let target = direction.target_sign();
    if velocity * target < -SWIPE_VELOCITY_TWITCH_TOLERANCE {
        return false;
    }
    (amount * target + velocity * target * SWIPE_SUCCESS_VELOCITY_CONTRIBUTION) >= SWIPE_SUCCESS_THRESHOLD
}

/// Stateful touchpad swipe-to-navigate tracker driven by engine-answered `MouseWheel` events.
///
/// Sign convention: `finger_dx > 0.0` means two fingers moved rightward (pulling Back from the left edge);
/// `finger_dx < 0.0` means two fingers moved leftward (pulling Forward from the right edge).
#[derive(Clone, Debug)]
pub struct SwipeNavigationTracker {
    mode: TrackerMode,
}

impl Default for SwipeNavigationTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl SwipeNavigationTracker {
    pub fn new() -> Self {
        Self {
            mode: TrackerMode::Idle,
        }
    }

    /// Currently active visual indicator state, if a swipe is in progress.
    pub fn active_indicator(&self) -> Option<SwipeIndicatorState> {
        match self.mode {
            TrackerMode::Swiping {
                tab_id,
                view_id,
                direction,
                amount,
                velocity,
                ..
            } => {
                let will_navigate = compute_swipe_success(amount, velocity, direction);
                Some(SwipeIndicatorState::from_amount(
                    tab_id,
                    view_id,
                    direction,
                    amount,
                    will_navigate,
                ))
            }
            _ => None,
        }
    }

    /// Cancels any active swipe (e.g. on tab switch, tab close, or window blur).
    pub fn cancel(&mut self) -> SwipeOutcome {
        let prev = std::mem::replace(&mut self.mode, TrackerMode::Idle);
        match prev {
            TrackerMode::Swiping {
                tab_id,
                view_id,
                direction,
                ..
            } => SwipeOutcome::Cancelled {
                tab_id,
                view_id,
                direction,
            },
            _ => SwipeOutcome::None,
        }
    }

    /// Processes a wheel event whose handling finished in the engine (`view_finish_handling_mouse_event`).
    pub fn on_wheel_finished(
        &mut self,
        ctx: SwipeContext,
        finger_dx: f64,
        finger_dy: f64,
        phase: GesturePhase,
        result: WheelHandlingResult,
        timestamp_ms: u64,
    ) -> SwipeOutcome {
        if !ctx.enabled || ctx.in_glance {
            return self.cancel();
        }

        // Start a fresh gesture if explicitly started or after a long pause (unphased sources).
        let timed_out = match self.mode {
            TrackerMode::Pending { last_time_ms, .. }
            | TrackerMode::Blocked { last_time_ms }
            | TrackerMode::Swiping { last_time_ms, .. } => timestamp_ms.saturating_sub(last_time_ms) > GESTURE_GAP_MS,
            TrackerMode::Idle => false,
        };
        if timed_out && phase != GesturePhase::Ended && phase != GesturePhase::Cancelled {
            self.mode = TrackerMode::Idle;
        }

        match phase {
            GesturePhase::Cancelled => return self.cancel(),
            GesturePhase::Ended => return self.finish_gesture(timestamp_ms),
            GesturePhase::Momentum => {
                // Kinetic coasting after fingers lift never starts or updates a history swipe.
                return SwipeOutcome::None;
            }
            GesturePhase::Started => {
                if !matches!(self.mode, TrackerMode::Idle) {
                    // Cleanly terminate any stale gesture before starting the new one.
                    self.mode = TrackerMode::Idle;
                }
            }
            GesturePhase::Moved => {}
        }

        // If the page scrolled or cancelled the wheel event, lock this entire gesture to the page.
        if matches!(result, WheelHandlingResult::Handled | WheelHandlingResult::Cancelled) {
            let outcome = match self.mode {
                TrackerMode::Swiping {
                    tab_id,
                    view_id,
                    direction,
                    ..
                } => SwipeOutcome::Cancelled {
                    tab_id,
                    view_id,
                    direction,
                },
                _ => SwipeOutcome::None,
            };
            self.mode = TrackerMode::Blocked {
                last_time_ms: timestamp_ms,
            };
            return outcome;
        }

        if result == WheelHandlingResult::Dropped {
            return SwipeOutcome::None;
        }

        // Switching target view/tab mid-gesture resets state.
        match self.mode {
            TrackerMode::Pending { view_id, .. } | TrackerMode::Swiping { view_id, .. } if view_id != ctx.view_id => {
                let _ = self.cancel();
            }
            _ => {}
        }

        match self.mode {
            TrackerMode::Blocked { .. } => {
                self.mode = TrackerMode::Blocked {
                    last_time_ms: timestamp_ms,
                };
                SwipeOutcome::None
            }
            TrackerMode::Idle => {
                if finger_dx == 0.0 && finger_dy == 0.0 {
                    // Zero-delta `Started` event: enter Pending and wait for actual motion.
                    self.mode = TrackerMode::Pending {
                        tab_id: ctx.tab_id,
                        view_id: ctx.view_id,
                        travel_x: 0.0,
                        travel_y: 0.0,
                        last_time_ms: timestamp_ms,
                    };
                    return SwipeOutcome::None;
                }
                self.mode = TrackerMode::Pending {
                    tab_id: ctx.tab_id,
                    view_id: ctx.view_id,
                    travel_x: 0.0,
                    travel_y: 0.0,
                    last_time_ms: timestamp_ms,
                };
                self.advance_pending(ctx, finger_dx, finger_dy, timestamp_ms)
            }
            TrackerMode::Pending { .. } => self.advance_pending(ctx, finger_dx, finger_dy, timestamp_ms),
            TrackerMode::Swiping {
                tab_id,
                view_id,
                direction,
                can_go_back,
                can_go_forward,
                amount,
                velocity,
                last_time_ms,
            } => {
                let dt_ms = timestamp_ms.saturating_sub(last_time_ms);
                let delta_amount = finger_dx / SWIPE_WHOLE_PAGE_PIXEL_SIZE;
                let (min_amount, max_amount) = allowed_range(can_go_back, can_go_forward, direction);
                let next_amount = (amount + delta_amount).clamp(min_amount, max_amount);
                let inst_vel = if dt_ms > 0 {
                    let dt_secs = (dt_ms as f64 / 1000.0).clamp(0.004, 0.15);
                    delta_amount / dt_secs
                } else {
                    velocity
                };
                let next_velocity = if dt_ms > VELOCITY_STALE_MS {
                    inst_vel
                } else {
                    velocity * (1.0 - VELOCITY_SMOOTHING) + inst_vel * VELOCITY_SMOOTHING
                };
                self.mode = TrackerMode::Swiping {
                    tab_id,
                    view_id,
                    direction,
                    can_go_back,
                    can_go_forward,
                    amount: next_amount,
                    velocity: next_velocity,
                    last_time_ms: timestamp_ms,
                };
                let will_navigate = compute_swipe_success(next_amount, next_velocity, direction);
                SwipeOutcome::Updated(SwipeIndicatorState::from_amount(
                    tab_id,
                    view_id,
                    direction,
                    next_amount,
                    will_navigate,
                ))
            }
        }
    }

    /// Settles an unphased gesture after an idle pause (for sources that do not deliver `Ended`).
    pub fn settle_if_idle(&mut self, now_ms: u64) -> SwipeOutcome {
        match self.mode {
            TrackerMode::Swiping { last_time_ms, .. } if now_ms.saturating_sub(last_time_ms) >= GESTURE_GAP_MS => {
                self.finish_gesture(now_ms)
            }
            _ => SwipeOutcome::None,
        }
    }

    fn advance_pending(
        &mut self,
        ctx: SwipeContext,
        finger_dx: f64,
        finger_dy: f64,
        timestamp_ms: u64,
    ) -> SwipeOutcome {
        let TrackerMode::Pending {
            tab_id,
            view_id,
            mut travel_x,
            mut travel_y,
            last_time_ms,
        } = self.mode
        else {
            return SwipeOutcome::None;
        };

        travel_x += finger_dx;
        travel_y += finger_dy;
        let ax = travel_x.abs();
        let ay = travel_y.abs();

        if ax.max(ay) < AXIS_LOCK_PX {
            self.mode = TrackerMode::Pending {
                tab_id,
                view_id,
                travel_x,
                travel_y,
                last_time_ms: timestamp_ms,
            };
            return SwipeOutcome::None;
        }

        // Vertical-dominant or diagonal gesture: block history swipe for the rest of this gesture.
        if ax < ay * AXIS_DOMINANCE {
            self.mode = TrackerMode::Blocked {
                last_time_ms: timestamp_ms,
            };
            return SwipeOutcome::None;
        }

        let direction = if travel_x > 0.0 {
            SwipeDirection::Back
        } else {
            SwipeDirection::Forward
        };
        let has_history = match direction {
            SwipeDirection::Back => ctx.can_go_back,
            SwipeDirection::Forward => ctx.can_go_forward,
        };
        if !has_history {
            self.mode = TrackerMode::Blocked {
                last_time_ms: timestamp_ms,
            };
            return SwipeOutcome::None;
        }

        let (min_amount, max_amount) = allowed_range(ctx.can_go_back, ctx.can_go_forward, direction);
        let amount = (travel_x / SWIPE_WHOLE_PAGE_PIXEL_SIZE).clamp(min_amount, max_amount);
        let dt_ms = timestamp_ms.saturating_sub(last_time_ms);
        let velocity = if dt_ms > 0 {
            let dt_secs = (dt_ms as f64 / 1000.0).clamp(0.004, 0.15);
            (finger_dx / SWIPE_WHOLE_PAGE_PIXEL_SIZE) / dt_secs
        } else {
            0.0
        };
        self.mode = TrackerMode::Swiping {
            tab_id,
            view_id,
            direction,
            can_go_back: ctx.can_go_back,
            can_go_forward: ctx.can_go_forward,
            amount,
            velocity,
            last_time_ms: timestamp_ms,
        };
        let will_navigate = compute_swipe_success(amount, velocity, direction);
        SwipeOutcome::Updated(SwipeIndicatorState::from_amount(
            tab_id,
            view_id,
            direction,
            amount,
            will_navigate,
        ))
    }

    fn finish_gesture(&mut self, timestamp_ms: u64) -> SwipeOutcome {
        let prev = std::mem::replace(&mut self.mode, TrackerMode::Idle);
        match prev {
            TrackerMode::Swiping {
                tab_id,
                view_id,
                direction,
                amount,
                velocity,
                last_time_ms,
                ..
            } => {
                // If the fingers rested motionless before lifting, zero out stale velocity so only distance counts.
                let effective_velocity = if timestamp_ms.saturating_sub(last_time_ms) > VELOCITY_STALE_MS {
                    0.0
                } else {
                    velocity
                };
                if compute_swipe_success(amount, effective_velocity, direction) {
                    SwipeOutcome::Committed {
                        tab_id,
                        view_id,
                        direction,
                    }
                } else {
                    SwipeOutcome::Cancelled {
                        tab_id,
                        view_id,
                        direction,
                    }
                }
            }
            _ => SwipeOutcome::None,
        }
    }
}

fn allowed_range(can_go_back: bool, can_go_forward: bool, direction: SwipeDirection) -> (f64, f64) {
    // Match `SwipeTracker::ClampToAllowedRange`: stay within [0, 1] for Back and [-1, 0] for Forward.
    match direction {
        SwipeDirection::Back => (0.0, if can_go_back { 1.0 } else { 0.0 }),
        SwipeDirection::Forward => (if can_go_forward { -1.0 } else { 0.0 }, 0.0),
    }
}

/// Action produced by [`PinchZoomTracker`] for one touchpad pinch event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PinchAction {
    /// Ignored (disabled, still inside threshold 25 deadzone, or gesture ended).
    None,
    /// Forward pinch zoom delta to the engine via `view_enqueue_pinch_event`.
    Zoom { scale_delta: f64, continues_gesture: bool },
    /// Shift+pinch past threshold: reset zoom (`browser.gesture.pinch.{in,out}.shift = cmd_fullZoomReset`).
    ResetZoom,
}

/// Stateful pinch-to-zoom filter implementing Firefox's `browser.gesture.pinch.threshold` (`25`) and Shift-reset.
#[derive(Clone, Debug, Default)]
pub struct PinchZoomTracker {
    active: bool,
    crossed_threshold: bool,
    latched_shift_reset: bool,
    accumulated_delta: f64,
}

impl PinchZoomTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.active = false;
        self.crossed_threshold = false;
        self.latched_shift_reset = false;
        self.accumulated_delta = 0.0;
    }

    /// Processes one pinch event with incremental `scale_delta` (e.g. `+0.05` = +5% zoom in, `-0.05` = -5% zoom out).
    pub fn on_pinch(&mut self, scale_delta: f64, phase: GesturePhase, shift_held: bool, enabled: bool) -> PinchAction {
        if !enabled {
            self.reset();
            return PinchAction::None;
        }

        match phase {
            GesturePhase::Ended | GesturePhase::Cancelled => {
                self.reset();
                return PinchAction::None;
            }
            GesturePhase::Momentum => return PinchAction::None,
            GesturePhase::Started => {
                self.reset();
                self.active = true;
            }
            GesturePhase::Moved => {
                if !self.active {
                    self.active = true;
                }
            }
        }

        if !scale_delta.is_finite() || scale_delta == 0.0 {
            return PinchAction::None;
        }

        if self.latched_shift_reset {
            return PinchAction::None;
        }

        if !self.crossed_threshold {
            self.accumulated_delta += scale_delta;
            if self.accumulated_delta.abs() >= PINCH_SCALE_DEADZONE {
                self.crossed_threshold = true;
                let flushed = std::mem::take(&mut self.accumulated_delta);
                if shift_held {
                    self.latched_shift_reset = true;
                    return PinchAction::ResetZoom;
                }
                return PinchAction::Zoom {
                    scale_delta: flushed,
                    continues_gesture: false,
                };
            }
            return PinchAction::None;
        }

        if shift_held {
            self.latched_shift_reset = true;
            return PinchAction::ResetZoom;
        }

        PinchAction::Zoom {
            scale_delta,
            continues_gesture: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(can_go_back: bool, can_go_forward: bool) -> SwipeContext {
        SwipeContext {
            tab_id: TabId(7),
            view_id: 70,
            can_go_back,
            can_go_forward,
            in_glance: false,
            enabled: true,
        }
    }

    #[test]
    fn slow_drag_below_threshold_cancels_on_end() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, true);

        // Started at t=0, slow drag totaling 30px (< 50px threshold = 0.25 * 200px) over 400ms.
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0),
            SwipeOutcome::None
        );
        let mut last_indicator = None;
        for step in 1..=6 {
            let t = step * 70;
            let outcome = tracker.on_wheel_finished(c, 5.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, t);
            if let SwipeOutcome::Updated(ind) = outcome {
                last_indicator = Some(ind);
            }
        }
        let ind = last_indicator.expect("indicator should be visible while pulling");
        assert_eq!(ind.direction, SwipeDirection::Back);
        assert!(!ind.will_navigate);
        assert!(ind.progress > 0.0 && ind.progress < 1.0);
        assert!(ind.translate_px > SWIPE_NAV_ICON_START_POS && ind.translate_px < SWIPE_NAV_ICON_END_POS);
        assert!(ind.radius_px > SWIPE_NAV_ICON_MIN_RADIUS && ind.radius_px < SWIPE_NAV_ICON_MAX_RADIUS);

        // Lifting fingers below threshold cancels.
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 450),
            SwipeOutcome::Cancelled {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Back,
            }
        );
        assert!(tracker.active_indicator().is_none());
    }

    #[test]
    fn slow_drag_past_threshold_commits_back_and_forward() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, true);

        // Slow Back drag: 60px over 600ms -> amount = 0.30 >= 0.25.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        let mut last = None;
        for step in 1..=6 {
            let outcome = tracker.on_wheel_finished(
                c,
                10.0,
                0.0,
                GesturePhase::Moved,
                WheelHandlingResult::Accepted,
                step * 100,
            );
            if let SwipeOutcome::Updated(ind) = outcome {
                last = Some(ind);
            }
        }
        let ind = last.expect("indicator");
        assert_eq!(ind.direction, SwipeDirection::Back);
        assert!(ind.will_navigate);
        assert!((ind.progress - 1.0).abs() < 1e-4);
        assert!((ind.translate_px - SWIPE_NAV_ICON_END_POS).abs() < 1e-3);
        assert!((ind.radius_px - SWIPE_NAV_ICON_MAX_RADIUS).abs() < 1e-3);

        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 620),
            SwipeOutcome::Committed {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Back,
            }
        );

        // Slow Forward drag: -60px over 600ms -> commits Forward.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 1000);
        for step in 1..=6 {
            tracker.on_wheel_finished(
                c,
                -10.0,
                0.0,
                GesturePhase::Moved,
                WheelHandlingResult::Accepted,
                1000 + step * 100,
            );
        }
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 1620),
            SwipeOutcome::Committed {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Forward,
            }
        );
    }

    #[test]
    fn fast_flick_below_distance_threshold_commits_via_velocity() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, false);

        // Only 30px distance (amount = 0.15 < 0.25), but fast over 20ms -> velocity contributes >= 0.10.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        tracker.on_wheel_finished(c, 15.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 10);
        let outcome = tracker.on_wheel_finished(c, 15.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 20);
        assert!(matches!(
            outcome,
            SwipeOutcome::Updated(ind) if ind.will_navigate && ind.direction == SwipeDirection::Back
        ));

        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 25),
            SwipeOutcome::Committed {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Back,
            }
        );
    }

    #[test]
    fn reverse_twitch_at_lift_aborts_even_past_distance_threshold() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, false);

        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        tracker.on_wheel_finished(c, 40.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 100);
        tracker.on_wheel_finished(c, 30.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 200);
        // Fingers twitch backward (-10px quickly) just before lifting: amount is still 0.30 >= 0.25,
        // but velocity is negative, so twitch tolerance aborts and clamps display below ready.
        let outcome = tracker.on_wheel_finished(c, -10.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 210);
        assert!(matches!(
            outcome,
            SwipeOutcome::Updated(ind) if !ind.will_navigate && ind.progress < 1.0
        ));
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 220),
            SwipeOutcome::Cancelled {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Back,
            }
        );
    }

    #[test]
    fn page_scrolled_or_cancelled_blocks_swipe_for_whole_gesture() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, true);

        // First step is Handled (carousel scrolled horizontally).
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        assert_eq!(
            tracker.on_wheel_finished(c, 15.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Handled, 20),
            SwipeOutcome::None
        );
        // Even if later steps in the same gesture hit the carousel's edge and return Accepted, no swipe starts.
        assert_eq!(
            tracker.on_wheel_finished(c, 60.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 40),
            SwipeOutcome::None
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 60),
            SwipeOutcome::None
        );

        // A page calling preventDefault() (Cancelled) also blocks swipe.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 200);
        assert_eq!(
            tracker.on_wheel_finished(c, 60.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Cancelled, 220),
            SwipeOutcome::None
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 240),
            SwipeOutcome::None
        );
    }

    #[test]
    fn no_history_in_direction_suppresses_swipe() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(false, false);

        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        assert_eq!(
            tracker.on_wheel_finished(c, 80.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 50),
            SwipeOutcome::None
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 100),
            SwipeOutcome::None
        );
    }

    #[test]
    fn glance_and_disabled_setting_suppress_swipe() {
        let mut tracker = SwipeNavigationTracker::new();
        let mut c = ctx(true, true);
        c.in_glance = true;

        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        assert_eq!(
            tracker.on_wheel_finished(c, 80.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 50),
            SwipeOutcome::None
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 80),
            SwipeOutcome::None
        );

        c.in_glance = false;
        c.enabled = false;
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 200);
        assert_eq!(
            tracker.on_wheel_finished(c, 80.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 250),
            SwipeOutcome::None
        );
    }

    #[test]
    fn vertical_scroll_and_momentum_do_not_trigger_swipe() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, true);

        // Vertical dominant scroll locks vertical even if user drifts sideways later.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        assert_eq!(
            tracker.on_wheel_finished(c, 5.0, 20.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 20),
            SwipeOutcome::None
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 80.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 40),
            SwipeOutcome::None
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 60),
            SwipeOutcome::None
        );

        // Momentum never initiates a swipe.
        assert_eq!(
            tracker.on_wheel_finished(c, 80.0, 0.0, GesturePhase::Momentum, WheelHandlingResult::Accepted, 100),
            SwipeOutcome::None
        );
    }

    #[test]
    fn pinch_respects_threshold_25_and_shift_resets() {
        let mut pinch = PinchZoomTracker::new();

        // Below threshold 25 (0.025): ignored.
        assert_eq!(
            pinch.on_pinch(0.01, GesturePhase::Started, false, true),
            PinchAction::None
        );
        assert_eq!(
            pinch.on_pinch(0.01, GesturePhase::Moved, false, true),
            PinchAction::None
        );

        // Crossing 0.025 flushes accumulated delta (0.03) with continues_gesture = false.
        match pinch.on_pinch(0.01, GesturePhase::Moved, false, true) {
            PinchAction::Zoom {
                scale_delta,
                continues_gesture,
            } => {
                assert!((scale_delta - 0.03).abs() < 1e-6);
                assert!(!continues_gesture);
            }
            other => panic!("expected Zoom, got {other:?}"),
        }

        // Subsequent deltas stream smoothly with continues_gesture = true.
        match pinch.on_pinch(0.02, GesturePhase::Moved, false, true) {
            PinchAction::Zoom {
                scale_delta,
                continues_gesture,
            } => {
                assert!((scale_delta - 0.02).abs() < 1e-6);
                assert!(continues_gesture);
            }
            other => panic!("expected Zoom, got {other:?}"),
        }
        assert_eq!(pinch.on_pinch(0.0, GesturePhase::Ended, false, true), PinchAction::None);

        // Shift+pinch past threshold triggers ResetZoom once and latches until Ended.
        assert_eq!(
            pinch.on_pinch(0.015, GesturePhase::Started, true, true),
            PinchAction::None
        );
        assert_eq!(
            pinch.on_pinch(0.015, GesturePhase::Moved, true, true),
            PinchAction::ResetZoom
        );
        assert_eq!(pinch.on_pinch(0.05, GesturePhase::Moved, true, true), PinchAction::None);
        assert_eq!(pinch.on_pinch(0.0, GesturePhase::Ended, true, true), PinchAction::None);

        // Disabled setting suppresses everything.
        assert_eq!(
            pinch.on_pinch(0.2, GesturePhase::Started, false, false),
            PinchAction::None
        );
    }
}
