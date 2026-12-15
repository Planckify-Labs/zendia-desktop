/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Touchpad gesture integration for Freya page surfaces:
//! - [`emit_pinch_gesture`] / [`pinch_gesture_receiver`]: bridge from our vendored `freya-winit`
//!   `LaunchConfig::with_pinch_handler` pass-through (winit `WindowEvent::PinchGesture` on macOS/iOS +
//!   Wayland `zwp_pointer_gestures_v1` on Linux).
//! - [`PageGestureState`]: correlates sent wheel events (`input_id`) with `view_finish_handling_mouse_event`
//!   answers (`Accepted` vs `Handled`/`Cancelled`), drives [`SwipeNavigationTracker`] and [`PinchZoomTracker`],
//!   and invokes `navigation.back` / `navigation.forward` / `zoom.reset` or `view_enqueue_pinch_event`.
//! - [`SwipeNavigationOverlay`]: Zendia's Liquid Glass edge indicator with spring settle motion.

use crate::input;
use crate::ui::core_view::CoreView;
use crate::ui::kit::{Icon, IconSize, surface_glass};
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::page::surface_store::PageSurfaceContext;
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::animation::*;
use freya::prelude::*;
use hub_protocol::{Web_DevicePixelPoint, Web_EventResult};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::gestures::{
    GesturePhase, PinchAction, PinchZoomTracker, SWIPE_NAV_ICON_START_POS, SwipeContext, SwipeDirection,
    SwipeIndicatorState, SwipeNavigationTracker, SwipeOutcome, WheelHandlingResult,
};
use zendia_browser_core::model::TabId;

/// Freya multiplies touchpad pixel deltas by 2.0 (see `input.rs` and `ui/spaces/swipe.rs`).
const FREYA_TOUCHPAD_SPEED: f64 = 2.0;
/// Maximum pending wheel events kept waiting for `view_finish_handling_mouse_event`.
const MAX_PENDING_WHEELS: usize = 128;
/// First `input_id` of a touchpad wheel step. Drag events count their ids from 1 on the same views, and the Hub's
/// `view_release_input` names an id without its kind, so wheel steps keep a range of their own.
const WHEEL_INPUT_ID_BASE: u64 = 1 << 48;
/// Fallback settle pause for unphased pixel-scroll sources that never send `TouchPhase::Ended`.
const UNPHASED_SETTLE_DELAY: Duration = Duration::from_millis(260);
/// Maximum wait for an Automation World horizontal-scrollability probe before falling back to raw `Web_EventResult`.
const SCROLLABILITY_PROBE_TIMEOUT: Duration = Duration::from_millis(400);
/// How long a step may wait for its answer before the answered steps after it go ahead without it.
const ANSWER_WAIT_LIMIT_MS: u64 = 1000;
/// How long the end of a gesture may wait for its answer before the swipe settles without it.
const GESTURE_END_ANSWER_LIMIT: Duration = Duration::from_millis(1500);
/// Spring settle duration when the swipe indicator returns or commits off-screen.
const INDICATOR_SETTLE_DURATION: Duration = Duration::from_millis(220);

/// Callback that dispatches an asynchronous Automation World horizontal-scrollability probe for a Hub view.
pub type HorizontalScrollProber = Rc<dyn Fn(u64, u64, f64, f64, f64) -> bool>;

/// Raw touchpad pinch event delivered from [`PinchGesturePlugin`] (or a synthetic test driver).
#[derive(Clone, Copy, Debug)]
pub struct RawPinchGesture {
    pub delta: f64,
    pub phase: TouchPhase,
    pub cursor: CursorPoint,
    /// True when `cursor` is in physical window pixels (e.g. X11 XI2 `event_x`/`event_y`) and
    /// must be divided by the window's effective scale factor before logical hit-testing.
    pub cursor_is_physical: bool,
    pub modifiers: Modifiers,
}

type DirectPinchHandler = Rc<dyn Fn(RawPinchGesture)>;

thread_local! {
    static DIRECT_PINCH_HANDLERS: RefCell<std::collections::HashMap<zendia_browser_core::model::WindowId, DirectPinchHandler>> =
        RefCell::new(std::collections::HashMap::new());
}

/// Registers a zero-hop UI-thread pinch dispatcher for `window_id`.
pub fn register_window_pinch_handler(
    window_id: zendia_browser_core::model::WindowId,
    handler: impl Fn(RawPinchGesture) + 'static,
) {
    DIRECT_PINCH_HANDLERS.with(|handlers| {
        handlers.borrow_mut().insert(window_id, Rc::new(handler));
    });
}

/// Unregisters the zero-hop UI-thread pinch dispatcher for `window_id`.
pub fn unregister_window_pinch_handler(window_id: zendia_browser_core::model::WindowId) {
    DIRECT_PINCH_HANDLERS.with(|handlers| {
        handlers.borrow_mut().remove(&window_id);
    });
}

