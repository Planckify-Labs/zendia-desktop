/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Searchable emoji and space icons for the Space Icon Picker (`ICO-01`).

use crate::ui::kit::icon_set::{IconEntry, SPACE_ICON_TABLE};

/// A searchable emoji entry with display glyph and lowercase search keywords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub keywords: &'static str,
}

/// Curated searchable emoji catalog matching Zen's emoji picker categories (faces, objects, travel, work, symbols).
pub const EMOJI_CATALOG: &[EmojiEntry] = &[
    EmojiEntry {
        glyph: "🚀",
        keywords: "rocket launch space startup fast",
    },
    EmojiEntry {
        glyph: "✨",
        keywords: "sparkles magic stars shine",
    },
    EmojiEntry {
        glyph: "🔥",
        keywords: "fire flame hot trending",
    },
    EmojiEntry {
        glyph: "💻",
        keywords: "laptop computer code dev work",
    },
    EmojiEntry {
        glyph: "📚",
        keywords: "books study library read docs",
    },
    EmojiEntry {
        glyph: "🎨",
        keywords: "palette art design paint creative",
    },
    EmojiEntry {
        glyph: "💼",
        keywords: "briefcase work business office",
    },
    EmojiEntry {
        glyph: "🏠",
        keywords: "home house personal",
    },
    EmojiEntry {
        glyph: "🌍",
        keywords: "globe earth world web",
    },
    EmojiEntry {
        glyph: "⚡",
        keywords: "lightning bolt fast power energy",
    },
    EmojiEntry {
        glyph: "💡",
        keywords: "bulb idea light inspiration",
    },
    EmojiEntry {
        glyph: "🎯",
        keywords: "target goal focus bullseye",
    },
    EmojiEntry {
        glyph: "🎵",
        keywords: "music note audio song",
    },
    EmojiEntry {
        glyph: "🎮",
        keywords: "game controller play gaming",
    },
    EmojiEntry {
        glyph: "📷",
        keywords: "camera photo picture media",
    },
    EmojiEntry {
        glyph: "🎬",
        keywords: "video movie film cinema",
    },
    EmojiEntry {
        glyph: "📧",
        keywords: "mail email inbox letter",
    },
    EmojiEntry {
        glyph: "💬",
        keywords: "chat speech bubble message",
    },
    EmojiEntry {
        glyph: "🔒",
        keywords: "lock security private safe",
    },
    EmojiEntry {
        glyph: "🔑",
        keywords: "key password access auth",
    },
    EmojiEntry {
        glyph: "⚙️",
        keywords: "gear settings config tools",
    },
    EmojiEntry {
        glyph: "🔧",
        keywords: "wrench tool fix build",
    },
    EmojiEntry {
        glyph: "🧪",
        keywords: "flask lab science test experiment",
    },
    EmojiEntry {
        glyph: "📊",
        keywords: "chart stats analytics graph data",
    },
    EmojiEntry {
        glyph: "💰",
        keywords: "money finance bank coins budget",
    },
    EmojiEntry {
        glyph: "🛒",
        keywords: "cart shop shopping store buy",
    },
    EmojiEntry {
        glyph: "✈️",
        keywords: "airplane travel flight trip",
    },
    EmojiEntry {
        glyph: "🧭",
        keywords: "compass explore navigate map",
    },
    EmojiEntry {
        glyph: "🌿",
        keywords: "leaf plant nature green eco",
    },
    EmojiEntry {
        glyph: "🌸",
        keywords: "flower blossom pink spring",
    },
    EmojiEntry {
        glyph: "☀️",
        keywords: "sun light day weather",
    },
    EmojiEntry {
        glyph: "🌙",
        keywords: "moon night dark sleep",
    },
    EmojiEntry {
        glyph: "⭐",
        keywords: "star favorite bookmark top",
    },
    EmojiEntry {
        glyph: "❤️",
        keywords: "heart love favorite like",
    },
    EmojiEntry {
        glyph: "💜",
        keywords: "purple heart love",
    },
    EmojiEntry {
        glyph: "💙",
        keywords: "blue heart love",
    },
    EmojiEntry {
        glyph: "💚",
        keywords: "green heart love",
    },
    EmojiEntry {
        glyph: "☕",
        keywords: "coffee cafe drink break",
    },
    EmojiEntry {
        glyph: "🍕",
        keywords: "pizza food eat lunch",
    },
    EmojiEntry {
        glyph: "🍔",
        keywords: "burger fast food eat",
    },
    EmojiEntry {
        glyph: "🍦",
        keywords: "ice cream dessert sweet",
    },
    EmojiEntry {
        glyph: "🐾",
        keywords: "paw pet dog cat animal",
    },
    EmojiEntry {
        glyph: "🐟",
        keywords: "fish ocean sea animal",
    },
    EmojiEntry {
        glyph: "🦋",
        keywords: "butterfly nature insect",
    },
    EmojiEntry {
        glyph: "🦊",
        keywords: "fox animal browser",
    },
    EmojiEntry {
        glyph: "🐱",
        keywords: "cat kitty pet",
    },
    EmojiEntry {
        glyph: "🐶",
        keywords: "dog puppy pet",
    },
    EmojiEntry {
        glyph: "🧠",
        keywords: "brain ai think smart mind",
    },
    EmojiEntry {
        glyph: "🤖",
        keywords: "robot agent ai bot",
    },
    EmojiEntry {
        glyph: "👾",
        keywords: "alien arcade pixel game",
    },
    EmojiEntry {
        glyph: "🎓",
        keywords: "school graduation university study",
    },
    EmojiEntry {
        glyph: "📝",
        keywords: "memo notes write document",
    },
    EmojiEntry {
        glyph: "📁",
        keywords: "folder files archive project",
    },
    EmojiEntry {
        glyph: "📌",
        keywords: "pin pushpin bookmark",
    },
    EmojiEntry {
        glyph: "🔔",
        keywords: "bell notification alert alarm",
    },
    EmojiEntry {
        glyph: "📣",
        keywords: "megaphone announce news",
    },
    EmojiEntry {
        glyph: "🎁",
        keywords: "gift present box reward",
    },
    EmojiEntry {
        glyph: "🎉",
        keywords: "tada party celebrate",
    },
    EmojiEntry {
        glyph: "🏆",
        keywords: "trophy win award prize",
    },
    EmojiEntry {
        glyph: "⚽",
        keywords: "soccer football sport",
    },
    EmojiEntry {
        glyph: "🏀",
        keywords: "basketball sport ball",
    },
    EmojiEntry {
        glyph: "⚾",
        keywords: "baseball sport ball",
    },
    EmojiEntry {
        glyph: "🏋️",
        keywords: "weight gym fitness workout",
    },
    EmojiEntry {
        glyph: "🚲",
        keywords: "bike bicycle ride",
    },
    EmojiEntry {
        glyph: "🚗",
        keywords: "car drive auto",
    },
    EmojiEntry {
        glyph: "🗺️",
        keywords: "map world location",
    },
    EmojiEntry {
        glyph: "📍",
        keywords: "pin location place",
    },
    EmojiEntry {
        glyph: "⏱️",
        keywords: "timer clock time schedule",
    },
    EmojiEntry {
        glyph: "📅",
        keywords: "calendar date schedule plan",
    },
    EmojiEntry {
        glyph: "🔖",
        keywords: "bookmark tag label",
    },
    EmojiEntry {
        glyph: "🧩",
        keywords: "puzzle extension plugin addon",
    },
    EmojiEntry {
        glyph: "🛡️",
        keywords: "shield protect privacy security",
    },
    EmojiEntry {
        glyph: "🔮",
        keywords: "crystal magic future",
    },
    EmojiEntry {
        glyph: "🌈",
        keywords: "rainbow colors gradient",
    },
    EmojiEntry {
        glyph: "💎",
        keywords: "gem diamond jewel",
    },
    EmojiEntry {
        glyph: "🪙",
        keywords: "coin crypto token",
    },
    EmojiEntry {
        glyph: "💳",
        keywords: "card credit payment wallet",
    },
    EmojiEntry {
        glyph: "🎟️",
        keywords: "ticket event pass",
    },
    EmojiEntry {
        glyph: "🎧",
        keywords: "headphones podcast audio music",
    },
    EmojiEntry {
        glyph: "🎤",
        keywords: "microphone voice record",
    },
    EmojiEntry {
        glyph: "📺",
        keywords: "tv television stream watch",
    },
    EmojiEntry {
        glyph: "📰",
        keywords: "news newspaper rss feed",
    },
    EmojiEntry {
        glyph: "☁️",
        keywords: "cloud weather storage sync",
    },
    EmojiEntry {
        glyph: "💧",
        keywords: "water drop blue",
    },
    EmojiEntry {
        glyph: "🌊",
        keywords: "wave ocean sea surf",
    },
    EmojiEntry {
        glyph: "🏔️",
        keywords: "mountain peak hike",
    },
    EmojiEntry {
        glyph: "🌴",
        keywords: "palm beach vacation",
    },
    EmojiEntry {
        glyph: "🪐",
        keywords: "planet saturn space cosmos",
    },
    EmojiEntry {
        glyph: "🌌",
        keywords: "galaxy stars universe",
    },
    EmojiEntry {
        glyph: "🔭",
        keywords: "telescope astronomy space",
    },
    EmojiEntry {
        glyph: "🔬",
        keywords: "microscope research science",
    },
    EmojiEntry {
        glyph: "🧬",
        keywords: "dna bio science",
    },
    EmojiEntry {
        glyph: "🩺",
        keywords: "health medical doctor",
    },
    EmojiEntry {
        glyph: "🍎",
        keywords: "apple fruit healthy",
    },
    EmojiEntry {
        glyph: "🍰",
        keywords: "cake dessert birthday",
    },
    EmojiEntry {
        glyph: "🍺",
        keywords: "beer drink social",
    },
];

