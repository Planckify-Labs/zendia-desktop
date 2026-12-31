/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Icons that move, only when moving tells the user something a still icon can't (`IconGuide.md`, section 6).
//!
//! An [`AnimatedIcon`] draws the same layered drawings as [`Icon`](super::Icon), moving each layer by opacity, scale,
//! offset, rotation, or by drawing a line on and off (Skia's trim). Nothing is a picture: animations stay in the
//! theme's colour, flip with glass and stay sharp at every size.
//!
//! - **State change**: give it a new name and it morphs, once (play to pause, mute to unmute, a slash drawing on, a
//!   bookmark's star drawing in).
//! - **Confirmation**: bump the trigger and it shows another drawing (copy to check) for about 1.5s, then goes back.
//! - **Progress**: [`AnimatedIcon::progress`] follows a real value, never a timer.
//! - **Activity**: loops slowly while it is true, and stops the moment it isn't.
//! - **Event**: bump the trigger and it plays once (a download dropping in, a single bounce).
//! - **Signature hover**: the library button only.
//!
//! With Reduce Motion, state changes and confirmations cross-fade, progress is still shown, activity is a still icon,
//! and events and hovers do nothing.

use std::rc::Rc;
use std::time::Duration;

use freya::animation::*;
use freya::prelude::*;

use super::activity_loop::{ActivityLoop, Pace, use_activity_loop};
use super::icon_set::{IconLayer, IconSize, LayerFx, drawing, entry_in};
use super::icons::{Icon, Painted, icon_element, use_reduce_motion};
use crate::ui::theme::{ThemeRole, motion};

/// How long a confirmation stays before the icon goes back.
pub const CONFIRMATION_HOLD: Duration = Duration::from_millis(1500);
/// One cycle of an activity loop: slow, a second or more.
pub const ACTIVITY_CYCLE: Duration = Duration::from_millis(1400);

/// What plays once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconEvent {
    /// Something arrived: the layer named `arrow` drops into place (a download added).
    Drop,
    /// Something finished: one bounce.
    Bounce,
    /// A bell rings: it swings from its top and settles.
    Swing,
    /// What the icon stands for comes on: its named layers play what it does (a record slides out of its sleeve, a
    /// timeline's parts fill in turn).
    Enable,
}

impl IconEvent {
    fn duration(self) -> std::time::Duration {
        match self {
            Self::Drop | Self::Bounce => motion::FLOAT_IN,
            Self::Swing => motion::ICON_SWING,
            Self::Enable => motion::ICON_ENABLE,
        }
    }
}

/// How far a step has got at `t`, for a step that runs from `from` to `to` of the whole, easing out.
fn step(t: f32, from: f32, to: f32) -> f32 {
    let x = ((t - from) / (to - from)).clamp(0.0, 1.0);
    1.0 - (1.0 - x) * (1.0 - x) * (1.0 - x)
}

/// Besides a state change (which plays whenever the name changes), what the icon does.
#[derive(Clone, Debug, PartialEq)]
pub enum IconAnimation {
    Still,
    /// Shows `with` for [`CONFIRMATION_HOLD`] each time `trigger` changes (not on its first value).
    Confirm {
        trigger: u64,
        with: &'static str,
    },
    /// Loops while true.
    Activity(bool),
    /// Plays `event` each time `trigger` changes (not on its first value).
    Event {
        trigger: u64,
        event: IconEvent,
    },
    /// The library button's signature: forward while hovered, back on leave.
    Hover(bool),
}

/// An icon that animates (see the module's documentation).
#[derive(Clone, PartialEq)]
pub struct AnimatedIcon {
    icon: Icon,
    name: String,
    animation: IconAnimation,
    key: DiffKey,
}

