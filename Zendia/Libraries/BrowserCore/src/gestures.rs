/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Touchpad gesture state machines for history swipe navigation and pinch-to-zoom.
//!
//! Thresholds, velocity physics, and indicator metrics follow Firefox 160's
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
/// Normalized distance the fingers must turn back toward the edge (8 px) to call off a swipe, or turn out again to
/// resume it. Firefox aborts on any backward velocity at lift (`widget.swipe.velocity-twitch-tolerance`), which a
/// resting finger's jitter trips; turning back by a distance is a decision the indicator can show.
pub const SWIPE_REVERSE_DISARM: f64 = 8.0 / SWIPE_WHOLE_PAGE_PIXEL_SIZE;
/// How far past [`SWIPE_SUCCESS_THRESHOLD`] a swipe goes (10 px), however far the fingers travel.
pub const SWIPE_MAX_OVERSHOOT: f64 = 10.0 / SWIPE_WHOLE_PAGE_PIXEL_SIZE;
/// How far below [`SWIPE_SUCCESS_THRESHOLD`] a ready swipe stays ready (4 px), so the indicator does not flicker.
pub const SWIPE_READY_HYSTERESIS: f64 = 4.0 / SWIPE_WHOLE_PAGE_PIXEL_SIZE;

/// Edge indicator horizontal start offset (`browser.swipe.navigation-icon-start-position`: `-40 px`).
pub const SWIPE_NAV_ICON_START_POS: f32 = -40.0;
/// Edge indicator horizontal end offset (`browser.swipe.navigation-icon-end-position`: `60 px`).
pub const SWIPE_NAV_ICON_END_POS: f32 = 60.0;
/// Edge indicator minimum circle radius (`browser.swipe.navigation-icon-min-radius`: `12 px`).
pub const SWIPE_NAV_ICON_MIN_RADIUS: f32 = 12.0;
/// Edge indicator maximum circle radius (`browser.swipe.navigation-icon-max-radius`: `20 px`).
pub const SWIPE_NAV_ICON_MAX_RADIUS: f32 = 20.0;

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
    Swiping(Swipe),
}

/// A horizontal history swipe in progress.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Swipe {
    tab_id: TabId,
    view_id: u64,
    direction: SwipeDirection,
    can_go_back: bool,
    can_go_forward: bool,
    /// Signed normalized amount, within [`allowed_range`].
    amount: f64,
    /// Smoothed signed finger velocity in amounts per second.
    velocity: f64,
    last_time_ms: u64,
    /// False once the fingers turned back toward the edge by [`SWIPE_REVERSE_DISARM`], true again once they turned
    /// out by as much.
    heading_out: bool,
    /// Progress where the fingers last turned: the furthest point while heading out, the nearest while heading back.
    turn_progress: f64,
    /// Releasing the fingers now navigates, as the indicator shows.
    ready: bool,
}

impl Swipe {
    /// Distance toward the navigation, `0.0` at the edge.
    fn progress(&self) -> f64 {
        self.amount * self.direction.target_sign()
    }

    fn advance(&mut self, finger_dx: f64, timestamp_ms: u64) {
        let dt_ms = timestamp_ms.saturating_sub(self.last_time_ms);
        let delta_amount = finger_dx / SWIPE_WHOLE_PAGE_PIXEL_SIZE;
        let (min_amount, max_amount) = allowed_range(self.can_go_back, self.can_go_forward, self.direction);
        self.amount = (self.amount + delta_amount).clamp(min_amount, max_amount);
        let inst_vel = if dt_ms > 0 {
            let dt_secs = (dt_ms as f64 / 1000.0).clamp(0.004, 0.15);
            delta_amount / dt_secs
        } else {
            self.velocity
        };
        self.velocity = if dt_ms > VELOCITY_STALE_MS {
            inst_vel
        } else {
            self.velocity * (1.0 - VELOCITY_SMOOTHING) + inst_vel * VELOCITY_SMOOTHING
        };
        self.last_time_ms = timestamp_ms;

        let progress = self.progress();
        if self.heading_out {
            self.turn_progress = self.turn_progress.max(progress);
            if self.turn_progress - progress >= SWIPE_REVERSE_DISARM {
                self.heading_out = false;
                self.turn_progress = progress;
            }
        } else {
            self.turn_progress = self.turn_progress.min(progress);
            if progress - self.turn_progress >= SWIPE_REVERSE_DISARM {
                self.heading_out = true;
                self.turn_progress = progress;
            }
        }
        self.update_ready();
    }