/// Full bundled SVG icon catalog (86 selectable icons matching Zen's `SVG_ICONS` density and backed by Zendia's icon table).
/// Filters emojis by case-insensitive substring match against keywords or glyph.
pub fn filter_emojis(query: &str) -> Vec<&'static EmojiEntry> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return EMOJI_CATALOG.iter().collect();
    }
    EMOJI_CATALOG
        .iter()
        .filter(|e| e.keywords.contains(&q) || e.glyph.contains(&q))
        .collect()
}

/// Filters the space icons (`SPACE_ICON_TABLE`, IconGuide.md section 9) by name or keyword, case-insensitively.
pub fn filter_svg_icons(query: &str) -> Vec<&'static IconEntry> {
    let q = query.trim().to_ascii_lowercase();
    SPACE_ICON_TABLE
        .iter()
        .filter(|entry| q.is_empty() || entry.name.contains(&q) || entry.meaning.contains(&q))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_icons_and_emojis_are_searchable() {
        assert!(EMOJI_CATALOG.len() >= 90);
        assert!(filter_emojis("rocket").iter().any(|e| e.glyph == "🚀"));
        assert!(filter_svg_icons("hammer").iter().any(|e| e.name == "hammer"));
        assert!(filter_svg_icons("travel").iter().any(|e| e.name == "airplane"));
        assert_eq!(filter_svg_icons("").len(), SPACE_ICON_TABLE.len());
    }
}
