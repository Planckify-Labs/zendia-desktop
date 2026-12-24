/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The marks of other people's programs, by name.

use crate::ui::onboarding::logos::{brand_picture, brand_svg_bytes};

/// The mark that is a picture rather than a drawing, as PNG.
pub fn picture(id: &str) -> Option<&'static [u8]> {
    brand_picture(id).map(|(_, bytes)| bytes)
}

/// The mark `id` goes by: a coding agent's, or a browser's, an app's or a search engine's.
pub fn svg(id: &str) -> Option<&'static [u8]> {
    Some(match id {
        "claude" | "claude-code" => include_bytes!("../assets/marks/claude.svg"),
        "codex" => include_bytes!("../assets/marks/codex.svg"),
        "cursor" | "cursor-agent" => include_bytes!("../assets/marks/cursor.svg"),
        "opencode" => include_bytes!("../assets/marks/opencode.svg"),
        "kiro" => include_bytes!("../assets/marks/kiro.svg"),
        "antigravity" | "agy" => include_bytes!("../assets/marks/antigravity.svg"),
        _ => brand_svg_bytes(id).1,
    })
}