    fn update_ready(&mut self) {
        // Readiness holds a little below the threshold so the indicator does not flicker while the fingers rest on it.
        let threshold = if self.ready {
            SWIPE_SUCCESS_THRESHOLD - SWIPE_READY_HYSTERESIS
        } else {
            SWIPE_SUCCESS_THRESHOLD
        };
        self.ready = self.heading_out && self.progress() >= threshold;
    }

    /// Whether lifting the fingers at `timestamp_ms` navigates: when the indicator shows ready, or on a quick flick
    /// toward the navigation (`widget.swipe.success-velocity-contribution`). Fingers that turned back never navigate.
    fn succeeds_on_release(&self, timestamp_ms: u64) -> bool {
        if !self.heading_out {
            return false;
        }
        if self.ready {
            return true;
        }
        // Fingers that rested before lifting have no velocity left.
        if timestamp_ms.saturating_sub(self.last_time_ms) > VELOCITY_STALE_MS {
            return false;
        }
        let velocity = self.velocity * self.direction.target_sign();
        velocity > 0.0 && self.progress() + velocity * SWIPE_SUCCESS_VELOCITY_CONTRIBUTION >= SWIPE_SUCCESS_THRESHOLD
    }

    fn indicator(&self) -> SwipeIndicatorState {
        SwipeIndicatorState::from_amount(self.tab_id, self.view_id, self.direction, self.amount, self.ready)
    }

    fn committed(&self) -> SwipeOutcome {
        SwipeOutcome::Committed {
            tab_id: self.tab_id,
            view_id: self.view_id,
            direction: self.direction,
        }
    }

    fn cancelled(&self) -> SwipeOutcome {
        SwipeOutcome::Cancelled {
            tab_id: self.tab_id,
            view_id: self.view_id,
            direction: self.direction,
        }
    }
}

