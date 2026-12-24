/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Whose window this is, said for a moment to somebody who arrives from another profile's.

use super::ProfileMark;
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, ThemeRole, use_theme};
use crate::ui::vim::try_use_vim_statusline_state;
use freya::prelude::*;
use std::time::Duration;

/// How long the name stays, its way in included.
const SHOWN: Duration = Duration::from_millis(1900);
const HEIGHT: f32 = 40.0;
/// Between the top of the page and the name.
const TOP: f32 = 14.0;

/// The profile's mark and name at the top of the page, in the middle, whatever the page and the mascot do meanwhile.
/// The window's colour doesn't tell: profiles may share one, and vim mode takes it for its modes.
#[derive(Clone, PartialEq)]
pub struct ProfileArrival;

impl Component for ProfileArrival {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let still = use_glass_appearance().reduce_motion;
        let state = try_use_vim_statusline_state();
        let mut shown = use_state(|| false);
        let mut turn = use_state(|| 0u64);
        let mut life = use_transition(0.0);

        let profile = core.model().read().profile_manager.active().cloned();
        let fullscreen = state.is_some_and(|state| *state.fullscreen.read());
        // NB: Taken, not compared with the last one seen: whatever has this drawn anew must not say the name again.
        if let Some(mut due) = state.map(|state| state.arrival_due).filter(|due| *due.read()) {
            due.set(false);
            if !fullscreen {
                let this = *turn.peek() + 1;
                turn.set(this);
                shown.set(true);
                spawn(async move {
                    timer(SHOWN).await;
                    if *turn.peek() == this {
                        shown.set(false);
                    }
                });
            }
        }
        let target = if *shown.read() && !fullscreen { 1.0 } else { 0.0 };
        if life.target() != target {
            life.set(target, if still { 0.0 } else { 0.3 }, EASE);
        }
        let there = life.value();
        let Some(profile) = profile.filter(|_| there > 0.01) else {
            return rect().width(Size::px(0.0)).height(Size::px(0.0));
        };
        rect()
            .layer(Layer::OverlayLevel(CHROME_OVERLAY_LEVEL))
            .position(Position::new_absolute().top(TOP).left(0.0))
            .width(Size::percent(100.0))
            .cross_align(Alignment::center())
            .interactive(Interactive::No)
            .offset_y(if still { 0.0 } else { (there - 1.0) * 14.0 })
            .child(
                surface_glass(HEIGHT / 2.0).presence(there).child(
                    rect()
                        .a11y_role(AccessibilityRole::Status)
                        .a11y_alt(format!("Profile: {}", profile.name))
                        .height(Size::px(HEIGHT))
                        .max_width(Size::px(260.0))
                        .padding(Gaps::new(0.0, 16.0, 0.0, 9.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(9.0)
                        .child(ProfileMark::of(&profile).size(22.0))
                        .child(
                            label()
                                .text(profile.name.clone())
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                ),
            )
    }
}
