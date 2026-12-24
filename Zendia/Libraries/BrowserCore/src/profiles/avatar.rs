/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The pixel avatars of profiles: an animal or another character with one of a few faces, in eight by eight pixels. Its
//! outline is what people remember, so profiles get different ones while there are any left.

/// How many pixels an avatar has each way.
pub const AVATAR_SIDE: usize = 8;
/// How many avatars are offered at once.
pub const AVATARS_OFFERED: usize = 5;

/// What one pixel is painted with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvatarTone {
    Light,
    Ink,
    /// A deep shade of the profile's colour.
    Shade,
}

pub type AvatarPixels = [[Option<AvatarTone>; AVATAR_SIDE]; AVATAR_SIDE];

/// How a character is drawn.
struct Drawing {
    name: &'static str,
    label: &'static str,
    /// The left half of each row, as the right one mirrors it: `#` light, `o` ink, `+` shade.
    rows: [&'static [u8; AVATAR_SIDE / 2]; AVATAR_SIDE],
    /// The upper of the two rows its eyes can take, and the column of the left one.
    eyes: (usize, usize),
    /// The row of its mouth and the column where that starts, for those with one of their own size.
    mouth: Option<(usize, usize)>,
}

#[rustfmt::skip]
const DRAWINGS: [Drawing; 12] = [
    Drawing { name: "bunny", label: "Bunny", eyes: (3, 2), mouth: Some((6, 3)),
        rows: [b".#..", b".+..", b".#..", b".###", b"####", b"####", b"####", b".###"] },
    Drawing { name: "cat", label: "Cat", eyes: (3, 2), mouth: Some((6, 3)),
        rows: [b"#...", b"#+..", b"####", b"####", b"####", b"####", b"####", b".###"] },
    Drawing { name: "panda", label: "Panda", eyes: (2, 2), mouth: Some((5, 3)),
        rows: [b"oo..", b"o###", b"####", b"####", b"####", b"####", b".###", b"...."] },
    Drawing { name: "frog", label: "Frog", eyes: (1, 1), mouth: Some((4, 2)),
        rows: [b".##.", b"####", b"####", b"####", b"####", b"####", b".###", b"...."] },
    Drawing { name: "penguin", label: "Penguin", eyes: (2, 2), mouth: None,
        rows: [b"..oo", b".ooo", b"oo##", b"o###", b"o##+", b"oo##", b".ooo", b".++."] },
    Drawing { name: "bull", label: "Bull", eyes: (3, 2), mouth: None,
        rows: [b"+...", b"+...", b"++##", b"####", b".###", b".+++", b".+o+", b"..++"] },
    Drawing { name: "robot", label: "Robot", eyes: (3, 2), mouth: Some((6, 2)),
        rows: [b"...+", b"...+", b"####", b"####", b"####", b"####", b"####", b".+.."] },
    Drawing { name: "ghost", label: "Ghost", eyes: (2, 2), mouth: Some((5, 3)),
        rows: [b"..##", b".###", b"####", b"####", b"####", b"####", b"####", b"#.#."] },
    Drawing { name: "king", label: "King", eyes: (3, 2), mouth: Some((6, 3)),
        rows: [b"+..+", b"++++", b"####", b"####", b"####", b"####", b"####", b".###"] },
    Drawing { name: "mushroom", label: "Mushroom", eyes: (3, 2), mouth: Some((6, 3)),
        rows: [b"..++", b".#++", b"+++#", b".###", b".###", b".###", b".###", b"..##"] },
    Drawing { name: "alien", label: "Alien", eyes: (3, 2), mouth: Some((6, 3)),
        rows: [b"+...", b".+..", b".###", b"####", b"####", b"####", b".###", b".#.."] },
    Drawing { name: "ninja", label: "Ninja", eyes: (3, 2), mouth: None,
        rows: [b"..oo", b".ooo", b"++++", b"o###", b"o###", b"oooo", b"oooo", b".ooo"] },
];

/// The faces, by their names in commands and in the registry, and what is said of who has one.
const FACES: [(&str, &str); 6] = [
    ("plain", ""),
    ("wide-eyed", ", wide-eyed"),
    ("winking", ", winking"),
    ("cool", " with sunglasses"),
    ("asleep", ", asleep"),
    ("blushing", ", blushing"),
];

/// An open eye of an avatar: its column, its upper row, and how many pixels it is tall.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvatarEye {
    pub x: usize,
    pub y: usize,
    pub height: usize,
}