/// Dispatches a pinch gesture synchronously on the UI thread when a handler is registered for the
/// focused window (eliminating two async channel hops), falling back to [`emit_pinch_gesture`].
pub fn dispatch_pinch_gesture_immediate(event: RawPinchGesture) {
    let focused = crate::runtime::runtime()
        .core
        .model()
        .focused_window()
        .unwrap_or(zendia_browser_core::model::WindowId(1));
    let handler = DIRECT_PINCH_HANDLERS.with(|handlers| handlers.borrow().get(&focused).cloned());
    if let Some(handler) = handler {
        handler(event);
    } else {
        emit_pinch_gesture(event);
    }
}

fn pinch_channel() -> &'static (
    async_channel::Sender<RawPinchGesture>,
    async_channel::Receiver<RawPinchGesture>,
) {
    static CHAN: OnceLock<(
        async_channel::Sender<RawPinchGesture>,
        async_channel::Receiver<RawPinchGesture>,
    )> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

/// Returns the receiver end of the process-wide touchpad pinch event channel.
pub fn pinch_gesture_receiver() -> async_channel::Receiver<RawPinchGesture> {
    pinch_channel().1.clone()
}

/// Sends a pinch gesture event into the browser window's live gesture pipeline (used by `with_pinch_handler` and
/// synthetic QA scripts).
pub fn emit_pinch_gesture(event: RawPinchGesture) {
    let _ = pinch_channel().0.try_send(event);
}

/// Raw two-finger double-tap / smart-magnify gesture event (`browser.gesture.tap`).
#[derive(Clone, Debug)]
pub struct RawDoubleTapGesture {
    pub cursor: CursorPoint,
    pub modifiers: Modifiers,
}

fn double_tap_channel() -> &'static (
    async_channel::Sender<RawDoubleTapGesture>,
    async_channel::Receiver<RawDoubleTapGesture>,
) {
    static CHAN: OnceLock<(
        async_channel::Sender<RawDoubleTapGesture>,
        async_channel::Receiver<RawDoubleTapGesture>,
    )> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

pub fn double_tap_gesture_receiver() -> async_channel::Receiver<RawDoubleTapGesture> {
    double_tap_channel().1.clone()
}

pub fn emit_double_tap_gesture(event: RawDoubleTapGesture) {
    let _ = double_tap_channel().0.try_send(event);
}

/// Raw three-finger vertical swipe gesture (`browser.gesture.swipe.up` / `.down`).
#[derive(Clone, Debug)]
pub struct RawVerticalSwipeGesture {
    pub direction_up: bool,
    pub cursor: CursorPoint,
    pub modifiers: Modifiers,
}

fn vertical_swipe_channel() -> &'static (
    async_channel::Sender<RawVerticalSwipeGesture>,
    async_channel::Receiver<RawVerticalSwipeGesture>,
) {
    static CHAN: OnceLock<(
        async_channel::Sender<RawVerticalSwipeGesture>,
        async_channel::Receiver<RawVerticalSwipeGesture>,
    )> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

pub fn vertical_swipe_gesture_receiver() -> async_channel::Receiver<RawVerticalSwipeGesture> {
    vertical_swipe_channel().1.clone()
}

pub fn emit_vertical_swipe_gesture(event: RawVerticalSwipeGesture) {
    let _ = vertical_swipe_channel().0.try_send(event);
}

/// Converts Freya's `TouchPhase` to browser-core's platform-neutral [`GesturePhase`].
pub fn gesture_phase_from_touch(phase: TouchPhase) -> GesturePhase {
    match phase {
        TouchPhase::Started => GesturePhase::Started,
        TouchPhase::Moved => GesturePhase::Moved,
        TouchPhase::Ended => GesturePhase::Ended,
        TouchPhase::Cancelled => GesturePhase::Cancelled,
    }
}

/// Converts Hub's `Web_EventResult` to browser-core's [`WheelHandlingResult`].
pub fn wheel_result_from_hub(result: Web_EventResult) -> WheelHandlingResult {
    match result {
        Web_EventResult::Accepted => WheelHandlingResult::Accepted,
        Web_EventResult::Handled => WheelHandlingResult::Handled,
        Web_EventResult::Cancelled => WheelHandlingResult::Cancelled,
        Web_EventResult::Dropped => WheelHandlingResult::Dropped,
        // NB: The page took the wheel event but had nothing to scroll, so a sideways swipe may navigate.
        Web_EventResult::NothingToScroll => WheelHandlingResult::Accepted,
    }
}

#[derive(Clone, Copy, Debug)]
struct PendingWheelStep {
    ctx: SwipeContext,
    finger_dx: f64,
    finger_dy: f64,
    phase: GesturePhase,
    timestamp_ms: u64,
}

/// A sent wheel step, with the engine's answer once it came.
#[derive(Clone, Copy, Debug)]
struct PendingWheel {
    step: PendingWheelStep,
    answer: Option<Web_EventResult>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwipeSettleKind {
    Committed,
    Cancelled,
}

/// Snapshot kept in Freya state so the swipe indicator can animate its commit/cancel spring out before unmounting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwipeIndicatorSnapshot {
    pub indicator: SwipeIndicatorState,
    pub settling: Option<SwipeSettleKind>,
    pub seq: u64,
}

#[derive(Clone, Debug)]
enum ProbeState {
    Idle,
    /// Waiting for an Automation World `CanHorizontalScroll` reply to disambiguate Ladybird's compositor `Handled`
    /// result (upstream's `wheel.rs` returns `accepted: true` on `LetThroughByThePage` even for `NoScrollTarget`).
    Pending {
        probe_id: u64,
        view_id: u64,
        buffered: Vec<(PendingWheelStep, Web_EventResult)>,
        timeout_armed: bool,
    },
    Resolved {
        view_id: u64,
        can_scroll: bool,
    },
}

/// Window-scoped controller bridging Freya touchpad events, Hub acknowledgments, and core gesture state machines.
#[derive(Clone)]
pub struct PageGestureState {
    indicator: State<Option<SwipeIndicatorSnapshot>>,
    tracker: Rc<RefCell<SwipeNavigationTracker>>,
    pinch: Rc<RefCell<PinchZoomTracker>>,
    /// Sent steps by `input_id`, which counts up, so the first entry is the oldest step still to apply.
    pending_wheels: Rc<RefCell<BTreeMap<u64, PendingWheel>>>,
    probe_state: Rc<RefCell<ProbeState>>,
    prober: Option<HorizontalScrollProber>,
    next_input_id: Rc<Cell<u64>>,
    next_probe_id: Rc<Cell<u64>>,
    settle_seq: Rc<Cell<u64>>,
    unphased_gen: Rc<Cell<u64>>,
    gesture_is_phased: Rc<Cell<bool>>,
    /// Motion of steps the page merged into a later step (answered `Dropped`), owed to the next step it answers.
    coalesced_motion: Rc<Cell<(f64, f64)>>,
    start_instant: Instant,
}

impl PartialEq for PageGestureState {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.tracker, &other.tracker)
    }
}

