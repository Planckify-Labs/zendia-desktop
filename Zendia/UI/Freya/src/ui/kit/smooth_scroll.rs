/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A glide for a vertical [`ScrollView`]: each mouse wheel notch moves where the list is heading and a spring carries it
//! there. Freya settles a notch within a few frames, which reads as a jump. Touchpad gestures already follow the fingers
//! and fling, so they stay with Freya.

use freya::prelude::*;

use crate::ui::kit::list_nav::compute_scroll_into_view_y;
use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::{Spring, use_spring_spec};
use crate::ui::liquid_glass::use_glass_appearance;

/// Long enough to follow with the eye, and never past the row it was sent to.
const GLIDE: SpringSpec = SpringSpec::new(0.32, 0.0);

/// Drives a [`ScrollController`]'s vertical axis. Offsets here are how far the content has scrolled, 0 at the top.
#[derive(Clone, Copy, PartialEq)]
pub struct SmoothScroll {
    controller: ScrollController,
    top: Spring,
    /// Whether the spring owns the scroll position. Anything else that scrolls takes it back.
    gliding: State<bool>,
    reduce_motion: bool,
}

pub fn use_smooth_scroll(controller: ScrollController) -> SmoothScroll {
    let top = use_spring_spec(0.0, GLIDE);
    let gliding = use_state(|| false);
    let reduce_motion = use_glass_appearance().reduce_motion;

    let mut driven = controller;
    let mut owned = gliding;
    use_side_effect(move || {
        let value = top.value();
        if !*owned.peek() {
            return;
        }
        driven.scroll_to_y(-(value.round() as i32));
        if !top.peek().moving() {
            owned.set(false);
        }
    });

    SmoothScroll {
        controller,
        top,
        gliding,
        reduce_motion,
    }
}

impl SmoothScroll {
    fn current(&self) -> f32 {
        (-self.controller.position().y).max(0.0)
    }

    /// Where it's heading: the end of the running glide, else where it is.
    fn heading(&self) -> f32 {
        if *self.gliding.peek() {
            self.top.peek().target
        } else {
            self.current()
        }
    }

    fn halt(&mut self) {
        if !*self.gliding.peek() {
            return;
        }
        self.gliding.set(false);
        let now = self.current();
        self.top.set(now, true, None);
    }

    fn glide_to(&mut self, target: f32) {
        // Freya may still be flinging from a touchpad.
        self.controller.stop();
        if !*self.gliding.peek() {
            let now = self.current();
            self.top.set(now, true, None);
            self.gliding.set(true);
        }
        self.top.set(target, self.reduce_motion, None);
    }

    /// Takes a mouse wheel notch from the content of the scroll view, keeping it from the view itself.
    pub fn wheel(&mut self, e: &Event<WheelEventData>) {
        if e.source != WheelSource::Line {
            self.halt();
            return;
        }
        if e.delta_x.abs() > e.delta_y.abs() {
            return;
        }
        let Some((content, viewport)) = *self.controller.bounds.peek() else {
            return;
        };
        let max = (content.height - viewport.height).max(0.0);
        let from = self.heading().clamp(0.0, max);
        let to = (from - e.delta_y as f32).clamp(0.0, max);
        // At an end the notch is left to whoever else wants it, unless the glide is still on its way there.
        if to == from && !*self.gliding.peek() {
            return;
        }
        e.stop_propagation();
        self.glide_to(to);
    }

    /// Glides just far enough to bring `[item_top, item_top + item_height]` into view.
    pub fn reveal(&mut self, item_top: f32, item_height: f32, viewport_height: f32, content_height: f32) {
        let from = -(self.heading().round() as i32);
        let Some(to) = compute_scroll_into_view_y(from, item_top, item_height, viewport_height, content_height) else {
            return;
        };
        // Before the first layout there is nothing on screen to glide from.
        if self.controller.bounds.peek().is_none() {
            self.controller.scroll_to_y(to);
            return;
        }
        self.glide_to(-to as f32);
    }
}
