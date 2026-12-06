/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How glass answers a press (glisse's `internal/press.ts`): it lights up under the pointer, grows by a few px, and
//! while dragged stretches along the drag, squashes across it and follows the pointer a little, on springs.

use freya::prelude::*;

use super::motion::{SpringSpec, tokens as feel};
use super::spring::{EASE_IN_OUT, Spring, Transition, use_spring_spec, use_transition};

/// How a press feels (`Feel`): how far the longer side grows, and the springs that press and let go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feel {
    pub grow: f32,
    pub press: SpringSpec,
    pub release: SpringSpec,
}

/// A mouse's press.
pub const POINTER: Feel = Feel {
    grow: 6.0,
    press: feel::PRESS,
    release: feel::RELEASE,
};

/// Where the light under a press is, as shares of the glass's box, and how strongly it shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PressState {
    pub x: f32,
    pub y: f32,
    pub opacity: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pointer {
    /// Where the press began, logical px in the window.
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    /// Where the glass's box began, logical px in the window.
    left: f32,
    top: f32,
}

/// A press on a piece of glass.
#[derive(Clone, Copy, PartialEq)]
pub struct Press {
    active: bool,
    /// Whether it grows, stretches and follows the drag; off with Reduce Motion, when only its light answers.
    flex: bool,
    size: State<(f32, f32)>,
    springs: [Spring; 4],
    light: Transition,
    /// The active glass's share of the background: in at once, out over 200ms.
    tint: Transition,
    at: State<(f32, f32)>,
    pointer: State<Option<Pointer>>,
}

/// Glass that answers a press when `active`, flexing as a gel when `flex`.
pub fn use_press(active: bool, flex: bool) -> Press {
    let release = POINTER.release;
    let springs = [
        use_spring_spec(1.0, release),
        use_spring_spec(1.0, release),
        use_spring_spec(0.0, release),
        use_spring_spec(0.0, release),
    ];
    let light = use_transition(0.0);
    let tint = use_transition(0.0);
    let size = use_state(|| (0.0f32, 0.0f32));
    let at = use_state(|| (0.5, 0.5));
    let pointer = use_state(|| None);
    Press {
        active,
        flex,
        size,
        springs,
        light,
        tint,
        at,
        pointer,
    }
}

impl Press {
    pub fn pressed(&self) -> bool {
        self.pointer.read().is_some()
    }

    /// The glass's size as last noted, read reactively.
    pub fn size(&self) -> (f32, f32) {
        *self.size.read()
    }

    /// How far the background has gone to the active glass's, 0 to 1.
    pub fn active(&self) -> f32 {
        self.tint.value()
    }

    /// The light under the press (`.lg-glass::after` at `--lg-x`, `--lg-y`).
    pub fn highlight(&self) -> PressState {
        let (x, y) = *self.at.read();
        PressState {
            x,
            y,
            opacity: self.light.value(),
        }
    }

    /// The glass's scale: `base` times the press's.
    pub fn scale(&self, base: (f32, f32)) -> (f32, f32) {
        (base.0 * self.springs[0].value(), base.1 * self.springs[1].value())
    }

    pub fn translate(&self) -> (f32, f32) {
        (self.springs[2].value(), self.springs[3].value())
    }

    fn target(mut self, next: [f32; 4], spec: SpringSpec) {
        for (spring, value) in self.springs.iter_mut().zip(next) {
            spring.spec(spec);
            spring.set(value, false, None);
        }
    }

    fn track(mut self, x: f32, y: f32) {
        let Some(pointer) = *self.pointer.peek() else {
            return;
        };
        self.at
            .set(((x - pointer.left) / pointer.width, (y - pointer.top) / pointer.height));
        if !self.flex {
            return;
        }
        let Pointer { width, height, .. } = pointer;
        let base = 1.0 + POINTER.grow / width.max(height);
        let aspect = width / height;
        let dx = (x - pointer.x) / aspect;
        let dy = y - pointer.y;
        let length = dx.hypot(dy);
        if length == 0.0 {
            self.target([base, base, 0.0, 0.0], POINTER.press);
            return;
        }
        let nx = dx / length;
        let ny = dy / length;
        let rubber = 1.0 - 1.0 / (1.0 + length / height / (5.0 * aspect));
        let stretch = 1.0 + (6.0 / height) * rubber * (nx.abs() - ny.abs()).abs();
        let horizontal = nx.abs() > ny.abs();
        self.target(
            [
                base * if horizontal { stretch } else { 1.0 / stretch },
                base * if horizontal { 1.0 / stretch } else { stretch },
                nx * 8.0 * rubber,
                ny * 8.0 * rubber,
            ],
            POINTER.press,
        );
    }

    fn end(mut self) {
        if self.pointer.peek().is_none() {
            return;
        }
        self.pointer.set(None);
        // Fades out over 220ms; it came in at once.
        self.light.set(0.0, 0.22, EASE_IN_OUT);
        self.tint.set(0.0, 0.2, super::spring::EASE);
        self.target([1.0, 1.0, 0.0, 0.0], POINTER.release);
    }

    /// Notes the glass's size, which the stretch is measured against.
    pub fn note_size(&self, next: (f32, f32)) {
        let mut size = self.size;
        if *size.peek() != next {
            size.set(next);
        }
    }

    /// A press begins at `global` (logical px in the window), `local` px into the glass's box.
    pub fn begin(self, global: (f32, f32), local: (f32, f32)) {
        let mut press = self;
        if !press.active || press.pointer.peek().is_some() {
            return;
        }
        let (gx, gy) = global;
        let (width, height) = *press.size.peek();
        press.pointer.set(Some(Pointer {
            x: gx,
            y: gy,
            width: width.max(1.0),
            height: height.max(1.0),
            left: gx - local.0,
            top: gy - local.1,
        }));
        press.light.set(1.0, 0.0, EASE_IN_OUT);
        press.tint.set(1.0, 0.0, EASE_IN_OUT);
        press.track(gx, gy);
    }

    /// The pointer moved to `global` while pressed.
    pub fn follow(self, global: (f32, f32)) {
        if self.pointer.peek().is_none() {
            return;
        }
        self.track(global.0, global.1);
    }

    /// The press ended.
    pub fn release(self) {
        self.end();
    }

    /// Adds the press's handlers to the glass's rect (which must pass its size to [`Press::note_size`]).
    pub fn attach(self, element: freya::prelude::Rect) -> freya::prelude::Rect {
        if !self.active {
            return element;
        }
        let press = self;
        element
            .on_pointer_down(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                let local = event.element_location();
                press.begin((global.x as f32, global.y as f32), (local.x as f32, local.y as f32));
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                press.follow((global.x as f32, global.y as f32));
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| press.end())
    }
}