/// Provides [`PageGestureState`] in Freya's context tree for the live browser window.
pub fn use_provide_page_gestures(prober: Option<HorizontalScrollProber>) -> PageGestureState {
    let indicator = use_state(|| None::<SwipeIndicatorSnapshot>);
    let state = use_hook(move || PageGestureState {
        indicator,
        tracker: Rc::new(RefCell::new(SwipeNavigationTracker::new())),
        pinch: Rc::new(RefCell::new(PinchZoomTracker::new())),
        pending_wheels: Rc::new(RefCell::new(BTreeMap::new())),
        probe_state: Rc::new(RefCell::new(ProbeState::Idle)),
        prober,
        next_input_id: Rc::new(Cell::new(WHEEL_INPUT_ID_BASE)),
        next_probe_id: Rc::new(Cell::new(1)),
        settle_seq: Rc::new(Cell::new(1)),
        unphased_gen: Rc::new(Cell::new(0)),
        gesture_is_phased: Rc::new(Cell::new(false)),
        coalesced_motion: Rc::new(Cell::new((0.0, 0.0))),
        start_instant: Instant::now(),
    });
    use_provide_context(|| state.clone());
    state
}

/// Reads the ambient [`PageGestureState`], if present (absent in standalone gallery cards).
pub fn try_use_page_gestures() -> Option<PageGestureState> {
    try_consume_context::<PageGestureState>()
}

impl PageGestureState {
    fn now_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    pub fn indicator(&self) -> State<Option<SwipeIndicatorSnapshot>> {
        self.indicator
    }

