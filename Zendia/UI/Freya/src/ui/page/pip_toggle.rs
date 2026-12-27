/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating Liquid Glass Picture-in-Picture hover toggle on the right edge of long videos (`>= 45 s`).
//!
//! Mirrors Firefox / old Zendia's `PictureInPictureChild` toggle placement (right edge, vertically centered) while
//! using the same Liquid Glass as the download button over videos: glass, icon and label follow the picture behind them.

use crate::ui::core_view::use_core;
use crate::ui::kit::{IconSize, use_liquid_press};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{GlassIcon, GlassText, use_glass_appearance};
use crate::ui::page::media_button::over_video_glass;
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, motion};
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;

const PILL_HEIGHT: f32 = 32.0;
const EDGE_INSET: f32 = 12.0;
const EXPANDED_WIDTH: f32 = 156.0;
const COMPACT_WIDTH: f32 = 34.0;
const REST_PRESENCE: f32 = 0.82;

/// Hovering Picture-in-Picture toggle anchored to the right edge middle of a video.
#[derive(Clone, PartialEq)]
pub struct PipVideoToggle {
    pub tab_id: TabId,
    pub video_ref: u64,
    /// Video bounds `(x, y, width, height)` in page-area coordinates.
    pub video: (f32, f32, f32, f32),
    /// Shared hover state kept alive while the pointer rests on the toggle itself.
    pub hovered: State<bool>,
    /// Gallery override to preview the expanded pill label.
    pub force_expanded: bool,
}

impl Component for PipVideoToggle {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let press = use_liquid_press(true);
        let mut hovered = self.hovered;
        let expanded = self.force_expanded || *hovered.read();

        let presence_anim = use_animation_with_dependencies(&expanded, move |conf, exp| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *exp {
                (REST_PRESENCE, 1.0)
            } else {
                (1.0, REST_PRESENCE)
            };
            let duration = if reduce_motion {
                Duration::from_millis(1)
            } else {
                motion::FLOAT_IN
            };
            AnimNum::new(from, to)
                .duration(duration)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let (vx, vy, vw, vh) = self.video;
        // Hovered, the pill grows into its labelled form on glass's morph spring (a little past and back) and shrinks
        // back on its close spring, the label fading in as there's room for it.
        let wants_label = expanded && vw >= 220.0;
        let mut grow = use_spring_spec(
            if wants_label { 1.0 } else { 0.0 },
            glass_motion::MORPH_OPEN.motion(reduce_motion),
        );
        let mut grow_target = use_state(|| wants_label);
        if *grow_target.peek() != wants_label {
            grow_target.set(wants_label);
            grow.spec(
                if wants_label {
                    glass_motion::MORPH_OPEN
                } else {
                    glass_motion::MORPH_CLOSE
                }
                .motion(reduce_motion),
            );
            grow.set(if wants_label { 1.0 } else { 0.0 }, false, None);
        }
        let g = grow.value();
        let pill_w = (COMPACT_WIDTH + (EXPANDED_WIDTH - COMPACT_WIDTH) * g).max(COMPACT_WIDTH * 0.9);
        let label_t = ((g - 0.35) / 0.65).clamp(0.0, 1.0);
        let show_label = label_t > 0.0;
        let left = (vx + vw - pill_w - EDGE_INSET).max(vx + 6.0);
        let top = (vy + vh * 0.5 - PILL_HEIGHT * 0.5).clamp(vy + 8.0, (vy + vh - PILL_HEIGHT - 8.0).max(vy + 8.0));
        let presence_t = presence_anim.get().value().clamp(0.0, 1.0);

        let tab_id = self.tab_id;
        let video_ref = self.video_ref;
        let content = rect()
            .height(Size::px(PILL_HEIGHT))
            .width(Size::px(pill_w))
            .padding(Gaps::new(0.0, 11.0 * g.clamp(0.0, 1.0), 0.0, 10.0 * g.clamp(0.0, 1.0)))
            .overflow(Overflow::Clip)
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(6.0)
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Watch in Picture-in-Picture")
            .a11y_focusable(true)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                hovered.set_if_modified(false);
                core.invoke_or_log(Command::PipToggle {
                    tab_id: Some(tab_id),
                    video_ref: Some(video_ref),
                });
            })
            .child(GlassIcon::new("picture-in-picture").size(IconSize::Regular))
            .maybe_child(show_label.then(|| {
                rect()
                    .opacity(label_t)
                    .child(GlassText::new("Picture-in-Picture", 12.0))
            }));

        let glass = over_video_glass()
            .presence(presence_t)
            .rests_at(REST_PRESENCE)
            .child(press.attach(content, None));

        rect()
            .layer(Layer::OverlayLevel(CHROME_OVERLAY_LEVEL))
            .position(Position::new_absolute().left(left).top(top))
            .child(glass)
    }
}