/// A pixel avatar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Avatar {
    character: u8,
    face: u8,
}

impl Avatar {
    fn new(character: usize, face: usize) -> Self {
        Self {
            character: (character % DRAWINGS.len()) as u8,
            face: (face % FACES.len()) as u8,
        }
    }

    fn drawing(self) -> &'static Drawing {
        &DRAWINGS[self.character as usize]
    }

    /// The avatar for a profile named `name` beside others with those `taken`. Only the first letter counts, so it
    /// holds still while the rest is typed.
    pub fn for_name(name: &str, taken: &[Self]) -> Self {
        let letter = name
            .trim()
            .chars()
            .next()
            .and_then(|first| first.to_lowercase().next())
            .map_or(0, |letter| letter as usize);
        // The next character that fewest others have.
        let character = (0..DRAWINGS.len())
            .map(|step| (letter + step) % DRAWINGS.len())
            .min_by_key(|&character| {
                taken
                    .iter()
                    .filter(|other| other.character as usize == character)
                    .count()
            })
            .unwrap_or_default();
        (0..FACES.len())
            .map(|step| Self::new(character, letter % 7 + step))
            .find(|avatar| !taken.contains(avatar))
            .unwrap_or_else(|| Self::new(character, letter % 7))
    }

    /// This one and others to choose from, all of different characters. Each `turn` brings new ones, until all were
    /// there.
    pub fn offers(self, turn: usize) -> [Self; AVATARS_OFFERED] {
        std::array::from_fn(|place| {
            if place == 0 {
                return self;
            }
            let step = turn * (AVATARS_OFFERED - 1) + place - 1;
            Self::new(
                self.character as usize + 1 + step % (DRAWINGS.len() - 1),
                self.face as usize + 1 + step,
            )
        })
    }

    /// Its name in commands and in the registry, such as "frog-winking".
    pub fn name(self) -> String {
        format!("{}-{}", self.drawing().name, FACES[self.face as usize].0)
    }

    /// The avatar called `raw`, where the face may be left out.
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().to_ascii_lowercase();
        let (character, face) = raw.split_once('-').unwrap_or((&raw, FACES[0].0));
        Some(Self::new(
            DRAWINGS.iter().position(|drawing| drawing.name == character)?,
            FACES.iter().position(|(name, _)| *name == face)?,
        ))
    }

    /// What somebody would call it, such as "Frog, winking".
    pub fn label(self) -> String {
        format!("{}{}", self.drawing().label, FACES[self.face as usize].1)
    }

    /// The eyes that can look somewhere: none of one that sleeps or wears sunglasses.
    pub fn open_eyes(self) -> Vec<AvatarEye> {
        let (y, left) = self.drawing().eyes;
        let right = AVATAR_SIDE - 1 - left;
        let eye = |x, height| AvatarEye { x, y, height };
        match FACES[self.face as usize].0 {
            "cool" | "asleep" => Vec::new(),
            "winking" => vec![eye(left, 2)],
            "wide-eyed" => vec![eye(left, 2), eye(right, 2)],
            _ => vec![eye(left, 1), eye(right, 1)],
        }
    }

    pub fn pixels(self) -> AvatarPixels {
        use AvatarTone::{Ink, Light, Shade};
        let drawing = self.drawing();
        let mut pixels: AvatarPixels = std::array::from_fn(|y| {
            std::array::from_fn(|x| match drawing.rows[y][x.min(AVATAR_SIDE - 1 - x)] {
                b'#' => Some(Light),
                b'o' => Some(Ink),
                b'+' => Some(Shade),
                _ => None,
            })
        });
        // A face is only drawn on what is light.
        let mut put = |y: usize, x: usize, tone: AvatarTone| {
            if pixels[y][x] == Some(Light) {
                pixels[y][x] = Some(tone);
            }
        };
        let (eye, left) = drawing.eyes;
        let right = AVATAR_SIDE - 1 - left;
        match FACES[self.face as usize].0 {
            "wide-eyed" => {
                for y in [eye, eye + 1] {
                    put(y, left, Ink);
                    put(y, right, Ink);
                }
            }
            "winking" => {
                put(eye, left, Ink);
                put(eye + 1, left, Ink);
                put(eye + 1, right, Ink);
                put(eye + 1, right + 1, Ink);
            }
            "cool" => {
                for x in left - 1..=right + 1 {
                    put(eye, x, Ink);
                }
                put(eye + 1, left, Ink);
                put(eye + 1, right, Ink);
            }
            "asleep" => {
                for x in [left - 1, left, right, right + 1] {
                    put(eye + 1, x, Ink);
                }
            }
            face => {
                put(eye, left, Ink);
                put(eye, right, Ink);
                if face == "blushing" {
                    put(eye + 1, left - 1, Shade);
                    put(eye + 1, right + 1, Shade);
                }
            }
        }
        if let Some((y, from)) = drawing.mouth {
            for x in from..AVATAR_SIDE - from {
                put(y, x, Ink);
            }
        }
        pixels
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> impl Iterator<Item = Avatar> {
        (0..DRAWINGS.len()).flat_map(|character| (0..FACES.len()).map(move |face| Avatar::new(character, face)))
    }

    #[test]
    fn no_two_avatars_look_the_same() {
        let drawn: Vec<_> = all().map(Avatar::pixels).collect();
        for (index, avatar) in all().enumerate() {
            assert!(!drawn[..index].contains(&drawn[index]), "{}", avatar.name());
        }
    }

    #[test]
    fn open_eyes_are_where_they_are_drawn() {
        for avatar in all() {
            let pixels = avatar.pixels();
            for eye in avatar.open_eyes() {
                for y in eye.y..eye.y + eye.height {
                    assert_eq!(pixels[y][eye.x], Some(AvatarTone::Ink), "{}", avatar.name());
                }
            }
        }
        assert!(Avatar::parse("cat-asleep").unwrap().open_eyes().is_empty());
        assert_eq!(Avatar::parse("cat-winking").unwrap().open_eyes().len(), 1);
    }

    #[test]
    fn an_avatar_goes_by_its_name() {
        for avatar in all() {
            assert_eq!(Avatar::parse(&avatar.name()), Some(avatar));
        }
        assert_eq!(Avatar::parse("Frog"), Avatar::parse("frog-plain"));
        assert_eq!(Avatar::parse("frog-winking").unwrap().label(), "Frog, winking");
        assert_eq!(Avatar::parse("frog-flying"), None);
        assert_eq!(Avatar::parse("letter"), None);
    }

    #[test]
    fn profiles_get_different_characters_while_there_are_any() {
        let mut taken = Vec::new();
        for number in 0..all().count() {
            let next = Avatar::for_name("Work", &taken);
            assert!(!taken.contains(&next));
            if number < DRAWINGS.len() {
                assert!(taken.iter().all(|other: &Avatar| other.character != next.character));
            }
            taken.push(next);
        }
        Avatar::for_name("Work", &taken);
    }

    #[test]
    fn an_avatar_holds_still_while_a_name_is_typed() {
        let first = Avatar::for_name("r", &[]);
        assert_eq!(Avatar::for_name(" Research", &[]), first);
        let suggested: Vec<_> = super::super::look::SUGGESTED_NAMES
            .iter()
            .map(|name| Avatar::for_name(name, &[]).character)
            .collect();
        for (index, character) in suggested.iter().enumerate() {
            assert!(!suggested[..index].contains(character), "{suggested:?}");
        }
    }

    #[test]
    fn every_avatar_is_offered_in_the_end() {
        let first = Avatar::for_name("Work", &[]);
        let mut seen = Vec::new();
        for turn in 0..40 {
            let offers = first.offers(turn);
            assert_eq!(offers[0], first);
            for (index, avatar) in offers.iter().enumerate() {
                assert!(offers[..index].iter().all(|other| other.character != avatar.character));
                if !seen.contains(avatar) {
                    seen.push(*avatar);
                }
            }
        }
        // All but this character's other faces.
        assert_eq!(seen.len(), all().count() - (FACES.len() - 1));
    }
}
