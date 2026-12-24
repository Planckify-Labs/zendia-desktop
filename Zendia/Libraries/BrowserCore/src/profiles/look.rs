/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The round mark that tells one profile from another: an avatar or a symbol on a colour. A profile gets an avatar and a
//! colour that others don't have, until somebody picks others.

use super::avatar::Avatar;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// What a profile's mark shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ProfileSymbol {
    /// None yet: a profile gets its avatar when the list is read.
    #[default]
    Unset,
    Avatar(Avatar),
    /// The first letter of its name.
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
    /// Those that aren't avatars.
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

    /// Its name in commands and in the registry.
    pub fn name(self) -> Cow<'static, str> {
        match self {
            Self::Unset => "unset".into(),
            Self::Avatar(avatar) => avatar.name().into(),
            // NB: "letter" alone was written for every profile without a symbol, before there were avatars.
            Self::Letter => "first-letter".into(),
            _ => self.icon().unwrap_or_default().into(),
        }
    }

    /// The space icon drawn for it, if it's one.
    pub fn icon(self) -> Option<&'static str> {
        match self {
            Self::Unset | Self::Avatar(_) | Self::Letter => None,
            Self::Briefcase => Some("briefcase"),
            Self::Graduation => Some("graduation"),
            Self::Home => Some("home"),
            Self::People => Some("people"),
            Self::Heart => Some("heart"),
            Self::Gamepad => Some("gamepad"),
            Self::Coin => Some("coin"),
            Self::Cart => Some("cart"),
            Self::Flask => Some("flask"),
            Self::Airplane => Some("airplane"),
            Self::Music => Some("music"),
        }
    }

    pub fn avatar(self) -> Option<Avatar> {
        match self {
            Self::Avatar(avatar) => Some(avatar),
            _ => None,
        }
    }

    pub fn label(self) -> Cow<'static, str> {
        let label = match self {
            Self::Unset => "None",
            Self::Avatar(avatar) => return avatar.label().into(),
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
        };
        label.into()
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        Self::ALL
            .into_iter()
            .find(|symbol| symbol.name().eq_ignore_ascii_case(raw))
            .or_else(|| Avatar::parse(raw).map(Self::Avatar))
    }
}

// NB: A symbol from a later version reads as none, so one unknown word doesn't lose the whole registry.
impl From<String> for ProfileSymbol {
    fn from(raw: String) -> Self {
        Self::parse(&raw).unwrap_or_default()
    }
}

impl From<ProfileSymbol> for String {
    fn from(symbol: ProfileSymbol) -> Self {
        symbol.name().into_owned()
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
        format!("{MARK_ICON}{}:{}:{letter}", self.symbol.name(), self.colour.as_str())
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

/// The words of a name that say what the profile is for, and the colours that go with them.
#[rustfmt::skip]
const KNOWN_WORDS: &[(&[&str], ProfileColour)] = &[
    (&["work", "working", "office", "job", "business", "company", "client", "freelance"], ProfileColour::Blue),
    (&["school", "uni", "university", "college", "study", "studies", "class", "classes", "student"], ProfileColour::Amber),
    (&["family", "kid", "children", "mum", "mom", "dad", "parent", "guest", "shared"], ProfileColour::Pink),
    (&["home", "personal", "private", "me", "mine"], ProfileColour::Violet),
    (&["test", "testing", "dev", "development", "lab", "demo", "sandbox"], ProfileColour::Teal),
    (&["game", "gaming", "play", "twitch", "stream", "streaming"], ProfileColour::Violet),
    (&["bank", "banking", "money", "finance", "tax", "taxes", "crypto"], ProfileColour::Teal),
    (&["shop", "shopping", "store", "deal"], ProfileColour::Coral),
    (&["travel", "travelling", "traveling", "trip", "holiday", "vacation"], ProfileColour::Blue),
    (&["music", "band", "studio"], ProfileColour::Pink),
    (&["date", "dating", "love", "wedding"], ProfileColour::Coral),
];

/// The mark for a profile named `name` beside others with the marks `taken`, so no two look alike while there are
/// colours and characters left.
pub fn look_for_name(name: &str, taken: &[ProfileLook]) -> ProfileLook {
    let words: Vec<String> = name
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    let known = words.iter().find_map(|word| {
        KNOWN_WORDS
            .iter()
            .find(|(known, _)| known.iter().any(|k| word == k || word.strip_suffix('s') == Some(k)))
    });
    let free = |colour: &ProfileColour| taken.iter().all(|other| other.colour != *colour);
    // With every colour taken, the one fewest others have.
    let next_colour = || {
        ProfileColour::ALL
            .into_iter()
            .min_by_key(|colour| taken.iter().filter(|other| other.colour == *colour).count())
            .unwrap_or_default()
    };
    let avatars: Vec<_> = taken.iter().filter_map(|other| other.symbol.avatar()).collect();
    ProfileLook {
        symbol: ProfileSymbol::Avatar(Avatar::for_name(name, &avatars)),
        colour: known
            .map(|(_, colour)| *colour)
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
        let avatar = ProfileSymbol::Avatar(Avatar::for_name("Zoë", &[]));
        for (symbol, name) in [
            (ProfileSymbol::Coin, "Bank"),
            (ProfileSymbol::Letter, ""),
            (avatar, "Zoë"),
        ] {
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
    fn a_name_brings_its_colour_and_an_avatar() {
        let look = |name| look_for_name(name, &[]);
        assert_eq!(look("Work").colour, ProfileColour::Blue);
        assert_eq!(look("Old school").colour, ProfileColour::Amber);
        assert_eq!(look("Games!").colour, ProfileColour::Violet);
        // A word inside another says nothing.
        assert_eq!(look("Homework").colour, ProfileColour::Blue);
        for name in ["Work", "Zoë", ""] {
            assert!(look(name).symbol.avatar().is_some());
        }
    }

    #[test]
    fn a_colour_that_is_taken_makes_room_for_a_free_one() {
        let taken = |colours: &[ProfileColour]| {
            colours
                .iter()
                .map(|&colour| ProfileLook {
                    colour,
                    ..ProfileLook::default()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            look_for_name("Work", &taken(&[ProfileColour::Blue])).colour,
            ProfileColour::Violet
        );
        assert_eq!(
            look_for_name("Zoë", &taken(&[ProfileColour::Blue, ProfileColour::Violet])).colour,
            ProfileColour::Pink
        );
        let mut colours = ProfileColour::ALL.to_vec();
        colours.extend([ProfileColour::Blue, ProfileColour::Violet]);
        assert_eq!(look_for_name("Seventh", &taken(&colours)).colour, ProfileColour::Pink);
    }

    #[test]
    fn symbols_and_colours_have_names_of_their_own() {
        let avatar = ProfileSymbol::Avatar(Avatar::for_name("Work", &[]));
        for symbol in ProfileSymbol::ALL.into_iter().chain([avatar]) {
            assert_eq!(ProfileSymbol::parse(&symbol.name()), Some(symbol));
        }
        for colour in ProfileColour::ALL {
            assert_eq!(ProfileColour::parse(colour.as_str()), Some(colour));
        }
        let later: ProfileLook = serde_json::from_str(r#"{"symbol":"submarine","colour":"teal"}"#).unwrap();
        assert_eq!(later.symbol, ProfileSymbol::Unset);
        assert_eq!(later.colour, ProfileColour::Teal);
    }

    #[test]
    fn the_letter_is_the_first_of_the_name() {
        assert_eq!(letter_of("  zoë & co"), "Z");
        assert_eq!(letter_of("éric"), "É");
        assert_eq!(letter_of(" "), "");
    }
}
