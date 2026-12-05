/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A sheet of glass that rises from the bottom of what it's placed in, dragged between heights (detents).
//!
//! It follows Apple's sheet (WWDC25 356, 323; LiquidGlassMotion.md §6.6): at its lowest it floats as clear glass
//! inset from the edges; dragged up, "it subtly recedes, becoming more opaque and gently growing in size", until at
//! its highest it is opaque and meets the edges. All of that follows where the sheet is, not a timer, so it tracks the
//! pointer. Pulled past its highest or lowest height it rubber-bands; let go, it settles on the height a throw was
//! heading for, carrying the pointer's speed, and bounces back if it was pulled past an end. With Reduce Motion it
//! follows the pointer and settles without being thrown, bouncing or rubber-banding.

use freya::prelude::*;

use super::appearance::use_glass_appearance;
use super::corners::Corners;
use super::glass::{Glass, GlassMaterial, GlassVariant};
use super::motion::{DECELERATION_NORMAL, VelocityTracker, pick_detent, rubber_clamp, tokens as feel};
use super::spring::use_spring_spec;
use super::tokens::{GlassScheme, Rgba, rgba, use_glass_tokens};

/// How far from the edges the sheet floats at its lowest, px.
const INSET: f32 = 8.0;
/// Its corners at its lowest and highest.
const RADIUS_LOW: f32 = 28.0;
const RADIUS_HIGH: f32 = 18.0;
/// The grabber's size.
const GRABBER: (f32, f32) = (36.0, 5.0);

/// A sheet of glass with its heights.
#[derive(Clone, PartialEq)]
pub struct GlassSheet {
    detents: Vec<f32>,
    start: usize,
    on_detent: Option<EventHandler<usize>>,
    children: Vec<Element>,
    key: DiffKey,
}

impl ChildrenExt for GlassSheet {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for GlassSheet {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl GlassSheet {
    /// A sheet that rests at any of `detents` (heights, px, lowest first), starting at the lowest.
    pub fn new(mut detents: Vec<f32>) -> Self {
        detents.sort_by(f32::total_cmp);
        if detents.is_empty() {
            detents.push(200.0);
        }
        Self {
            detents,
            start: 0,
            on_detent: None,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// Starts at the `index`th height.
    pub fn start(mut self, index: usize) -> Self {
        self.start = index;
        self
    }

    /// Called with the height's index each time the sheet is let go and heads for one.
    pub fn on_detent(mut self, handler: impl Into<EventHandler<usize>>) -> Self {
        self.on_detent = Some(handler.into());
        self
    }
}

/// A press on the sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Drag {
    /// Where the pointer began, in the window.
    y: f32,
    /// The sheet's height when it began.
    height: f32,
    tracker: VelocityTracker,
}

/// How far the sheet has risen from its lowest height to its highest, 0 to 1.
pub fn rise(detents: &[f32], height: f32) -> f32 {
    let (low, high) = (detents[0], detents[detents.len() - 1]);
    if high <= low {
        return 0.0;
    }
    ((height - low) / (high - low)).clamp(0.0, 1.0)
}

/// The sheet's glass at `rise`: its own clear glass at the bottom, an opaque surface at the top.
fn tint_at(base: Rgba, scheme: GlassScheme, rise: f32) -> Rgba {
    let surface = match scheme {
        GlassScheme::Dark => rgba(28.0, 28.0, 30.0, 0.94),
        GlassScheme::Light => rgba(250.0, 250.0, 252.0, 0.94),
    };
    // `mix` takes its own share first.
    base.mix(1.0 - rise * rise * (3.0 - 2.0 * rise), surface)
}

impl Component for GlassSheet {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let appearance = use_glass_appearance();
        let motion = !appearance.reduce_motion;
        let detents = self.detents.clone();
        let first = detents[self.start.min(detents.len() - 1)];
        let mut height = use_spring_spec(first, feel::DETENT);
        let mut drag = use_state(|| None::<Drag>);