    /// Allocates an `input_id` and records a pixel-precision wheel step before sending it to the Hub.
    pub fn record_touchpad_wheel(
        &self,
        ctx: SwipeContext,
        css_local_pos: (f64, f64),
        freya_delta_x: f64,
        freya_delta_y: f64,
        phase: GesturePhase,
        core: &CoreView,
    ) -> u64 {
        let input_id = self.next_input_id.get();
        self.next_input_id
            .set(input_id.wrapping_add(1).max(WHEEL_INPUT_ID_BASE));
        let timestamp_ms = self.now_ms();
        let finger_dx = freya_delta_x / FREYA_TOUCHPAD_SPEED;
        let finger_dy = freya_delta_y / FREYA_TOUCHPAD_SPEED;
        if phase == GesturePhase::Started {
            *self.probe_state.borrow_mut() = ProbeState::Idle;
        }
        // Kick off a non-blocking scrollability probe on the first horizontal movement of an eligible gesture so we
        // can distinguish genuine horizontal scrolling from Ladybird's compositor returning `Handled` on `NoScrollTarget`.
        if ctx.enabled
            && !ctx.in_glance
            && matches!(phase, GesturePhase::Started | GesturePhase::Moved)
            && finger_dx != 0.0
            && finger_dx.abs() >= finger_dy.abs()
            && ((finger_dx > 0.0 && ctx.can_go_back) || (finger_dx < 0.0 && ctx.can_go_forward))
            && matches!(*self.probe_state.borrow(), ProbeState::Idle)
            && let Some(prober) = &self.prober
        {
            let probe_id = self.next_probe_id.get();
            self.next_probe_id.set(probe_id.wrapping_add(1).max(1));
            if prober(ctx.view_id, probe_id, css_local_pos.0, css_local_pos.1, finger_dx) {
                *self.probe_state.borrow_mut() = ProbeState::Pending {
                    probe_id,
                    view_id: ctx.view_id,
                    buffered: Vec::new(),
                    timeout_armed: false,
                };
            }
        }
        let step = PendingWheelStep {
            ctx,
            finger_dx,
            finger_dy,
            phase,
            timestamp_ms,
        };
        {
            let mut pending = self.pending_wheels.borrow_mut();
            if pending.len() >= MAX_PENDING_WHEELS {
                pending.pop_first();
            }
            pending.insert(input_id, PendingWheel { step, answer: None });
        }
        // The end of a gesture must settle the swipe even if its answer is lost, or the indicator stays up for good.
        if matches!(phase, GesturePhase::Ended | GesturePhase::Cancelled) {
            let me = self.clone();
            let core = core.clone();
            spawn(async move {
                timer(GESTURE_END_ANSWER_LIMIT).await;
                me.give_up_on_answers_through(input_id, &core);
            });
        }
        input_id
    }

    /// Handles `view_finish_handling_mouse_event` from the Hub for a `MouseWheel` event.
    pub fn on_wheel_finished(&self, view_id: u64, input_id: u64, result: Web_EventResult, core: &CoreView) {
        self.answer_step(view_id, input_id, result, core);
    }

    /// Handles the Hub's `view_release_input`. The compositor answers nothing for a wheel step it consumed whole (the end
    /// of a gesture that starts a fling, or a step that interrupts momentum), so a step released while still waiting
    /// for its answer was handled without the page; without this the end of a swipe never arrives.
    pub fn on_input_released(&self, view_id: u64, input_id: u64, core: &CoreView) {
        self.answer_step(view_id, input_id, Web_EventResult::Handled, core);
    }

    fn answer_step(&self, view_id: u64, input_id: u64, result: Web_EventResult, core: &CoreView) {
        if input_id == 0 {
            return;
        }
        {
            let mut pending = self.pending_wheels.borrow_mut();
            match pending.get_mut(&input_id) {
                Some(entry) if entry.step.ctx.view_id == view_id && entry.answer.is_none() => {
                    entry.answer = Some(result);
                }
                _ => return,
            }
        }
        self.apply_answered_steps(core);
    }

    /// Applies answered steps in the order they were sent. Answers come out of order: the compositor releases the end
    /// of a gesture it consumed at once, while the page may still be answering the steps before it. Applied early, the
    /// end would settle the swipe and the late steps would start a new one that no end ever settles.
    fn apply_answered_steps(&self, core: &CoreView) {
        loop {
            let (step, answer) = {
                let mut pending = self.pending_wheels.borrow_mut();
                let Some(head) = pending.first_entry() else {
                    return;
                };
                let answer = match head.get().answer {
                    Some(answer) => answer,
                    None => {
                        let waited_ms = self.now_ms().saturating_sub(head.get().step.timestamp_ms);
                        let later_answered = pending.values().any(|entry| entry.answer.is_some());
                        if waited_ms <= ANSWER_WAIT_LIMIT_MS || !later_answered {
                            return;
                        }
                        Web_EventResult::Dropped
                    }
                };
                let Some((_, head)) = pending.pop_first() else {
                    return;
                };
                (head.step, answer)
            };
            self.apply_answer(step, answer, core);
        }
    }

    /// Settles the gesture ending at `input_id` when its steps' answers are overdue, as if the page dropped them.
    fn give_up_on_answers_through(&self, input_id: u64, core: &CoreView) {
        {
            let mut pending = self.pending_wheels.borrow_mut();
            if !pending.contains_key(&input_id) {
                return;
            }
            for (_, entry) in pending.range_mut(..=input_id) {
                entry.answer.get_or_insert(Web_EventResult::Dropped);
            }
        }
        self.apply_answered_steps(core);
    }

