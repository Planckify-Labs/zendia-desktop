/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A line that can be typed in. The stage draws it and the browser's own keys reach it, so it edits as any other line
//! does: by letter and by word, with a selection.

use std::cell::Cell;

use super::pen::{Kept, Type, Words, grey};
use super::play::{Key, Mods};

#[derive(Clone, Debug)]
pub struct Field {
    pub text: String,
    /// In letters, not bytes.
    pub caret: usize,
    pub anchor: usize,
    most: usize,
    /// Whether what's selected is still being composed, as in Japanese or Chinese.
    composing: bool,
    /// Where it was last drawn, and how: what a press on it is measured against.
    pub drawn: Cell<Option<(f32, Type)>>,
}

impl Default for Field {
    fn default() -> Self {
        Self::new("", 400)
    }
}

impl Field {
    pub fn new(text: &str, most: usize) -> Self {
        let mut field = Self {
            text: text.chars().take(most).collect(),
            caret: 0,
            anchor: 0,
            most,
            composing: false,
            drawn: Cell::new(None),
        };
        field.select_all();
        field
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn byte(&self, letter: usize) -> usize {
        self.text
            .char_indices()
            .nth(letter)
            .map_or(self.text.len(), |(at, _)| at)
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.len();
    }

    pub fn range(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> Option<String> {
        let (from, to) = self.range();
        (from < to).then(|| self.text[self.byte(from)..self.byte(to)].to_string())
    }

    /// Puts `text` in the place of what's selected.
    pub fn insert(&mut self, text: &str) -> bool {
        let (from, to) = self.range();
        let room = self.most - (self.len() - (to - from)).min(self.most);
        let clean: String = text.chars().filter(|letter| !letter.is_control()).take(room).collect();
        if clean.is_empty() && from == to {
            return false;
        }
        let bytes = self.byte(from)..self.byte(to);
        self.text.replace_range(bytes, &clean);
        self.caret = from + clean.chars().count();
        self.anchor = self.caret;
        self.composing = false;
        true
    }

    /// Shows `text` while it's being composed. It stays selected, so what's composed next, or in the end, replaces it.
    pub fn compose(&mut self, text: &str) -> bool {
        if text.is_empty() && !self.composing {
            return false;
        }
        let (from, _) = self.range();
        self.insert(text);
        self.anchor = from;
        self.composing = !text.is_empty();
        true
    }

    pub fn clear(&mut self) {
        self.text.clear();
        (self.caret, self.anchor) = (0, 0);
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.chars().take(self.most).collect();
        self.caret = self.len();
        self.anchor = self.caret;
    }

    /// The start of the word before the caret, or the end of the one after it.
    fn word(&self, back: bool) -> usize {
        let letters: Vec<char> = self.text.chars().collect();
        let mut at = self.caret;
        if back {
            while at > 0 && letters[at - 1].is_whitespace() {
                at -= 1;
            }
            while at > 0 && !letters[at - 1].is_whitespace() {
                at -= 1;
            }
        } else {
            while at < letters.len() && letters[at].is_whitespace() {
                at += 1;
            }
            while at < letters.len() && !letters[at].is_whitespace() {
                at += 1;
            }
        }
        at
    }

    fn move_to(&mut self, at: usize, keep: bool) {
        self.caret = at;
        if !keep {
            self.anchor = at;
        }
    }

    pub fn key(&mut self, key: Key, mods: Mods) -> bool {
        if mods.alt {
            return false;
        }
        let (from, to) = self.range();
        let picked = from < to;
        match key {
            Key::Char('a' | 'A') if mods.ctrl => self.select_all(),
            Key::Char(_) if mods.ctrl => return false,
            Key::Char(letter) => {
                self.insert(letter.encode_utf8(&mut [0; 4]));
            }
            Key::Backspace | Key::Delete => {
                if !picked {
                    let back = key == Key::Backspace;
                    self.anchor = match (mods.ctrl, back) {
                        (true, back) => self.word(back),
                        (false, true) => self.caret.saturating_sub(1),
                        (false, false) => (self.caret + 1).min(self.len()),
                    };
                }
                self.insert("");
            }
            Key::Left if picked && !mods.shift => self.move_to(from, false),
            Key::Right if picked && !mods.shift => self.move_to(to, false),
            Key::Left if mods.ctrl => self.move_to(self.word(true), mods.shift),
            Key::Right if mods.ctrl => self.move_to(self.word(false), mods.shift),
            Key::Left => self.move_to(self.caret.saturating_sub(1), mods.shift),
            Key::Right => self.move_to((self.caret + 1).min(self.len()), mods.shift),
            Key::Home => self.move_to(0, mods.shift),
            Key::End => self.move_to(self.len(), mods.shift),
            _ => return false,
        }
        true
    }

    /// How far into the line its first `letters` reach, px.
    pub fn reach(&self, letters: usize, ty: Type, kept: &mut Kept) -> f32 {
        if letters == 0 {
            return 0.0;
        }
        // A space at the end has no width of its own, so what follows it stands in for it.
        let part = &self.text[..self.byte(letters)];
        let width = |text: String, kept: &mut Kept| kept.exact(&Words::new(text, ty, grey(0.0, 1.0)));
        if part.ends_with(char::is_whitespace) {
            width(format!("{part}|"), kept) - width("|".into(), kept)
        } else {
            width(part.to_string(), kept)
        }
    }

    fn nearest(&self, x: f32, kept: &mut Kept) -> usize {
        let Some((left, ty)) = self.drawn.get() else {
            return self.len();
        };
        let (mut best, mut off) = (0, f32::MAX);
        for letters in 0..=self.len() {
            let far = (left + self.reach(letters, ty, kept) - x).abs();
            if far < off {
                (best, off) = (letters, far);
            }
        }
        best
    }

    pub fn press(&mut self, x: f32, kept: &mut Kept) {
        let at = self.nearest(x, kept);
        self.move_to(at, false);
    }

    pub fn drag(&mut self, x: f32, kept: &mut Kept) {
        let at = self.nearest(x, kept);
        self.move_to(at, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: Mods = Mods {
        ctrl: false,
        shift: false,
        alt: false,
    };

    #[test]
    fn typing_replaces_what_is_selected() {
        let mut field = Field::new("Studio", 18);
        field.key(Key::Char('H'), PLAIN);
        field.key(Key::Char('i'), PLAIN);
        assert_eq!(field.text, "Hi");
        field.key(Key::Backspace, PLAIN);
        assert_eq!(field.text, "H");
    }

    #[test]
    fn it_never_takes_more_than_its_most_letters() {
        let mut field = Field::new("", 5);
        field.insert("Bücherei");
        assert_eq!(field.text, "Büche");
        assert!(!field.insert("x"));
    }

    #[test]
    fn what_is_being_composed_is_replaced_by_what_comes_of_it() {
        let mut field = Field::new("", 18);
        field.insert("in ");
        field.compose("と");
        field.compose("とう");
        assert_eq!(
            (field.text.as_str(), field.selected().as_deref()),
            ("in とう", Some("とう"))
        );
        field.compose("");
        field.insert("東");
        assert_eq!(field.text, "in 東");
        assert!(!field.compose(""));
    }

    #[test]
    fn words_are_left_and_deleted_whole() {
        let mut field = Field::default();
        field.insert("find me a train");
        let ctrl = Mods { ctrl: true, ..PLAIN };
        field.key(Key::Backspace, ctrl);
        assert_eq!(field.text, "find me a ");
        field.key(Key::Left, ctrl);
        assert_eq!(field.caret, 8);
        field.key(Key::Home, Mods { shift: true, ..PLAIN });
        assert_eq!(field.selected().as_deref(), Some("find me "));
    }
}