/// Stateful touchpad swipe-to-navigate tracker driven by engine-answered `MouseWheel` events.
///
/// Sign convention: `finger_dx > 0.0` means two fingers moved rightward (pulling Back from the left edge);
/// `finger_dx < 0.0` means two fingers moved leftward (pulling Forward from the right edge).
///
/// Every swipe the tracker shows ends in [`SwipeOutcome::Committed`] or [`SwipeOutcome::Cancelled`], so the indicator
/// never outlives it.
#[derive(Clone, Debug)]
pub struct SwipeNavigationTracker {
    mode: TrackerMode,
    /// The current gesture came with a `Started` phase, so it lasts until `Ended` however long the fingers rest.
    phased: bool,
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
            phased: false,
        }
    }

    /// Currently active visual indicator state, if a swipe is in progress.
    pub fn active_indicator(&self) -> Option<SwipeIndicatorState> {
        match &self.mode {
            TrackerMode::Swiping(swipe) => Some(swipe.indicator()),
            _ => None,
        }
    }

    /// Cancels any active swipe (e.g. on tab switch, tab close, or window blur).
    pub fn cancel(&mut self) -> SwipeOutcome {
        match std::mem::replace(&mut self.mode, TrackerMode::Idle) {
            TrackerMode::Swiping(swipe) => swipe.cancelled(),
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
        match phase {
            GesturePhase::Started => self.phased = true,
            GesturePhase::Ended | GesturePhase::Cancelled => self.phased = false,
            GesturePhase::Moved | GesturePhase::Momentum => {}
        }

        if !ctx.enabled || ctx.in_glance {
            return self.cancel();
        }

        // A swipe this step replaces still has to spring its indicator away, unless the step shows a new one.
        let mut discarded = SwipeOutcome::None;
        match phase {
            GesturePhase::Cancelled => return self.cancel(),
            GesturePhase::Ended => return self.finish_gesture(timestamp_ms),
            // Kinetic coasting after fingers lift never starts or updates a history swipe.
            GesturePhase::Momentum => return SwipeOutcome::None,
            // Cleanly terminate any stale gesture before starting the new one.
            GesturePhase::Started => discarded = self.cancel(),
            // Sources without phases have no end: a pause between steps ends the gesture.
            GesturePhase::Moved if !self.phased && self.paused_since_last_step(timestamp_ms) => {
                discarded = self.cancel()
            }
            GesturePhase::Moved => {}
        }

        let outcome = self.track_step(ctx, finger_dx, finger_dy, result, timestamp_ms, &mut discarded);
        match outcome {
            SwipeOutcome::None => discarded,
            outcome => outcome,
        }
    }

    fn paused_since_last_step(&self, timestamp_ms: u64) -> bool {
        let last_time_ms = match &self.mode {
            TrackerMode::Pending { last_time_ms, .. } | TrackerMode::Blocked { last_time_ms } => *last_time_ms,
            TrackerMode::Swiping(swipe) => swipe.last_time_ms,
            TrackerMode::Idle => return false,
        };
        timestamp_ms.saturating_sub(last_time_ms) > GESTURE_GAP_MS
    }

    fn track_step(
        &mut self,
        ctx: SwipeContext,
        finger_dx: f64,
        finger_dy: f64,
        result: WheelHandlingResult,
        timestamp_ms: u64,
        discarded: &mut SwipeOutcome,
    ) -> SwipeOutcome {
        // A step without motion (the start or end marker of a phased gesture) scrolled nothing, whatever the compositor
        // answered for it, so only a page that cancelled it claims the gesture.
        let has_motion = finger_dx != 0.0 || finger_dy != 0.0;
        let page_took_gesture = match result {
            WheelHandlingResult::Handled => has_motion,
            WheelHandlingResult::Cancelled => true,
            WheelHandlingResult::Accepted | WheelHandlingResult::Dropped => false,
        };

        // If the page scrolled or cancelled the wheel event, lock this entire gesture to the page.
        if page_took_gesture {
            let outcome = self.cancel();
            self.mode = TrackerMode::Blocked {
                last_time_ms: timestamp_ms,
            };
            return outcome;
        }

        if result == WheelHandlingResult::Dropped {
            return SwipeOutcome::None;
        }

        // Switching target view/tab mid-gesture resets state.
        match &self.mode {
            TrackerMode::Pending { view_id, .. } if *view_id != ctx.view_id => *discarded = self.cancel(),
            TrackerMode::Swiping(swipe) if swipe.view_id != ctx.view_id => *discarded = self.cancel(),
            _ => {}
        }

        match &mut self.mode {
            TrackerMode::Blocked { last_time_ms } => {
                *last_time_ms = timestamp_ms;
                SwipeOutcome::None
            }
            TrackerMode::Idle => {
                self.mode = TrackerMode::Pending {
                    tab_id: ctx.tab_id,
                    view_id: ctx.view_id,
                    travel_x: 0.0,
                    travel_y: 0.0,
                    last_time_ms: timestamp_ms,
                };
                if finger_dx == 0.0 && finger_dy == 0.0 {
                    // Zero-delta `Started` event: wait in Pending for actual motion.
                    return SwipeOutcome::None;
                }
                self.advance_pending(ctx, finger_dx, finger_dy, timestamp_ms)
            }
            TrackerMode::Pending { .. } => self.advance_pending(ctx, finger_dx, finger_dy, timestamp_ms),
            TrackerMode::Swiping(swipe) => {
                swipe.advance(finger_dx, timestamp_ms);
                SwipeOutcome::Updated(swipe.indicator())
            }
        }
    }

    /// Settles an unphased gesture after an idle pause (for sources that do not deliver `Ended`).
    pub fn settle_if_idle(&mut self, now_ms: u64) -> SwipeOutcome {
        if self.phased {
            return SwipeOutcome::None;
        }
        match &self.mode {
            TrackerMode::Swiping(swipe) if now_ms.saturating_sub(swipe.last_time_ms) >= GESTURE_GAP_MS => {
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
        let mut swipe = Swipe {
            tab_id,
            view_id,
            direction,
            can_go_back: ctx.can_go_back,
            can_go_forward: ctx.can_go_forward,
            amount,
            velocity,
            last_time_ms: timestamp_ms,
            heading_out: true,
            turn_progress: amount * direction.target_sign(),
            ready: false,
        };
        swipe.update_ready();
        self.mode = TrackerMode::Swiping(swipe);
        SwipeOutcome::Updated(swipe.indicator())
    }

    fn finish_gesture(&mut self, timestamp_ms: u64) -> SwipeOutcome {
        match std::mem::replace(&mut self.mode, TrackerMode::Idle) {
            TrackerMode::Swiping(swipe) if swipe.succeeds_on_release(timestamp_ms) => swipe.committed(),
            TrackerMode::Swiping(swipe) => swipe.cancelled(),
            _ => SwipeOutcome::None,
        }
    }
}

fn allowed_range(can_go_back: bool, can_go_forward: bool, direction: SwipeDirection) -> (f64, f64) {
    // Like `SwipeTracker::ClampToAllowedRange`, the swipe stays on its own side of the edge, but it stops just past the
    // threshold, where the indicator stops moving: turning back then moves the indicator back at once.
    let max = SWIPE_SUCCESS_THRESHOLD + SWIPE_MAX_OVERSHOOT;
    match direction {
        SwipeDirection::Back => (0.0, if can_go_back { max } else { 0.0 }),
        SwipeDirection::Forward => (if can_go_forward { -max } else { 0.0 }, 0.0),
    }
}

/// Action produced by [`PinchZoomTracker`] for one touchpad pinch event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PinchAction {
    /// Ignored (disabled, zero/non-finite delta, or gesture lifecycle boundary).
    None,
    /// Forward pinch zoom delta directly to Ladybird's engine via `view_enqueue_pinch_event`.
    Zoom { scale_delta: f64, continues_gesture: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum NativePinchState {
    #[default]
    None,
    Began,
    Zooming,
}

/// Minimal 3-state pinch pass-through matching Ladybird's `WebContentView::handle_native_gesture_event`
/// (`UI/Qt/WebContentView.cpp`), forwarding every pinch delta directly to the engine without any
/// deadzone or custom modifier hijack.
#[derive(Clone, Debug, Default)]
pub struct PinchZoomTracker {
    state: NativePinchState,
}

impl PinchZoomTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.state = NativePinchState::None;
    }

    /// Processes one pinch event with multiplicative `scale_delta` (`(scale / prev_scale) - 1.0`).
    pub fn on_pinch(&mut self, scale_delta: f64, phase: GesturePhase, _shift_held: bool, enabled: bool) -> PinchAction {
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
                self.state = NativePinchState::Began;
            }
            GesturePhase::Moved => {
                if self.state == NativePinchState::None {
                    self.state = NativePinchState::Began;
                }
            }
        }

        if !scale_delta.is_finite() || scale_delta == 0.0 {
            return PinchAction::None;
        }

        let continues_gesture = self.state == NativePinchState::Zooming;
        self.state = NativePinchState::Zooming;
        PinchAction::Zoom {
            scale_delta,
            continues_gesture,
        }
    }
}

