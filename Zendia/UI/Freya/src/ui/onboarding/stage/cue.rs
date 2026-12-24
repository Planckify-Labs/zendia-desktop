/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What's to be heard. The stage says what happened, and `onboarding::sounds` what that sounds like.
//!
//! Only what somebody does is heard, and what comes of it: nothing plays before the first press, at rest, or once the
//! browser is there.

use super::keys::Tap;
use super::play::{Act, Play, Step};
use super::ready::Mode;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cue {
    /// The first press on the drop.
    Start,
    /// On to a moment, or back to it.
    Step { to: Step, back: bool },
    /// The sun is over other colours now.
    Light(usize),
    /// Something was chosen or opened, or the opposite.
    Choose(bool),
    /// Something went into the sidebar, as the so-manieth.
    Into(usize),
    /// And out again.
    Out(usize),
    /// One of the Vim keys.
    Key(Tap),
    /// Whoever lives with the keys changed shape.
    Mode(Mode),
    /// The ads are gone.
    Clear,
    /// What was asked for is done.
    Done,
    /// The valley with everyone home.
    Finish,
}

impl Play {
    pub(super) fn sound(&mut self, cue: Cue) {
        if !self.muted {
            self.cues.push(cue);
        }
    }

    pub fn take_cues(&mut self) -> Vec<Cue> {
        std::mem::take(&mut self.cues)
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn mute(&mut self, muted: bool) {
        self.muted = muted;
        if muted {
            self.cues.clear();
        }
    }

    /// Turned on, it says so.
    pub(super) fn toggle_sound(&mut self) {
        self.mute(!self.muted);
        self.sound(Cue::Choose(true));
    }

    pub(super) fn sound_goes_on(&mut self, to: Step) {
        match to {
            Step::End => self.sound(Cue::Finish),
            // The first press has been heard already.
            Step::Name if self.step == Step::Hello => {}
            _ => self.sound(Cue::Step { to, back: false }),
        }
    }

    /// The button for it, first among the ways out. The last moment has none: there's nothing to be heard after it.
    pub(super) fn with_sound(step: Step, mut ways: Vec<(&'static str, Act)>) -> Vec<(&'static str, Act)> {
        if step != Step::End {
            ways.insert(0, ("Sound", Act::Sound));
        }
        ways
    }
}