    fn apply_answer(&self, step: PendingWheelStep, result: Web_EventResult, core: &CoreView) {
        let view_id = step.ctx.view_id;

        // The compositor found no scroller for the gesture's first step (`left_to_ui`): the gesture is the UI's, and
        // its later steps the compositor answers `Handled` scrolled nothing either. No need to wait for the probe.
        if result == Web_EventResult::NothingToScroll {
            let buffered = {
                let mut probe = self.probe_state.borrow_mut();
                match std::mem::replace(
                    &mut *probe,
                    ProbeState::Resolved {
                        view_id,
                        can_scroll: false,
                    },
                ) {
                    ProbeState::Pending { buffered, .. } => buffered,
                    _ => Vec::new(),
                }
            };
            for (old_step, old_result) in buffered {
                let effective = if old_result == Web_EventResult::Handled {
                    WheelHandlingResult::Accepted
                } else {
                    wheel_result_from_hub(old_result)
                };
                self.dispatch_wheel_step(old_step, effective, core);
            }
            self.dispatch_wheel_step(step, WheelHandlingResult::Accepted, core);
            return;
        }

        // Respect `Cancelled` and `Accepted` immediately; buffer `Handled` (to disambiguate it) and `Dropped` (to keep
        // the order of steps) while a horizontal-scrollability probe for this gesture is in flight.
        if matches!(result, Web_EventResult::Handled | Web_EventResult::Dropped) {
            let mut arm_timeout_for: Option<u64> = None;
            let buffered = {
                let mut probe = self.probe_state.borrow_mut();
                match &mut *probe {
                    ProbeState::Pending {
                        probe_id,
                        view_id: pv,
                        buffered,
                        timeout_armed,
                    } if *pv == view_id => {
                        buffered.push((step, result));
                        if !*timeout_armed {
                            *timeout_armed = true;
                            arm_timeout_for = Some(*probe_id);
                        }
                        true
                    }
                    _ => false,
                }
            };
            if buffered {
                if let Some(probe_id) = arm_timeout_for {
                    let me = self.clone();
                    let core_clone = core.clone();
                    spawn(async move {
                        timer(SCROLLABILITY_PROBE_TIMEOUT).await;
                        me.on_probe_timeout(view_id, probe_id, &core_clone);
                    });
                }
                return;
            }
        } else if matches!(result, Web_EventResult::Accepted | Web_EventResult::Cancelled) {
            let stale_buffered = {
                let mut probe = self.probe_state.borrow_mut();
                match std::mem::replace(&mut *probe, ProbeState::Idle) {
                    ProbeState::Pending { buffered, .. } => buffered,
                    _ => Vec::new(),
                }
            };
            for (old_step, old_res) in stale_buffered {
                self.dispatch_wheel_step(old_step, wheel_result_from_hub(old_res), core);
            }
            self.dispatch_wheel_step(step, wheel_result_from_hub(result), core);
            return;
        }

        let effective = self.effective_wheel_result(view_id, result);
        self.dispatch_wheel_step(step, effective, core);
    }

    /// Receives an Automation World horizontal-scrollability answer and replays any buffered wheel steps.
    pub fn on_horizontal_scrollability(&self, view_id: u64, probe_id: u64, can_scroll: bool, core: &CoreView) {
        let buffered = {
            let mut probe = self.probe_state.borrow_mut();
            match &*probe {
                ProbeState::Pending {
                    probe_id: pending_id,
                    view_id: pv,
                    ..
                } if *pending_id == probe_id && *pv == view_id => {
                    let prev = std::mem::replace(&mut *probe, ProbeState::Resolved { view_id, can_scroll });
                    match prev {
                        ProbeState::Pending { buffered, .. } => buffered,
                        _ => Vec::new(),
                    }
                }
                _ => return,
            }
        };
        for (step, raw_result) in buffered {
            let effective = if raw_result == Web_EventResult::Handled && !can_scroll {
                WheelHandlingResult::Accepted
            } else {
                wheel_result_from_hub(raw_result)
            };
            self.dispatch_wheel_step(step, effective, core);
        }
    }

    fn on_probe_timeout(&self, view_id: u64, probe_id: u64, core: &CoreView) {
        let buffered = {
            let mut probe = self.probe_state.borrow_mut();
            match &*probe {
                ProbeState::Pending {
                    probe_id: pending_id,
                    view_id: pv,
                    ..
                } if *pending_id == probe_id && *pv == view_id => {
                    let prev = std::mem::replace(&mut *probe, ProbeState::Idle);
                    match prev {
                        ProbeState::Pending { buffered, .. } => buffered,
                        _ => Vec::new(),
                    }
                }
                _ => return,
            }
        };
        // Conservative fallback on timeout: trust the raw `Web_EventResult` so we never falsely navigate.
        for (step, raw_result) in buffered {
            self.dispatch_wheel_step(step, wheel_result_from_hub(raw_result), core);
        }
    }

    fn effective_wheel_result(&self, view_id: u64, result: Web_EventResult) -> WheelHandlingResult {
        if result == Web_EventResult::Handled
            && let ProbeState::Resolved {
                view_id: pv,
                can_scroll: false,
            } = *self.probe_state.borrow()
            && pv == view_id
        {
            return WheelHandlingResult::Accepted;
        }
        wheel_result_from_hub(result)
    }