/// Direction of a three-finger vertical touchpad swipe (`browser.gesture.swipe.up` / `.down`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalSwipeDirection {
    /// Swipe up -> scroll to top of page.
    Up,
    /// Swipe down -> scroll to bottom of page.
    Down,
}

/// Action resulting from a three-finger vertical swipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalSwipeAction {
    None,
    ScrollToTop,
    ScrollToBottom,
}

/// Resolves a three-finger vertical swipe into a page scroll action when gestures are enabled.
pub fn resolve_vertical_swipe(direction: VerticalSwipeDirection, enabled: bool) -> VerticalSwipeAction {
    if !enabled {
        return VerticalSwipeAction::None;
    }
    match direction {
        VerticalSwipeDirection::Up => VerticalSwipeAction::ScrollToTop,
        VerticalSwipeDirection::Down => VerticalSwipeAction::ScrollToBottom,
    }
}

/// Action resulting from a two-finger double tap (`browser.gesture.tap` on macOS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DoubleTapAction {
    None,
    ResetZoom,
}

/// Resolves a two-finger double tap into a zoom reset when pinch/zoom gestures are enabled.
pub fn resolve_double_tap(enabled: bool) -> DoubleTapAction {
    if enabled {
        DoubleTapAction::ResetZoom
    } else {
        DoubleTapAction::None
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
        // The indicator shows the distance only; the flick's speed carries it at the lift.
        assert!(matches!(
            outcome,
            SwipeOutcome::Updated(ind) if !ind.will_navigate && ind.direction == SwipeDirection::Back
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
        // Fingers turn back (-10px) just before lifting: amount is still 0.30 >= 0.25, but turning back by 8px calls
        // the swipe off, and the indicator shows it is no longer ready.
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

    fn drag(tracker: &mut SwipeNavigationTracker, c: SwipeContext, dx: f64, steps: u64, t0: u64) -> SwipeOutcome {
        let mut last = SwipeOutcome::None;
        for step in 1..=steps {
            last = tracker.on_wheel_finished(
                c,
                dx,
                0.0,
                GesturePhase::Moved,
                WheelHandlingResult::Accepted,
                t0 + step * 10,
            );
        }
        last
    }

    fn is_ready(outcome: SwipeOutcome) -> bool {
        matches!(outcome, SwipeOutcome::Updated(ind) if ind.will_navigate)
    }

    #[test]
    fn resting_then_turning_back_calls_off_the_swipe() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, false);
        let cancelled = SwipeOutcome::Cancelled {
            tab_id: TabId(7),
            view_id: 70,
            direction: SwipeDirection::Back,
        };

        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        assert!(is_ready(drag(&mut tracker, c, 8.0, 10, 0)));
        // The fingers rest well past the pause that ends a gesture without phases, then head back.
        let back = drag(&mut tracker, c, -4.0, 3, 600);
        assert!(matches!(back, SwipeOutcome::Updated(ind) if !ind.will_navigate));
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 700),
            cancelled
        );
        assert!(tracker.active_indicator().is_none());

        // Changing their mind again: out, back, then out past the threshold once more navigates.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 1000);
        assert!(is_ready(drag(&mut tracker, c, 8.0, 10, 1000)));
        assert!(!is_ready(drag(&mut tracker, c, -4.0, 4, 1200)));
        assert!(is_ready(drag(&mut tracker, c, 4.0, 4, 1300)));
        assert!(matches!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Accepted, 1400),
            SwipeOutcome::Committed { .. }
        ));
    }

    #[test]
    fn readiness_does_not_flicker_at_the_threshold() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, false);
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        // 51px is just past the 50px threshold.
        assert!(is_ready(drag(&mut tracker, c, 5.1, 10, 0)));
        // A resting finger jitters a pixel or two either way.
        for (i, dx) in [-1.0, 1.5, -2.0, 1.0, -1.5, 2.0].into_iter().enumerate() {
            let t = 200 + i as u64 * 10;
            let outcome = tracker.on_wheel_finished(c, dx, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, t);
            assert!(is_ready(outcome), "jitter step {i} lost readiness");
        }
    }

    #[test]
    fn a_new_gesture_springs_away_the_indicator_of_an_unfinished_one() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, false);
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 0);
        assert!(is_ready(drag(&mut tracker, c, 8.0, 10, 0)));
        // The end of that gesture never came; the next gesture is vertical, so it shows nothing of its own.
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Accepted, 2000),
            SwipeOutcome::Cancelled {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Back,
            }
        );
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 10.0, GesturePhase::Moved, WheelHandlingResult::Handled, 2010),
            SwipeOutcome::None
        );
        assert!(tracker.active_indicator().is_none());
    }

    #[test]
    fn handled_start_marker_without_motion_does_not_block_swipe() {
        let mut tracker = SwipeNavigationTracker::new();
        let c = ctx(true, false);

        // The compositor answers the zero-delta start of a touchpad gesture as handled; it scrolled nothing.
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Handled, 0),
            SwipeOutcome::None
        );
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
        assert!(last.is_some_and(|ind| ind.will_navigate));
        assert_eq!(
            tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Ended, WheelHandlingResult::Handled, 620),
            SwipeOutcome::Committed {
                tab_id: TabId(7),
                view_id: 70,
                direction: SwipeDirection::Back,
            }
        );

        // A page that cancels even the motionless start still claims the gesture.
        tracker.on_wheel_finished(c, 0.0, 0.0, GesturePhase::Started, WheelHandlingResult::Cancelled, 1000);
        assert_eq!(
            tracker.on_wheel_finished(c, 60.0, 0.0, GesturePhase::Moved, WheelHandlingResult::Accepted, 1020),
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
    fn pinch_forwards_directly_to_engine_without_deadzone() {
        let mut pinch = PinchZoomTracker::new();

        // Gesture begin with zero delta arms the gesture without emitting a zoom event.
        assert_eq!(
            pinch.on_pinch(0.0, GesturePhase::Started, false, true),
            PinchAction::None
        );

        // First non-zero delta streams immediately (no deadzone) with continues_gesture = false.
        assert_eq!(
            pinch.on_pinch(0.005, GesturePhase::Moved, false, true),
            PinchAction::Zoom {
                scale_delta: 0.005,
                continues_gesture: false,
            }
        );

        // Subsequent deltas stream with continues_gesture = true, even with Shift held (engine decides).
        assert_eq!(
            pinch.on_pinch(0.02, GesturePhase::Moved, true, true),
            PinchAction::Zoom {
                scale_delta: 0.02,
                continues_gesture: true,
            }
        );
        assert_eq!(pinch.on_pinch(0.0, GesturePhase::Ended, false, true), PinchAction::None);

        // Next gesture starts fresh with continues_gesture = false.
        assert_eq!(
            pinch.on_pinch(-0.01, GesturePhase::Started, false, true),
            PinchAction::Zoom {
                scale_delta: -0.01,
                continues_gesture: false,
            }
        );
        assert_eq!(
            pinch.on_pinch(-0.01, GesturePhase::Moved, false, true),
            PinchAction::Zoom {
                scale_delta: -0.01,
                continues_gesture: true,
            }
        );
        assert_eq!(
            pinch.on_pinch(0.0, GesturePhase::Cancelled, false, true),
            PinchAction::None
        );

        // Disabled setting suppresses everything.
        assert_eq!(
            pinch.on_pinch(0.2, GesturePhase::Started, false, false),
            PinchAction::None
        );
    }

    #[test]
    fn vertical_swipe_and_double_tap_respect_enabled_setting() {
        assert_eq!(
            resolve_vertical_swipe(VerticalSwipeDirection::Up, true),
            VerticalSwipeAction::ScrollToTop
        );
        assert_eq!(
            resolve_vertical_swipe(VerticalSwipeDirection::Down, true),
            VerticalSwipeAction::ScrollToBottom
        );
        assert_eq!(
            resolve_vertical_swipe(VerticalSwipeDirection::Up, false),
            VerticalSwipeAction::None
        );
        assert_eq!(resolve_double_tap(true), DoubleTapAction::ResetZoom);
        assert_eq!(resolve_double_tap(false), DoubleTapAction::None);
    }
}
