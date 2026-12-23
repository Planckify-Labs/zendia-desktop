/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`HeightGlide`]: lets a panel that turns into something else glide to its new height, and its glass with it.

use crate::ui::liquid_glass::motion::SpringSpec;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::use_glass_appearance;
use freya::prelude::*;

const GLIDE: SpringSpec = SpringSpec::new(0.42, 0.15);

/// A box as tall as its content. When `subject` changes it glides from the old content's height to the new one's; other
/// changes of height show at once.
#[derive(Clone, PartialEq)]
pub struct HeightGlide {
    subject: u64,
    children: Vec<Element>,
}

impl ChildrenExt for HeightGlide {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl HeightGlide {
    pub fn new(subject: u64) -> Self {
        Self {
            subject,
            children: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Rest,
    /// The content changed, and wasn't measured yet.
    Turned,
    Gliding,
}

impl Component for HeightGlide {
    fn render(&self) -> impl IntoElement {
        let still = use_glass_appearance().reduce_motion;
        let mut subject = use_state(|| self.subject);
        let mut height = use_state(|| 0.0f32);
        let mut stage = use_state(|| Stage::Rest);
        let mut glide = use_spring_spec(0.0, GLIDE);
        if *subject.peek() != self.subject {
            subject.set(self.subject);
            let from = if *stage.peek() == Stage::Rest {
                *height.peek()
            } else {
                glide.peek().value
            };
            if !still && from > 0.0 {
                glide.set(from, true, None);
                stage.set(Stage::Turned);
            }
        }
        if *stage.read() == Stage::Gliding && glide.arrived() {
            stage.set(Stage::Rest);
        }
        let moves = *stage.read() != Stage::Rest;
        rect()
            .width(Size::fill())
            .maybe(moves, |clip| {
                clip.height(Size::px(glide.value().max(1.0))).overflow(Overflow::Clip)
            })
            .child(
                rect()
                    .width(Size::fill())
                    .on_sized(move |e: Event<SizedEventData>| {
                        let now = e.area.height();
                        if (*height.peek() - now).abs() < 0.5 {
                            return;
                        }
                        height.set(now);
                        if *stage.peek() != Stage::Rest {
                            glide.set(now, false, None);
                            stage.set_if_modified(Stage::Gliding);
                        }
                    })
                    .children(self.children.clone()),
            )
    }
}