    fn dispatch_wheel_step(&self, mut step: PendingWheelStep, result: WheelHandlingResult, core: &CoreView) {
        match step.phase {
            GesturePhase::Started => {
                self.gesture_is_phased.set(true);
                self.coalesced_motion.set((0.0, 0.0));
            }
            GesturePhase::Ended | GesturePhase::Cancelled => {
                self.gesture_is_phased.set(false);
                self.coalesced_motion.set((0.0, 0.0));
                *self.probe_state.borrow_mut() = ProbeState::Idle;
            }
            GesturePhase::Moved | GesturePhase::Momentum => {}
        }

        // WebContent merges wheel steps that queue up while it is busy into the latest one and answers the earlier ones
        // `Dropped`. The page saw their motion as part of the later step, so the swipe moves by it then too.
        if matches!(step.phase, GesturePhase::Started | GesturePhase::Moved) {
            let (owed_dx, owed_dy) = self.coalesced_motion.get();
            if result == WheelHandlingResult::Dropped {
                self.coalesced_motion
                    .set((owed_dx + step.finger_dx, owed_dy + step.finger_dy));
                step.finger_dx = 0.0;
                step.finger_dy = 0.0;
            } else {
                self.coalesced_motion.set((0.0, 0.0));
                step.finger_dx += owed_dx;
                step.finger_dy += owed_dy;
            }
        }

        let outcome = self.tracker.borrow_mut().on_wheel_finished(
            step.ctx,
            step.finger_dx,
            step.finger_dy,
            step.phase,
            result,
            step.timestamp_ms,
        );
        self.apply_swipe_outcome(outcome, core);

        // Only arm the idle-settle timer for unphased pixel-scroll sources that never emit `Started`/`Ended`.
        if matches!(outcome, SwipeOutcome::Updated(_)) && !self.gesture_is_phased.get() {
            let next_gen = self.unphased_gen.get().wrapping_add(1);
            self.unphased_gen.set(next_gen);
            let me = self.clone();
            let core_clone = core.clone();
            spawn(async move {
                timer(UNPHASED_SETTLE_DELAY).await;
                if me.unphased_gen.get() != next_gen {
                    return;
                }
                let now = me.now_ms();
                let outcome = me.tracker.borrow_mut().settle_if_idle(now);
                me.apply_swipe_outcome(outcome, &core_clone);
            });
        }
    }

    /// Cancels any active swipe indicator cleanly (on window blur, tab switch, or DOM fullscreen).
    pub fn cancel_active_swipe(&self) {
        self.pending_wheels.borrow_mut().clear();
        *self.probe_state.borrow_mut() = ProbeState::Idle;
        self.gesture_is_phased.set(false);
        self.coalesced_motion.set((0.0, 0.0));
        let outcome = self.tracker.borrow_mut().cancel();
        if let SwipeOutcome::Cancelled { .. } = outcome {
            self.begin_settle(SwipeSettleKind::Cancelled);
        }
        self.pinch.borrow_mut().reset();
    }

    /// Processes a touchpad pinch event delivered by [`PinchGesturePlugin`] or a synthetic QA driver.
    pub fn on_pinch(&self, pinch: RawPinchGesture, core: &CoreView, page_ctx: &PageSurfaceContext) {
        let enabled = core.model().peek().settings.touchpad_pinch_zoom;
        let shift_held = pinch.modifiers.contains(Modifiers::SHIFT);
        let action =
            self.pinch
                .borrow_mut()
                .on_pinch(pinch.delta, gesture_phase_from_touch(pinch.phase), shift_held, enabled);
        let PinchAction::Zoom {
            scale_delta,
            continues_gesture,
        } = action
        else {
            return;
        };
        let (x, y) = if pinch.cursor_is_physical {
            let scale = (*Platform::get().current_window().scale_factor.peek()).max(0.1);
            ((pinch.cursor.x / scale) as f32, (pinch.cursor.y / scale) as f32)
        } else {
            (pinch.cursor.x as f32, pinch.cursor.y as f32)
        };
        let hit = {
            let tracker = page_ctx.tracker().borrow();
            tracker.hit_test_view(x, y).or_else(|| {
                let vid = tracker.focused_view()?;
                let rect = tracker.surface_rect(vid)?;
                Some((vid, rect))
            })
        };
        let Some((view_id, rect)) = hit else {
            return;
        };

        let local_x = (x - rect.x).clamp(0.0, rect.width) as f64;
        let local_y = (y - rect.y).clamp(0.0, rect.height) as f64;
        let position = Web_DevicePixelPoint {
            x: (local_x * rect.device_pixel_ratio).round() as i32,
            y: (local_y * rect.device_pixel_ratio).round() as i32,
        };
        let web_mods = input::key_modifiers(pinch.modifiers);
        let event = input::pinch_event(position, web_mods, scale_delta, continues_gesture);
        page_ctx.tracker().borrow().send_pinch(view_id, event);
    }

    /// Processes a two-finger double-tap gesture (`browser.gesture.tap` on macOS): resets page zoom.
    pub fn on_double_tap(&self, _tap: RawDoubleTapGesture, core: &CoreView) {
        let enabled = core.model().peek().settings.touchpad_pinch_zoom;
        if zendia_browser_core::gestures::resolve_double_tap(enabled)
            == zendia_browser_core::gestures::DoubleTapAction::ResetZoom
        {
            core.invoke_or_log(Command::ZoomReset { tab_id: None });
        }
    }