impl KeyExt for AnimatedIcon {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl AnimatedIcon {
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            icon: Icon::new(name.clone()),
            name,
            animation: IconAnimation::Still,
            key: DiffKey::None,
        }
    }

    pub fn size(mut self, size: IconSize) -> Self {
        self.icon = self.icon.size(size);
        self
    }

    pub fn role(mut self, role: ThemeRole) -> Self {
        self.icon = self.icon.role(role);
        self
    }

    pub fn color(mut self, color: Color) -> Self {
        self.icon = self.icon.color(color);
        self
    }

    pub fn on_glass(mut self, on_glass: bool) -> Self {
        self.icon = self.icon.on_glass(on_glass);
        self
    }

    pub fn duotone(mut self, duotone: bool) -> Self {
        self.icon = self.icon.duotone(duotone);
        self
    }

    pub fn progress(mut self, progress: Option<f32>) -> Self {
        self.icon = self.icon.progress(progress);
        self
    }

    pub fn animation(mut self, animation: IconAnimation) -> Self {
        self.animation = animation;
        self
    }

    /// Shorthand for a confirmation: `with` (usually `check`) for a moment each time `trigger` changes.
    pub fn confirm(self, trigger: u64, with: &'static str) -> Self {
        self.animation(IconAnimation::Confirm { trigger, with })
    }

    /// Shorthand for an activity loop.
    pub fn active(self, active: bool) -> Self {
        self.animation(IconAnimation::Activity(active))
    }
}

/// How a state change from `from` to `to` moves, at `t` (0 to 1), for a layer of the drawing being shown.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Morph {
    /// The new drawing gains a layer (a slash, a star): only that layer moves in.
    Adds,
    /// The new drawing loses one: the old one is shown while that layer moves out.
    Removes,
    /// Anything else: the old drawing shrinks and fades as the new one grows in.
    Swap,
}

/// Waves that grow and eyes that look around are slow. Arrows that turn, a lens that travels and the like are not.
fn activity_pace(name: &str, size: IconSize) -> Pace {
    let is_calm = entry_in(super::icon_set::IconSet::Interface, name)
        .and_then(|entry| drawing(entry, size))
        .is_some_and(|drawing| drawing.has_layer("waves") || drawing.has_layer("eyes"));
    if is_calm { Pace::Calm } else { Pace::Lively }
}

/// The layer two drawings differ by, if one is the other plus a named layer.
fn added_layer(base: &str, with: &str, size: IconSize) -> Option<String> {
    let (Some(base_entry), Some(with_entry)) = (
        entry_in(super::icon_set::IconSet::Interface, base),
        entry_in(super::icon_set::IconSet::Interface, with),
    ) else {
        return None;
    };
    let (base_drawing, with_drawing) = (drawing(base_entry, size)?, drawing(with_entry, size)?);
    for name in ["slash", "star"] {
        if with_drawing.has_layer(name) && !base_drawing.has_layer(name) {
            return Some(name.to_string());
        }
    }
    None
}

impl Component for AnimatedIcon {
    fn render(&self) -> impl IntoElement {
        let reduce = use_reduce_motion();
        let base = self.icon.resolve();
        let size = base.size;

        // Confirmation: one animation goes to the other drawing, holds, and comes back.
        let (confirm_trigger, confirm_with) = match &self.animation {
            IconAnimation::Confirm { trigger, with } => (Some(*trigger), Some(*with)),
            _ => (None, None),
        };
        let confirm = use_animation_with_dependencies(&confirm_trigger, move |conf, _| {
            conf.on_creation(OnCreation::Nothing);
            conf.on_change(OnChange::Rerun);
            conf.on_finish(OnFinish::reverse_with_delay(CONFIRMATION_HOLD));
            AnimNum::new(0.0, 1.0)
                .duration(if reduce { motion::HOVER } else { motion::PICKER_CURSOR })
                .ease(Ease::Out)
                .function(Function::Cubic)
        });

        // State change: the name shown before, and how far the morph to the current one has got.
        let mut names = use_state(|| (self.name.clone(), self.name.clone()));
        if names.peek().1 != self.name {
            let previous = names.peek().1.clone();
            names.set((previous, self.name.clone()));
        }
        let state = use_animation_with_dependencies(&self.name, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(if reduce { motion::HOVER } else { motion::PICKER_CURSOR })
                .ease(Ease::Out)
                .function(Function::Cubic)
        });