        let now = height.value();
        let risen = rise(&detents, now);
        let inset = INSET * (1.0 - risen);
        let radius = RADIUS_LOW + (RADIUS_HIGH - RADIUS_LOW) * risen;
        let base = GlassMaterial::of(&tokens, GlassVariant::Regular, None).tint;
        let tint = tint_at(base, tokens.scheme, risen);

        let (low, high) = (detents[0], detents[detents.len() - 1]);
        let on_detent = self.on_detent.clone();
        let grabber = rect().width(Size::fill()).height(Size::px(22.0)).center().child(
            rect()
                .width(Size::px(GRABBER.0))
                .height(Size::px(GRABBER.1))
                .corner_radius(CornerRadius::new_all(GRABBER.1 / 2.0))
                .background(tokens.foreground.fade(0.35).color()),
        );

        let glass = Glass::new()
            .width(Size::fill())
            .height(Size::fill())
            .corners(Corners::Fixed(radius))
            .variant(GlassVariant::Regular)
            .tint(tint)
            // What's on it is cut off at its edge while it's low, not spilled below it.
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .overflow(Overflow::Clip)
                    .child(grabber)
                    .children(self.children.clone()),
            );

        rect()
            .position(Position::new_absolute().left(inset).bottom(inset))
            .width(Size::func(move |context| Some(context.parent - 2.0 * inset)))
            .height(Size::px(now.max(0.0)))
            .on_pointer_down(move |event: Event<PointerEventData>| {
                let global = event.global_location();
                let mut tracker = VelocityTracker::default();
                tracker.add(global.x as f32, global.y as f32);
                drag.set(Some(Drag {
                    y: global.y as f32,
                    height: height.peek().value,
                    tracker,
                }));
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let Some(mut now) = *drag.peek() else {
                    return;
                };
                let global = event.global_location();
                now.tracker.add(global.x as f32, global.y as f32);
                drag.set(Some(now));
                let pulled = now.height + (now.y - global.y as f32);
                let held = if motion {
                    rubber_clamp(pulled, low, high, 120.0)
                } else {
                    pulled.clamp(low, high)
                };
                height.spec(feel::FOLLOW);
                height.set(held, !motion, None);
            })
            .on_global_pointer_up(move |event: Event<PointerEventData>| {
                let Some(mut now) = drag.take() else {
                    return;
                };
                let global = event.global_location();
                let pulled = now.height + (now.y - global.y as f32);
                // Up the screen is up the sheet.
                let thrown = now.tracker.release(global.x as f32, global.y as f32).1;
                let velocity = if motion { -thrown } else { 0.0 };
                let at = pulled.clamp(low, high);
                let index = pick_detent(&detents, at, velocity, DECELERATION_NORMAL).unwrap_or(0);
                let spring = if pulled < low || pulled > high {
                    feel::REBOUND
                } else {
                    feel::DETENT
                };
                height.spec(spring.motion(!motion));
                height.set(detents[index], false, motion.then_some(velocity));
                if let Some(handler) = &on_detent {
                    handler.call(index);
                }
            })
            .child(glass)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rises_from_lowest_to_highest() {
        let detents = [120.0, 260.0, 400.0];
        assert_eq!(rise(&detents, 120.0), 0.0);
        assert_eq!(rise(&detents, 400.0), 1.0);
        assert_eq!(rise(&detents, 500.0), 1.0);
        assert!((rise(&detents, 260.0) - 0.5).abs() < 1e-6);
        assert_eq!(rise(&[200.0], 300.0), 0.0);
    }

    #[test]
    fn opaque_at_the_top() {
        let base = rgba(255.0, 255.0, 255.0, 0.1);
        assert_eq!(tint_at(base, GlassScheme::Dark, 0.0), base);
        assert!(tint_at(base, GlassScheme::Dark, 1.0).a > 0.9);
        assert!(tint_at(base, GlassScheme::Light, 0.5).a > base.a);
    }
}