    /// Processes a three-finger vertical swipe (`browser.gesture.swipe.up` / `.down`): scrolls the
    /// hovered or focused page to top (`Home`) or bottom (`End`).
    pub fn on_vertical_swipe(
        &self,
        swipe: RawVerticalSwipeGesture,
        core: &CoreView,
        page_ctx: &PageSurfaceContext,
    ) {
        use zendia_browser_core::gestures::{
            VerticalSwipeAction, VerticalSwipeDirection, resolve_vertical_swipe,
        };
        let enabled = core.model().peek().settings.touchpad_swipe_navigation;
        let dir = if swipe.direction_up {
            VerticalSwipeDirection::Up
        } else {
            VerticalSwipeDirection::Down
        };
        let (key, code) = match resolve_vertical_swipe(dir, enabled) {
            VerticalSwipeAction::None => return,
            VerticalSwipeAction::ScrollToTop => (
                freya::prelude::Key::Named(freya::prelude::NamedKey::Home),
                freya::prelude::Code::Home,
            ),
            VerticalSwipeAction::ScrollToBottom => (
                freya::prelude::Key::Named(freya::prelude::NamedKey::End),
                freya::prelude::Code::End,
            ),
        };
        let hit = {
            let tracker = page_ctx.tracker().borrow();
            tracker
                .hit_test_view(swipe.cursor.x as f32, swipe.cursor.y as f32)
                .map(|(vid, _)| vid)
                .or_else(|| tracker.focused_view())
        };
        let Some(view_id) = hit else {
            return;
        };
        let tracker = page_ctx.tracker().borrow();
        tracker.send_key(view_id, input::key_event(true, &key, code, Modifiers::empty()));
        tracker.send_key(view_id, input::key_event(false, &key, code, Modifiers::empty()));
    }

    fn apply_swipe_outcome(&self, outcome: SwipeOutcome, core: &CoreView) {
        match outcome {
            SwipeOutcome::None => {}
            SwipeOutcome::Updated(ind) => {
                let seq = self.settle_seq.get().wrapping_add(1);
                self.settle_seq.set(seq);
                let mut indicator = self.indicator;
                indicator.set(Some(SwipeIndicatorSnapshot {
                    indicator: ind,
                    settling: None,
                    seq,
                }));
            }
            SwipeOutcome::Committed { tab_id, direction, .. } => {
                self.begin_settle(SwipeSettleKind::Committed);
                match direction {
                    SwipeDirection::Back => {
                        core.invoke_or_log(Command::NavigationBack {
                            tab_id: Some(tab_id),
                            count: None,
                        });
                    }
                    SwipeDirection::Forward => {
                        core.invoke_or_log(Command::NavigationForward {
                            tab_id: Some(tab_id),
                            count: None,
                        });
                    }
                }
            }
            SwipeOutcome::Cancelled { .. } => {
                self.begin_settle(SwipeSettleKind::Cancelled);
            }
        }
    }

    fn begin_settle(&self, kind: SwipeSettleKind) {
        let mut indicator = self.indicator;
        let Some(mut snap) = *indicator.peek() else {
            return;
        };
        let seq = self.settle_seq.get().wrapping_add(1);
        self.settle_seq.set(seq);
        snap.settling = Some(kind);
        snap.seq = seq;
        indicator.set(Some(snap));

        let settle_seq = Rc::clone(&self.settle_seq);
        spawn(async move {
            timer(INDICATOR_SETTLE_DURATION).await;
            if settle_seq.get() == seq {
                indicator.set(None);
            }
        });
    }
}

/// Liquid Glass edge indicator drawn on the left (Back) or right (Forward) edge of a page pane during a touchpad swipe.
#[derive(Clone, PartialEq)]
pub struct SwipeNavigationOverlay {
    /// Tab whose pane this overlay belongs to (so split-view panes only draw their own swipe indicator).
    pub tab_id: TabId,
    /// Optional pinned indicator state for UI gallery previews.
    pub pinned: Option<SwipeIndicatorState>,
}

impl SwipeNavigationOverlay {
    pub fn for_tab(tab_id: TabId) -> Self {
        Self { tab_id, pinned: None }
    }

    pub fn pinned(tab_id: TabId, state: SwipeIndicatorState) -> Self {
        Self {
            tab_id,
            pinned: Some(state),
        }
    }
}

impl Component for SwipeNavigationOverlay {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let gesture_state = try_use_page_gestures();

        let live_snapshot = if let Some(pinned) = self.pinned {
            Some(SwipeIndicatorSnapshot {
                indicator: pinned,
                settling: None,
                seq: 0,
            })
        } else {
            gesture_state
                .and_then(|gs| *gs.indicator().read())
                .filter(|snap| snap.indicator.tab_id == self.tab_id)
        };