        // Activity loops while true; it stops the moment it isn't.
        let active = matches!(self.animation, IconAnimation::Activity(true)) && !reduce;
        let activity = use_activity_loop(active, ACTIVITY_CYCLE, activity_pace(&self.name, size));

        // Events play once on each new trigger.
        let (event_trigger, event_kind) = match &self.animation {
            IconAnimation::Event { trigger, event } => (Some(*trigger), Some(*event)),
            _ => (None, None),
        };
        let event = use_animation_with_dependencies(&event_trigger, move |conf, _| {
            conf.on_creation(OnCreation::Finish);
            if reduce {
                conf.on_change(OnChange::Finish);
            } else {
                conf.on_change(OnChange::Rerun);
            }
            AnimNum::new(0.0, 1.0)
                .duration(event_kind.map_or(motion::FLOAT_IN, IconEvent::duration))
                .function(Function::Linear)
        });

        // The signature hover: forward while hovered, back on leave.
        let hovered = matches!(self.animation, IconAnimation::Hover(true)) && !reduce;
        let hover = use_animation_with_dependencies(&hovered, move |conf, hovered| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *hovered { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::FLOAT_IN)
                .ease(Ease::Out)
                .function(Function::Cubic)
        });

        let t_state = state.get().value();
        let t_confirm = confirm.get().value();
        let t_event = event.get().value();
        let t_hover = hover.get().value();
        let (from, to) = names.read().clone();
        let morphing = from != to && t_state < 1.0;

        // What is shown, and what it is morphing from.
        let (shown, previous, t) = if let Some(with) = confirm_with.filter(|_| t_confirm > 0.0) {
            (with.to_string(), to.clone(), t_confirm)
        } else if morphing {
            (to.clone(), from.clone(), t_state)
        } else {
            (to.clone(), to.clone(), 1.0)
        };

        let morph = if shown == previous {
            None
        } else if let Some(layer) = added_layer(&previous, &shown, size) {
            Some((Morph::Adds, layer))
        } else if let Some(layer) = added_layer(&shown, &previous, size) {
            Some((Morph::Removes, layer))
        } else {
            Some((Morph::Swap, String::new()))
        };

        let ongoing = Ongoing {
            activity,
            event: event_kind
                .filter(|_| t_event > 0.0 && t_event < 1.0)
                .map(|kind| (kind, t_event)),
            hover: (t_hover > 0.0).then_some(t_hover),
        };

        let painted = |name: &str| Painted {
            name: name.to_string(),
            ..base.clone()
        };
        let layered = |fx: Rc<dyn Fn(&IconLayer) -> LayerFx>, name: &str| icon_element(painted(name), Some(fx));

        let content: Element = match morph {
            None => layered(ongoing.fx(None, reduce), &shown),
            Some((Morph::Adds, layer)) => layered(ongoing.fx(Some((layer, t)), reduce), &shown),
            Some((Morph::Removes, layer)) => {
                if t < 1.0 {
                    layered(ongoing.fx(Some((layer, 1.0 - t)), reduce), &previous)
                } else {
                    layered(ongoing.fx(None, reduce), &shown)
                }
            }
            Some((Morph::Swap, _)) => {
                let px = size.px();
                let swap = |alpha: f32, scale: f32| -> Rc<dyn Fn(&IconLayer) -> LayerFx> {
                    Rc::new(move |_| LayerFx {
                        alpha,
                        scale,
                        ..LayerFx::default()
                    })
                };
                let (out_scale, in_scale) = if reduce {
                    (1.0, 1.0)
                } else {
                    (1.0 - 0.3 * t, 0.7 + 0.3 * t)
                };
                rect()
                    .width(Size::px(px))
                    .height(Size::px(px))
                    .child(
                        rect()
                            .position(Position::new_absolute())
                            .child(layered(swap(1.0 - t, out_scale), &previous)),
                    )
                    .child(
                        rect()
                            .position(Position::new_absolute())
                            .child(layered(swap(t, in_scale), &shown)),
                    )
                    .into_element()
            }
        };

        rect()
            .width(Size::px(size.px()))
            .height(Size::px(size.px()))
            .child(content)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The loops and one-off motions playing at the moment.
