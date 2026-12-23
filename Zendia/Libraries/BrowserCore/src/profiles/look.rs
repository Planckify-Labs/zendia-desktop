/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The round mark that tells one profile from another: a symbol on a colour. Both come from the profile's name until
//! somebody picks others.

use serde::{Deserialize, Serialize};

/// What a profile's mark shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ProfileSymbol {
    /// The first letter of its name.
    #[default]
    Letter,
    Briefcase,
    Graduation,
    Home,
    People,
    Heart,
    Gamepad,
    Coin,
    Cart,
    Flask,
    Airplane,
    Music,
}

impl ProfileSymbol {
    pub const ALL: [Self; 12] = [
        Self::Letter,
        Self::Briefcase,
        Self::Graduation,
        Self::Home,
        Self::People,
        Self::Heart,
        Self::Gamepad,
        Self::Coin,
        Self::Cart,
        Self::Flask,
        Self::Airplane,
        Self::Music,
    ];

    /// Its name in commands and in the registry, which is also that of its space icon.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Letter => "letter",
            Self::Briefcase => "briefcase",
            Self::Graduation => "graduation",
            Self::Home => "home",
            Self::People => "people",
            Self::Heart => "heart",
            Self::Gamepad => "gamepad",
            Self::Coin => "coin",
            Self::Cart => "cart",
            Self::Flask => "flask",
            Self::Airplane => "airplane",
            Self::Music => "music",
        }
    }

    /// The space icon drawn for it, or none where the name's letter stands.
    pub fn icon(self) -> Option<&'static str> {
        (self != Self::Letter).then(|| self.as_str())
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Letter => "First letter",
            Self::Briefcase => "Briefcase",
            Self::Graduation => "Graduation cap",
            Self::Home => "House",
            Self::People => "People",
            Self::Heart => "Heart",
            Self::Gamepad => "Gamepad",
            Self::Coin => "Coin",
            Self::Cart => "Cart",
            Self::Flask => "Flask",
            Self::Airplane => "Airplane",
            Self::Music => "Music",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        Self::ALL
            .into_iter()
            .find(|symbol| symbol.as_str().eq_ignore_ascii_case(raw))
    }
}

// NB: A symbol from a later version reads as the letter, so one unknown word doesn't lose the whole registry.
impl From<String> for ProfileSymbol {
    fn from(raw: String) -> Self {
        Self::parse(&raw).unwrap_or_default()
    }
}

impl From<ProfileSymbol> for String {
    fn from(symbol: ProfileSymbol) -> Self {
        symbol.as_str().to_string()
    }
}

/// The colour of a profile's mark. The window's own colour belongs to its space.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ProfileColour {
    #[default]
    Blue,
    Violet,
    Pink,
    Coral,
    Amber,
    Teal,
}

impl ProfileColour {
    pub const ALL: [Self; 6] = [
        Self::Blue,
        Self::Violet,
        Self::Pink,
        Self::Coral,
        Self::Amber,
        Self::Teal,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Violet => "violet",
            Self::Pink => "pink",
            Self::Coral => "coral",
            Self::Amber => "amber",
            Self::Teal => "teal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Blue => "Blue",
            Self::Violet => "Violet",
            Self::Pink => "Pink",
            Self::Coral => "Coral",
            Self::Amber => "Amber",
            Self::Teal => "Teal",
        }
    }

    pub fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Blue => (0x82, 0xaa, 0xff),
            Self::Violet => (0xb9, 0x9b, 0xff),
            Self::Pink => (0xff, 0x9a, 0xd5),
            Self::Coral => (0xff, 0x8f, 0x7a),
            Self::Amber => (0xff, 0xc4, 0x6b),
            Self::Teal => (0x5f, 0xd6, 0xc6),
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        Self::ALL
            .into_iter()
            .find(|colour| colour.as_str().eq_ignore_ascii_case(raw))
    }
}

impl From<String> for ProfileColour {
    fn from(raw: String) -> Self {
        Self::parse(&raw).unwrap_or_default()
    }
}

impl From<ProfileColour> for String {
    fn from(colour: ProfileColour) -> Self {
        colour.as_str().to_string()
    }
}

/// A profile's mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProfileLook {
    pub symbol: ProfileSymbol,
    pub colour: ProfileColour,
}

/// Starts the name of an icon that is a profile's mark, for rows that carry their icon by name.
pub const MARK_ICON: &str = "profile-mark:";

impl ProfileLook {
    /// The mark of the profile named `name` as an icon's name (`MARK_ICON`, the symbol, the colour and the letter).
    pub fn icon_name(self, name: &str) -> String {
        let letter = letter_of(name);
        format!("{MARK_ICON}{}:{}:{letter}", self.symbol.as_str(), self.colour.as_str())
    }

    /// The mark an icon's name stands for, and its letter.
    pub fn from_icon_name(icon: &str) -> Option<(Self, &str)> {
        let mut parts = icon.strip_prefix(MARK_ICON)?.splitn(3, ':');
        let symbol = ProfileSymbol::parse(parts.next()?)?;
        let colour = ProfileColour::parse(parts.next()?)?;
        Some((Self { symbol, colour }, parts.next()?))
    }
}

/// The names offered when a profile is made. Those that are taken make room for the next.
pub const SUGGESTED_NAMES: [&str; 4] = ["Work", "School", "Family", "Testing"];
/// How many of them are offered at once.
pub const SUGGESTIONS_SHOWN: usize = 3;

