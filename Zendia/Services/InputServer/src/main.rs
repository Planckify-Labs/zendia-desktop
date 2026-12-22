/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! InputServer: Runs the keymap engine: builds key tables for the UI process and handles counts, macros, the `:` command line and profile scripts.
//!
//! See `Zendia/Documentation/Architecture.md`, "Processes".

#[macro_use]
extern crate zendia_print;

use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!("zendia-input-server: not implemented yet");
    ExitCode::FAILURE
}
