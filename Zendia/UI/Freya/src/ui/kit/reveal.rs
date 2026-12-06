/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A part of a panel that opens and closes by growing and shrinking its height on glass's morph springs
//! (`MORPH_OPEN`, a little past and back; `MORPH_CLOSE`), clipping what doesn't fit yet, rather than appearing at
//! once (LiquidGlassMotion.md). With Reduce Motion it opens and closes at once.

use freya::prelude::*;

use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;

#[derive(Clone, PartialEq)]
pub struct Reveal {
    open: bool,
    children: Vec<Element>,
    key: DiffKey,
}

impl ChildrenExt for Reveal {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for Reveal {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Reveal {
    pub fn new(open: bool) -> Self {
        Self {
            open,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }
}

impl Component for Reveal {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut content_height = use_state(|| 0.0f32);
        let mut height = use_spring_spec(0.0, glass_motion::MORPH_OPEN);
        let target = if self.open { *content_height.read() } else { 0.0 };
        let spec = if self.open {
            glass_motion::MORPH_OPEN
        } else {
            glass_motion::MORPH_CLOSE
        };
        height.spec(spec.motion(reduce_motion));
        if height.peek().target != target {
            height.set(target, reduce_motion, None);
        }
        let shown = height.value().max(0.0);
        if !self.open && shown < 0.5 {
            return rect().into_element();
        }
        rect()
            .height(Size::px(shown))
            .overflow(Overflow::Clip)
            .child(
                rect()
                    .on_sized(move |e: Event<SizedEventData>| {
                        let measured = e.area.height();
                        if (*content_height.peek() - measured).abs() > 0.5 {
                            content_height.set(measured);
                        }
                    })
                    .children(self.children.clone()),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