/// The words of a name that say what the profile is for.
#[rustfmt::skip]
const KNOWN_WORDS: &[(&[&str], ProfileSymbol, ProfileColour)] = &[
    (&["work", "working", "office", "job", "business", "company", "client", "freelance"], ProfileSymbol::Briefcase, ProfileColour::Blue),
    (&["school", "uni", "university", "college", "study", "studies", "class", "classes", "student"], ProfileSymbol::Graduation, ProfileColour::Amber),
    (&["family", "kid", "children", "mum", "mom", "dad", "parent", "guest", "shared"], ProfileSymbol::People, ProfileColour::Pink),
    (&["home", "personal", "private", "me", "mine"], ProfileSymbol::Home, ProfileColour::Violet),
    (&["test", "testing", "dev", "development", "lab", "demo", "sandbox"], ProfileSymbol::Flask, ProfileColour::Teal),
    (&["game", "gaming", "play", "twitch", "stream", "streaming"], ProfileSymbol::Gamepad, ProfileColour::Violet),
    (&["bank", "banking", "money", "finance", "tax", "taxes", "crypto"], ProfileSymbol::Coin, ProfileColour::Teal),
    (&["shop", "shopping", "store", "deal"], ProfileSymbol::Cart, ProfileColour::Coral),
    (&["travel", "travelling", "traveling", "trip", "holiday", "vacation"], ProfileSymbol::Airplane, ProfileColour::Blue),
    (&["music", "band", "studio"], ProfileSymbol::Music, ProfileColour::Pink),
    (&["date", "dating", "love", "wedding"], ProfileSymbol::Heart, ProfileColour::Coral),
];

/// The mark for a profile named `name` beside others with the colours `taken`, so no two windows look alike while there
/// are colours left.
pub fn look_for_name(name: &str, taken: &[ProfileColour]) -> ProfileLook {
    let words: Vec<String> = name
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let known = words.iter().find_map(|word| {
        KNOWN_WORDS
            .iter()
            .find(|(known, ..)| known.iter().any(|k| word == k || word.strip_suffix('s') == Some(k)))
    });
    let free = |colour: &ProfileColour| !taken.contains(colour);
    // With every colour taken, the one fewest others have.
    let next_colour = || {
        ProfileColour::ALL
            .into_iter()
            .min_by_key(|colour| taken.iter().filter(|other| *other == colour).count())
            .unwrap_or_default()
    };
    ProfileLook {
        symbol: known.map_or(ProfileSymbol::Letter, |(_, symbol, _)| *symbol),
        colour: known
            .map(|(.., colour)| *colour)
            .filter(free)
            .unwrap_or_else(next_colour),
    }
}

/// The letter on the mark of a profile named `name`, or nothing without a name.
pub fn letter_of(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|first| first.to_uppercase().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_goes_by_name_where_icons_do() {
        for (symbol, name) in [(ProfileSymbol::Coin, "Bank"), (ProfileSymbol::Letter, "")] {
            let look = ProfileLook {
                symbol,
                colour: ProfileColour::Teal,
            };
            let icon = look.icon_name(name);
            assert_eq!(
                ProfileLook::from_icon_name(&icon),
                Some((look, letter_of(name).as_str()))
            );
        }
        assert_eq!(ProfileLook::from_icon_name("briefcase"), None);
    }

    #[test]
    fn a_name_brings_its_symbol_and_colour() {
        let look = |name| look_for_name(name, &[]);
        assert_eq!(
            look("Work"),
            ProfileLook {
                symbol: ProfileSymbol::Briefcase,
                colour: ProfileColour::Blue
            }
        );
        assert_eq!(look("my clients").symbol, ProfileSymbol::Briefcase);
        assert_eq!(look("Old school").symbol, ProfileSymbol::Graduation);
        assert_eq!(look("Games!").symbol, ProfileSymbol::Gamepad);
        assert_eq!(look("Personal").symbol, ProfileSymbol::Home);
        // A word inside another says nothing.
        assert_eq!(look("Network").symbol, ProfileSymbol::Letter);
        assert_eq!(look("Database").symbol, ProfileSymbol::Letter);
        assert_eq!(look("").symbol, ProfileSymbol::Letter);
    }

    #[test]
    fn a_colour_that_is_taken_makes_room_for_a_free_one() {
        assert_eq!(
            look_for_name("Work", &[ProfileColour::Blue]).colour,
            ProfileColour::Violet
        );
        assert_eq!(
            look_for_name("Zoë", &[ProfileColour::Blue, ProfileColour::Violet]).colour,
            ProfileColour::Pink
        );
        let mut taken = ProfileColour::ALL.to_vec();
        taken.extend([ProfileColour::Blue, ProfileColour::Violet]);
        assert_eq!(look_for_name("Seventh", &taken).colour, ProfileColour::Pink);
    }

    #[test]
    fn symbols_and_colours_have_names_of_their_own() {
        for symbol in ProfileSymbol::ALL {
            assert_eq!(ProfileSymbol::parse(symbol.as_str()), Some(symbol));
        }
        for colour in ProfileColour::ALL {
            assert_eq!(ProfileColour::parse(colour.as_str()), Some(colour));
        }
        let later: ProfileLook = serde_json::from_str(r#"{"symbol":"submarine","colour":"teal"}"#).unwrap();
        assert_eq!(later.symbol, ProfileSymbol::Letter);
        assert_eq!(later.colour, ProfileColour::Teal);
    }

    #[test]
    fn the_letter_is_the_first_of_the_name() {
        assert_eq!(letter_of("  zoë & co"), "Z");
        assert_eq!(letter_of("éric"), "É");
        assert_eq!(letter_of(" "), "");
    }
}
