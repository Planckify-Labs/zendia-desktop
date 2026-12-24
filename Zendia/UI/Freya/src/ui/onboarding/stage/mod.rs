/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The stage onboarding is played on: the valley, the glass in it and what's written on the glass, drawn as one picture
//! and moved by one loop.
//!
//! It knows nothing of the browser but what it's told ([`facts::Facts`]), and asks for everything it wants done
//! ([`facts::Order`]), so it can be played and tested on its own.

pub mod ads;
pub mod apps;
pub mod art;
pub mod command;
pub mod contents;
pub mod cue;
pub mod draw;
pub mod end;
pub mod errand;
pub mod facts;
pub mod field;
pub mod glass;
pub mod keys;
pub mod look;
pub mod marks;
pub mod motion;
pub mod moving;
pub mod open;
pub mod pages;
pub mod pen;
pub mod play;
pub mod ready;
pub mod rehearsal;
pub mod scene;
pub mod sky;
pub mod talk;
pub mod window;

/// Reads every picture the stage is drawn from, which takes too long to do between two frames: ask off the UI thread.
pub fn read_pictures() {
    std::thread::scope(|scope| {
        scope.spawn(art::art);
        scope.spawn(pages::hero);
    });
}

/// Releases cached decoded onboarding pictures once onboarding closes.
pub fn release_pictures() {
    art::release_art();
    pages::release_hero();
}