#[derive(Clone, Copy)]
struct Ongoing {
    // NB: Its time is read as the icon is painted, so that a loop needs no new elements.
    activity: Option<ActivityLoop>,
    event: Option<(IconEvent, f32)>,
    hover: Option<f32>,
}

impl Ongoing {
    /// How each layer moves now; `morph` is a named layer moving in (its share drawn or shown).
    // A drawing's motion, not page content: the platform's own float functions are fine (as in `ui/liquid_glass`).
    #[allow(clippy::disallowed_methods)]
    fn fx(self, morph: Option<(String, f32)>, reduce: bool) -> Rc<dyn Fn(&IconLayer) -> LayerFx> {
        Rc::new(move |layer: &IconLayer| {
            let mut fx = LayerFx::default();
            let name = layer.name.as_deref();
            if let Some((morphing, t)) = &morph
                && name == Some(morphing.as_str())
            {
                if reduce {
                    fx.alpha = *t;
                } else if layer.line {
                    // A slash draws on.
                    fx.drawn = *t;
                } else {
                    // A star grows in.
                    fx.scale = 0.4 + 0.6 * t;
                    fx.alpha = *t;
                }
            }
            if let Some(t) = self.activity.map(|activity| activity.phase()) {
                match name {
                    // Sound waves spread out from the speaker, then rest.
                    Some("waves") => fx.drawn = (t / 0.7).min(1.0),
                    // Dictation's level bars rise and fall, each at its own phase, as a voice would move them.
                    Some(bar) if bar.starts_with("bar") => {
                        let index = bar[3..].parse::<f32>().unwrap_or(0.0);
                        let wave = (t * std::f32::consts::TAU * 2.0 + index * 1.3).sin().abs();
                        fx.stretch = 0.35 + 0.65 * wave;
                    }
                    // An agent at work looks from side to side.
                    Some("eyes") => fx.offset.0 = 0.05 * (t * std::f32::consts::TAU).sin(),
                    // Sync arrows turn smoothly while a sync cycle is running.
                    Some("sync_arrows") => fx.rotate = 360.0 * t,
                    // A lens travels round what it is looking at.
                    Some("lens") => {
                        let turn = t * std::f32::consts::TAU;
                        fx.offset = (0.07 * (turn.cos() - 1.0), 0.06 * turn.sin());
                    }
                    // A magnet draws pieces in, one after another.
                    Some(bit) if bit.starts_with("bit") => {
                        let index = bit[3..].parse::<f32>().unwrap_or(0.0);
                        let along = (t + index / 3.0).fract();
                        fx.offset.0 = 0.06 - 0.26 * along * along;
                        fx.alpha = step(along, 0.0, 0.2) * (1.0 - step(along, 0.75, 1.0));
                    }
                    _ => {}
                }
            }
            if let Some((event, t)) = self.event {
                match event {
                    IconEvent::Drop if name == Some("arrow") => {
                        let eased = 1.0 - (1.0 - t).powi(3);
                        fx.offset.1 = -0.35 * (1.0 - eased);
                        fx.alpha = (t * 3.0).min(1.0);
                    }
                    IconEvent::Bounce => fx.scale = 1.0 + 0.16 * (t * std::f32::consts::PI).sin(),
                    IconEvent::Swing => {
                        // Turning about its top: about its centre, moved along with the turn.
                        let angle = 17.0 * (1.0 - t) * (1.0 - t) * (t * std::f32::consts::TAU * 2.0).sin();
                        fx.rotate = angle;
                        fx.offset.0 = -0.4 * angle.to_radians().sin();
                    }
                    IconEvent::Enable => match name {
                        Some("waves") => fx.drawn = step(t, 0.05, 0.85),
                        // Grips close in on what is kept.
                        Some("grip0") => fx.offset.0 = -0.14 * (t * std::f32::consts::PI).sin(),
                        Some("grip1") => fx.offset.0 = 0.14 * (t * std::f32::consts::PI).sin(),
                        // A record slides out of its sleeve.
                        Some("disc") => fx.offset.0 = -0.2 * (1.0 - step(t, 0.1, 0.9)),
                        Some("marker") => {
                            fx.offset.1 = -0.22 * (1.0 - step(t, 0.0, 0.45));
                            fx.alpha = (t * 5.0).min(1.0);
                        }
                        // A timeline's parts, or a log's steps, one after another.
                        Some(part) if part.starts_with("part") || part.starts_with("step") => {
                            let index = part[4..].parse::<f32>().unwrap_or(0.0);
                            fx.alpha = step(t, 0.15 + index * 0.2, 0.5 + index * 0.2);
                        }
                        // Streams run in one after another.
                        Some(flow) if flow.starts_with("flow") => {
                            let index = flow[4..].parse::<f32>().unwrap_or(0.0);
                            fx.drawn = step(t, index * 0.15, index * 0.15 + 0.7);
                        }
                        // The hop is drawn, and its head lands.
                        Some("hop") => fx.drawn = step(t, 0.0, 0.75),
                        Some("hop_head") => fx.alpha = step(t, 0.45, 0.7),
                        Some("tick") => fx.drawn = step(t, 0.15, 0.85),
                        // A mast calls out, near and then far.
                        Some("call0") => fx.alpha = step(t, 0.05, 0.4),
                        Some("call1") => fx.alpha = step(t, 0.4, 0.8),
                        // Pieces arrive corner first.
                        Some(piece) if piece.starts_with("piece") => {
                            let index = piece[5..].parse::<f32>().unwrap_or(0.0);
                            fx.alpha = step(t, index * 0.25, index * 0.25 + 0.4);
                        }
                        // Playing starts at the beginning.
                        // The arrow leaves its tray.
                        Some("rise") => {
                            fx.offset.1 = 0.3 * (1.0 - step(t, 0.05, 0.75));
                            fx.alpha = step(t, 0.0, 0.35);
                        }
                        Some("played") => fx.offset.0 = -0.24 * (1.0 - step(t, 0.05, 0.95)),
                        // A drop fills up from below.
                        Some("level") => {
                            fx.offset.1 = 0.16 * (1.0 - step(t, 0.0, 0.8));
                            fx.alpha = step(t, 0.0, 0.5);
                        }
                        // What comes in from the side: a sidebar, a finger across the touchpad.
                        Some("glide") => {
                            fx.offset.0 = -0.26 * (1.0 - step(t, 0.0, 0.8));
                            fx.alpha = step(t, 0.0, 0.3);
                        }
                        // Two fingers move apart.
                        Some("finger0") => {
                            let back = 1.0 - step(t, 0.05, 0.85);
                            fx.offset = (0.1 * back, -0.1 * back);
                        }
                        Some("finger1") => {
                            let back = 1.0 - step(t, 0.05, 0.85);
                            fx.offset = (-0.1 * back, 0.1 * back);
                        }
                        // An arrow leaves the page.
                        Some("out") => {
                            let back = 1.0 - step(t, 0.0, 0.8);
                            fx.offset = (-0.16 * back, 0.16 * back);
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            if let Some(t) = self.hover {
                // The library's books lean on hover.
                match name {
                    Some("book2") => fx.rotate = 4.0 * t,
                    Some("book3") => fx.rotate = 9.0 * t,
                    _ => {}
                }
            }
            fx
        })
    }
}
