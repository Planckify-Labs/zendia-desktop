/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

include!("../../Meta/windows_resources.rs");

fn main() {
    embed_windows_resources("Zendia Setup");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // It is run from the Downloads folder, where anything may lie: its libraries come from System32 only.
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}