        let ready = live_snapshot.is_some_and(|s| s.indicator.will_navigate && s.settling.is_none());
        let settling = live_snapshot.and_then(|s| s.settling);
        let settle_key = live_snapshot.map(|s| (s.seq, s.settling.is_some()));

        // Subtle spring pop when crossing the 0.25 commit threshold.
        let pop_anim = use_animation_with_dependencies(&ready, move |conf, is_ready| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            if *is_ready && !reduce_motion {
                AnimNum::new(1.14, 1.0)
                    .duration(Duration::from_millis(210))
                    .ease(Ease::Out)
                    .function(Function::Back)
            } else {
                AnimNum::new(1.0, 1.0).duration(Duration::from_millis(1))
            }
        });

        let settle_anim = use_animation_with_dependencies(&settle_key, move |conf, key| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            if key.is_some_and(|(_, is_settling)| is_settling) {
                let dur = if reduce_motion {
                    Duration::from_millis(60)
                } else {
                    INDICATOR_SETTLE_DURATION
                };
                AnimNum::new(0.0, 1.0)
                    .duration(dur)
                    .ease(Ease::Out)
                    .function(Function::Cubic)
            } else {
                AnimNum::new(0.0, 0.0).duration(Duration::from_millis(1))
            }
        });

        let Some(snap) = live_snapshot else {
            return rect().into_element();
        };

        let ind = snap.indicator;
        let settle_t = if settling.is_some() {
            settle_anim.get().value().clamp(0.0, 1.0)
        } else {
            0.0
        };

        let (translate_px, presence, extra_scale) = match settling {
            None => {
                let p = (0.25 + 0.75 * ind.progress).clamp(0.0, 1.0);
                (ind.translate_px, p, pop_anim.get().value())
            }
            Some(SwipeSettleKind::Cancelled) => {
                let x = ind.translate_px + (SWIPE_NAV_ICON_START_POS - 8.0 - ind.translate_px) * settle_t;
                (x, (1.0 - settle_t).clamp(0.0, 1.0), 1.0 - 0.1 * settle_t)
            }
            Some(SwipeSettleKind::Committed) => {
                let x = ind.translate_px + 18.0 * settle_t;
                (x, (1.0 - settle_t).clamp(0.0, 1.0), 1.0 + 0.08 * settle_t)
            }
        };

        if presence <= 0.01 {
            return rect().into_element();
        }

        // Keep the circle generous enough so the 16px/20px icon stays off the glass rim (`IconGuide.md` section 4).
        let diameter = (ind.radius_px * 2.0 + 12.0).clamp(36.0, 52.0);
        let corner = diameter * 0.5;
        let icon_size = if ind.will_navigate {
            IconSize::Large
        } else {
            IconSize::Regular
        };

        let (position, offset_x) = match ind.direction {
            SwipeDirection::Back => (Position::new_absolute().left(0.0).top(0.0), translate_px),
            SwipeDirection::Forward => (Position::new_absolute().right(0.0).top(0.0), -translate_px),
        };

        let accent = theme.rgba(ThemeRole::Accent);
        let icon_role = if ind.will_navigate {
            ThemeRole::Accent
        } else {
            ThemeRole::Text
        };
        let ring_color = if ind.will_navigate {
            accent.with_alpha(0.72).to_color()
        } else {
            match theme.scheme {
                ResolvedScheme::Dark => Color::from_argb(46, 255, 255, 255),
                ResolvedScheme::Light => Color::from_argb(36, 15, 20, 32),
            }
        };

        let mut glass = surface_glass(corner).pops_in(false).presence(presence);
        if ind.will_navigate {
            let tint_alpha = match theme.scheme {
                ResolvedScheme::Dark => 0.28,
                ResolvedScheme::Light => 0.16,
            };
            glass = glass.tint(crate::ui::liquid_glass::tokens::rgba(
                accent.r as f32 / 255.0,
                accent.g as f32 / 255.0,
                accent.b as f32 / 255.0,
                tint_alpha,
            ));
        }

        rect()
            .layer(Layer::Relative(18))
            .position(position)
            .height(Size::percent(100.0))
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .interactive(Interactive::No)
            .child(
                rect()
                    .offset_x(offset_x)
                    .scale(extra_scale)
                    .width(Size::px(diameter))
                    .height(Size::px(diameter))
                    .child(
                        glass.child(
                            rect()
                                .width(Size::px(diameter))
                                .height(Size::px(diameter))
                                .corner_radius(CornerRadius::new_all(corner))
                                .border(
                                    Border::new()
                                        .width(if ind.will_navigate { 1.75 } else { 1.0 })
                                        .alignment(BorderAlignment::Inner)
                                        .fill(ring_color),
                                )
                                .center()
                                .child(
                                    Icon::new(ind.direction.icon_name())
                                        .size(icon_size)
                                        .role(icon_role)
                                        .on_glass(true),
                                ),
                        ),
                    ),
            )
            .into_element()
    }
}
