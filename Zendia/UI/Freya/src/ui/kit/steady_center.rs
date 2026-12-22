/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Keeps a centred panel's top where it is while a part of the panel opens (`Reveal`): it grows downward. Centred anew
//! at each height, everything above the part would slide away from under the pointer that opened it. Only a panel that
//! would leave the window's bottom moves up, by as much as that takes.

use freya::prelude::*;

/// How close to the window's bottom the panel may come.
const MARGIN: f32 = 16.0;

#[derive(Clone, PartialEq)]
pub struct SteadyCenter {
    /// Changes when the panel shows something else, and is centred anew.
    subject: u64,
    children: Vec<Element>,
}

impl ChildrenExt for SteadyCenter {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl SteadyCenter {
    pub fn new(subject: u64) -> Self {
        Self {
            subject,
            children: Vec::new(),
        }
    }
}

/// How far a panel `height` tall, centred as though it were `closed` tall, goes past the bottom of `window`.
fn past_bottom(window: f32, closed: f32, height: f32) -> f32 {
    let top = (window - closed) / 2.0;
    (top + height + MARGIN - window).clamp(0.0, (top - MARGIN).max(0.0))
}

impl Component for SteadyCenter {
    fn render(&self) -> impl IntoElement {
        let window = Platform::get().current_window().root_size.read().height;
        let mut subject = use_state(|| self.subject);
        // The least height it has had: its height with everything shut.
        let mut closed = use_state(|| None::<f32>);
        let mut height = use_state(|| 0.0f32);
        if *subject.peek() != self.subject {
            subject.set(self.subject);
            closed.set(None);
        }
        let shut = *closed.read();
        let up = shut.map_or(0.0, |closed| past_bottom(window, closed, *height.read()));
        rect().height(shut.map_or(Size::auto(), Size::px)).offset_y(-up).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| {
                    let now = e.area.height();
                    if now < 40.0 {
                        return;
                    }
                    if (*height.peek() - now).abs() > 0.5 {
                        height.set(now);
                    }
                    if closed.peek().is_none_or(|closed| now < closed - 0.5) {
                        closed.set(Some(now));
                    }
                })
                .children(self.children.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_moves_up_only_to_stay_in_the_window() {
        // Shut, and open with room left: it stays.
        assert_eq!(past_bottom(900.0, 500.0, 500.0), 0.0);
        assert_eq!(past_bottom(900.0, 500.0, 600.0), 0.0);
        // Open past the bottom: up by what is missing.
        assert_eq!(past_bottom(900.0, 500.0, 700.0), 16.0);
        // Never past the window's top.
        assert_eq!(past_bottom(900.0, 500.0, 2_000.0), 184.0);
        assert_eq!(past_bottom(400.0, 390.0, 390.0), 0.0);
    }
}
