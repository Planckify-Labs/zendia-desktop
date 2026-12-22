/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia's setup for Windows: one tile of glass on the desktop, with the logo's disc over its bowl. Pressing the disc
//! installs, and when it has sunk in, Zendia opens (`Documentation/WindowsSetup.md`).
//!
//! [`play`] decides what happens, [`scene`] and [`pages`] where everything is and what is written, and [`draw`] draws
//! it. None of them knows of Windows, so all of it runs, and is tested, anywhere.

pub mod draw;
pub mod facts;
pub mod msi;
pub mod pages;
pub mod play;
pub mod pretend;
pub mod scene;
pub mod view;
#[cfg(windows)]
mod windows;

use crate::pretend::{Pretence, Pretender};
use std::ffi::OsString;
use std::rc::Rc;
use zendia_setup_launcher::status;

/// Does what `arguments` say. Returns what the program ends with ([`status`]).
pub fn run(arguments: Vec<OsString>) -> u8 {
    if let Some(pretence) = pretence(&arguments) {
        return pretend(pretence);
    }
    #[cfg(windows)]
    return windows::run(&arguments) as u8;
    #[cfg(not(windows))]
    {
        eprintln!("zendia-setup: only Windows has Zendia's setup. Look at it with --pretend install.");
        status::FAILED as u8
    }
}

fn pretend(pretence: Pretence) -> u8 {
    if !Pretence::ALL.contains(&pretence.what.as_str()) {
        eprintln!("zendia-setup: --pretend takes one of {}", Pretence::ALL.join(", "));
        return status::FAILED as u8;
    }
    let (news, heard) = async_channel::unbounded();
    let host = Rc::new(Pretender::new(pretence.clone(), news.clone()));
    let looks = view::Host::looks(&*host, false);
    let play = play::Play::new(pretence.facts(), looks, "Pretending".into());
    view::show(play, host, news, heard);
    status::DONE as u8
}

fn pretence(arguments: &[OsString]) -> Option<Pretence> {
    let texts: Vec<String> = arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let after = |name: &str| {
        let at = texts.iter().position(|text| text == name)?;
        Some(texts.get(at + 1).cloned().unwrap_or_default())
    };
    let has = |name: &str| texts.iter().any(|text| text == name);
    Some(Pretence {
        what: after("--pretend")?,
        dark: match (has("--night"), has("--day")) {
            (true, _) => Some(true),
            (_, true) => Some(false),
            _ => None,
        },
        still: has("--still"),
        solid: has("--solid"),
        desktop: after("--desktop").map(Into::into),
    })
}
