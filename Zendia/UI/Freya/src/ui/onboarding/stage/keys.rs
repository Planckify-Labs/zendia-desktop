/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Browsing without the mouse. Nobody can know whether they'd like it from being told, so it's tried first: the drop
//! runs out into the row of keys your fingers rest on, and they work on the page. Only then is it a question.

use super::cue::Cue;
use super::facts::{Order, Who};
use super::motion::{Curve, Fade, Feel, Goal};
use super::pages::{LINK_LETTERS, Story, lay_leaf};
use super::play::{Act, Bar, Id, Key, Mods, Pick, Play, Step, What};
use super::ready::Mode;
use super::window::Page;

const HOME_ROW: &str = "asdfghjkl;";
const HOME_ROW_NARROW: &str = "asdfjk";

/// What Space lists, word for word from the browser's own keys.
pub const SPACE_KEYS: [(&str, &str); 20] = [
    ("e", "Explorer"),
    ("E", "Explorer Expand/Collapse"),
    ("m", "Toolbar and Main Menu"),
    ("p", "Yank History"),
    ("x", "Extensions"),
    ("SPC", "Find Tabs, History and Bookmarks"),
    ("-", "Split Window Below"),
    ("/", "Search the Web"),
    ("?", "Keymaps (which-key)"),
    ("|", "Split Window Right"),
    ("a", "+ai"),
    ("b", "+buffer"),
    ("c", "+challenge"),
    ("f", "+file/find"),
    ("o", "+library"),
    ("q", "+quit/session"),
    ("s", "+search"),
    ("u", "+ui"),
    ("w", "+windows"),
    ("TAB", "+spaces"),
];

/// A key on the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tap {
    Letter(char),
    Space,
    Escape,
}

impl Tap {
    pub fn name(self) -> String {
        match self {
            Tap::Letter(letter) => letter.to_uppercase().collect(),
            Tap::Space => "Space".into(),
            Tap::Escape => "Esc".into(),
        }
    }
}

/// A key in glass: which, how wide, and what's written on it now.
#[derive(Clone, Debug, PartialEq)]
pub struct Cap {
    pub tap: Tap,
    pub wide: f32,
    pub word: &'static str,
    pub live: bool,
    /// The one to press next.
    pub next: bool,
    /// The mode the page is in.
    pub now: bool,
    pub down: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Part {
    /// Whether they'd like to see it at all.
    #[default]
    Asking,
    Down,
    More,
    Links,
    Picking,
    /// A link's been opened, so now they know.
    Verdict,
    /// It's a yes.
    Kept,
}

#[derive(Default)]
pub struct Trying {
    part: Part,
    /// The part to go back to when the letters are put away.
    before: Part,
    pub caps: Vec<Cap>,
    pub offers: bool,
    pub list: bool,
    count: usize,
    /// Whether every key so far came from the keyboard.
    hands: bool,
    /// Whether whoever lives with the keys is here.
    friend: bool,
    /// How much of the friend shows: it ducks while the page moves.
    pub up: Option<Fade>,
    ducked: u64,
    pub aside: Option<Fade>,
}

impl Trying {
    pub fn leave(&mut self) {
        self.friend = false;
        self.list = false;
        self.offers = false;
        self.caps.iter_mut().for_each(|cap| cap.down = false);
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for fade in self.up.iter_mut().chain(&mut self.aside) {
            moving |= fade.step(dt);
        }
        moving
    }

    pub fn look_at(&mut self, _clock: f64) {}

    pub fn is_here(&self) -> bool {
        self.friend
    }
}

impl Play {
    pub(super) fn try_keys(&mut self) {
        while self.past.last() == Some(&Step::Keys) {
            self.past.pop();
        }
        self.trying = Trying {
            hands: true,
            offers: true,
            ..Trying::default()
        };
        self.wiping.on = false;
        if let Some(window) = &mut self.window {
            window.story = Story::default();
            window.show(Page::Reading);
        }
        self.under(Bar::new(
            "You can also browse without a mouse, using keys borrowed from the Vim editor. Want a look?",
        ));
        // Each answer holds what it leads to: some keys, or the pointer on a link.
        let from = self.drop.now();
        for (at, no) in [false, true].into_iter().enumerate() {
            let start = Goal::new(from.x, from.y, 60.0, 40.0, 16.0).clear(0.25);
            self.add(Id::Offer(at), What::Offer { no }, start, Feel(0.6, 0.2), 14);
        }
        self.focus = None;
    }

    /// How large a key is, how far the row of them reaches, and where it stands.
    fn row(&self) -> (f32, f32, f32, f32) {
        let (w, h) = (self.w, self.h);
        let foot = if w < 1000.0 { 50.0 } else { 0.0 };
        let side = if foot > 0.0 { 14.0 } else { self.ways_wide() + 40.0 };
        let gap = if self.narrow() { 6.0 } else { 8.0 };
        let (count, units) = if self.trying.offers || self.trying.caps.is_empty() {
            let count = if self.narrow() {
                HOME_ROW_NARROW.len()
            } else {
                HOME_ROW.len()
            } as f32;
            (count, count)
        } else {
            let caps = &self.trying.caps;
            (caps.len() as f32, caps.iter().map(|cap| cap.wide).sum())
        };
        let most = if h < 640.0 { 50.0 } else { 62.0 };
        let key = ((w - 2.0 * side - gap * (count - 1.0)) / units).clamp(30.0, most);
        (key, units * key + gap * (count - 1.0), gap, foot)
    }

    pub(super) fn arrange_keys(&mut self) {
        let (w, h) = (self.w, self.h);
        let (key, long, gap, foot) = self.row();
        let side = if foot > 0.0 { 14.0 } else { self.ways_wide() + 40.0 };
        let most = (w - 2.0 * side).min(960.0);
        let Some(bar) = self.bar() else {
            return;
        };
        let laid = self.lay_bar(bar, most);
        let least = laid.h.max(if self.narrow() { 106.0 } else { 66.0 }) + key + if h < 640.0 { 34.0 } else { 48.0 };
        // The window makes room once, and doesn't move with every sentence.
        let room = self.ground_box().0.max(least + foot);
        if let Some(window) = &mut self.window {
            window.room = room;
        }
        let room = room - foot;
        let edge = (room - laid.h - key - 12.0) / 2.0;
        let y = h - foot - room + edge + laid.h / 2.0 + 2.0;
        self.drop_to(Goal::new(w / 2.0, y, laid.w, laid.h, (laid.h / 2.0).min(30.0)));
        let below = h - foot - edge - key / 2.0 + 2.0;
        if self.trying.offers {
            // The question's two answers stand where the keys will be.
            let wide = ((w - 2.0 * side - gap) / 2.0).min(288.0);
            for at in 0..2 {
                let x = w / 2.0 + if at == 0 { -1.0 } else { 1.0 } * (wide + gap + 2.0) / 2.0;
                self.send(Id::Offer(at), Goal::new(x, below, wide, key, key * 0.36));
            }
        }
        let mut x = w / 2.0 - long / 2.0;
        for at in 0..self.trying.caps.len() {
            let wide = self.trying.caps[at].wide * key;
            self.send(Id::Cap(at), Goal::new(x + wide / 2.0, below, wide, key, key * 0.24));
            x += wide + gap;
        }
        if self.trying.list {
            let page = self.page_box();
            let (wide, tall) = self.list_size();
            let to = Goal::new(
                page.right() - 12.0 - wide / 2.0,
                page.bottom() - 12.0 - tall / 2.0,
                wide,
                tall,
                14.0,
            );
            self.send(Id::List, to);
        }
        self.arrange_friend();
    }

    fn list_size(&self) -> (f32, f32) {
        let page = self.page_box();
        let tall = SPACE_KEYS.len() as f32 * 21.0 + 78.0;
        ((page.w - 24.0).min(330.0), tall.min(page.h - 24.0))
    }

    /* The keys. Each is a drop of its own, and pressing one is pressing glass. */

    fn lay_caps(&mut self, keys: &[(Tap, f32)], from: Goal) {
        for at in 0..self.trying.caps.len() {
            self.let_go(Id::Cap(at), 0.2);
        }
        for at in 0..2 {
            self.let_go(Id::Offer(at), 0.2);
        }
        let middle = keys.len() as f32 / 2.0;
        self.trying.caps = keys
            .iter()
            .map(|(tap, wide)| Cap {
                tap: *tap,
                wide: *wide,
                word: "",
                live: false,
                next: false,
                now: false,
                down: false,
            })
            .collect();
        for at in 0..keys.len() {
            let off = at as f32 - middle;
            let start = Goal::new(from.x + off * 16.0, from.y, 40.0, 34.0, 14.0).clear(0.25);
            self.add(
                Id::Cap(at),
                What::Cap { index: at },
                start,
                Feel(0.6 + 0.02 * off.abs(), 0.2),
                14,
            );
        }
    }

    /// Writes on the keys: the ones that do something now, what they do, and the one to press next.
    fn write_caps(&mut self, does: &[(Tap, &'static str)], next: Option<Tap>, letters: &[char]) {
        for cap in &mut self.trying.caps {
            cap.word = does
                .iter()
                .find(|(tap, _)| *tap == cap.tap)
                .map_or("", |(_, word)| word);
            let lettered = matches!(cap.tap, Tap::Letter(letter) if letters.contains(&letter));
            cap.live = !cap.word.is_empty() || lettered;
            cap.next = Some(cap.tap) == next;
            cap.now = false;
        }
    }

    fn all_keys() -> [(Tap, &'static str); 4] {
        [
            (Tap::Letter('j'), "down"),
            (Tap::Letter('k'), "up"),
            (Tap::Letter('s'), "links"),
            (Tap::Space, "every other key"),
        ]
    }

    fn ask(&mut self, bar: Bar) {
        self.under(bar);
        self.drop.feel(Feel(0.5, 0.16));
        // None of the answers is pressed by a key meant for the page.
        self.focus = None;
    }

    fn ways_on() -> [Pick; 2] {
        [
            Pick::new("I know Vim", Act::KeepKeys),
            Pick::new("Not for me", Act::NoKeys),
        ]
    }

    /// The piece they pressed comes apart into the keys.
    pub(super) fn begin_keys(&mut self) {
        let from = self.piece(Id::Offer(0)).map(|piece| piece.now()).unwrap_or_default();
        self.trying.offers = false;
        self.sound(Cue::Choose(true));
        // From here, Back is back to the question.
        self.past.push(Step::Keys);
        self.ask(Bar::new("Press J, the key with the little bump.").picks(Self::ways_on().into()));
        let row = if self.narrow() { HOME_ROW_NARROW } else { HOME_ROW };
        let keys: Vec<(Tap, f32)> = row.chars().map(|letter| (Tap::Letter(letter), 1.0)).collect();
        self.lay_caps(&keys, from);
        self.trying.part = Part::Down;
        self.write_caps(&[(Tap::Letter('j'), "down")], Some(Tap::Letter('j')), &[]);
    }

    pub(super) fn no_keys(&mut self) {
        self.me.keys = false;
        self.orders.push(Order::Keys(false));
        self.go(Step::End, false);
    }

    /* Trying it */

    fn story(&mut self) -> Option<&mut Story> {
        self.window.as_mut().map(|window| &mut window.story)
    }

    fn travel(&mut self, px: f32) {
        let still = self.still();
        if let Some(story) = self.story() {
            story.by(px, still);
        }
        self.friend_comes();
        self.duck();
    }

    fn looking(&mut self) {
        self.trying.part = Part::Links;
        let does = &Self::all_keys()[..3];
        self.write_caps(does, Some(Tap::Letter('s')), &[]);
        self.tell("See something to open? Press S.");
    }

    fn label_links(&mut self) {
        if let Some(someone) = &mut self.guide.someone {
            someone.tap();
        }
        let page = self.page_box();
        let look = self.look();
        let kept = self.kept.clone();
        let Some(story) = self.story() else {
            return;
        };
        let sheet = lay_leaf(story.leaf, page.w, page.h, &look, &mut kept.borrow_mut());
        story.tags = story
            .in_view(&sheet, page.h)
            .into_iter()
            .zip(LINK_LETTERS.chars())
            .collect();
        let letters: Vec<char> = story.tags.iter().map(|(_, letter)| *letter).collect();
        if letters.is_empty() {
            return self.tell("There’s no link in view here. J or K will find you one.");
        }
        self.trying.before = self.trying.part;
        self.trying.part = Part::Picking;
        if self.trying.before != Part::Verdict {
            self.write_caps(&[], None, &letters);
            self.tell("Every link has a letter now. Type one to open it.");
        }
    }

    fn put_letters_away(&mut self) {
        if let Some(story) = self.story() {
            story.tags.clear();
        }
        self.trying.part = self.trying.before;
        if self.trying.part == Part::Verdict {
            self.write_caps(&Self::all_keys(), None, &[]);
        } else {
            self.looking();
        }
    }

    pub(super) fn follow_link(&mut self, index: usize, mouse: bool) {
        let page = self.page_box();
        let look = self.look();
        let kept = self.kept.clone();
        let Some(window) = &mut self.window else {
            return;
        };
        let sheet = lay_leaf(window.story.leaf, page.w, page.h, &look, &mut kept.borrow_mut());
        let Some(link) = sheet.links.get(index) else {
            return;
        };
        window.story.open(link.to);
        window.show(Page::Reading);
        self.sound(Cue::Choose(true));
        if self.trying.part != Part::Asking {
            self.verdict(mouse);
        }
    }

    fn verdict(&mut self, mouse: bool) {
        if self.trying.part == Part::Kept {
            return;
        }
        let first = self.trying.part != Part::Verdict && self.trying.before != Part::Verdict;
        self.trying.part = Part::Verdict;
        self.trying.before = Part::Verdict;
        self.friend_comes();
        let count = self.trying.count;
        let how = if mouse {
            "The mouse opens links too, and it still will with the keys on.".to_string()
        } else if self.trying.hands {
            format!("You opened this with {count} keys and no mouse.")
        } else {
            format!("That took {count} presses. On your keyboard, your hands never leave this row.")
        };
        let mut bar = Bar::new(how);
        bar.small = Some("If it felt like homework, skip it. There’s a switch in the main menu for later.".into());
        self.ask(bar.picks(vec![
            Pick::new("Keep the keys", Act::KeepKeys),
            Pick::new("Not for me", Act::NoKeys),
        ]));
        if first {
            let keys = [
                (Tap::Letter('j'), 1.0),
                (Tap::Letter('k'), 1.0),
                (Tap::Letter('s'), 1.0),
                (Tap::Space, 3.0),
            ];
            self.lay_caps(&keys, self.drop.now());
        }
        self.write_caps(&Self::all_keys(), None, &[]);
    }

    fn show_list(&mut self, on: bool) {
        if on == self.trying.list {
            return;
        }
        self.trying.list = on;
        if !on {
            return self.let_go(Id::List, 0.16);
        }
        let page = self.page_box();
        let (wide, tall) = self.list_size();
        let at = Goal::new(
            page.right() - 12.0 - wide / 2.0,
            page.bottom() - 2.0 - tall / 2.0,
            wide * 0.96,
            tall * 0.96,
            14.0,
        );
        let still = self.still();
        let piece = self.add(Id::List, What::List, at, Feel(0.36, 0.08), 26);
        if !still {
            piece.life = Fade::between(0.0, 1.0, 0.12, 0.0, Curve::Ease);
        }
    }

    /* It's a yes. Whoever lives with the keys stays, and shows which mode they're in. */

    fn kept_words(&self) -> String {
        let who = self.me.who.name();
        format!("Vim keys are on, and {who} comes with them. Watch the shape change as you press these.")
    }

    pub(super) fn keep_keys(&mut self) {
        self.me.keys = true;
        self.orders.push(Order::Keys(true));
        self.trying.part = Part::Kept;
        self.show_list(false);
        if let Some(story) = self.story() {
            story.tags.clear();
        }
        self.friend_comes();
        let mut done = Pick::new("Done", Act::KeysDone);
        done.main = true;
        self.ask(Bar::new(self.kept_words()).picks(vec![Pick::new("Someone else", Act::OtherOne), done]));
        let keys = [
            (Tap::Escape, 1.25),
            (Tap::Letter('i'), 1.0),
            (Tap::Letter('v'), 1.0),
            (Tap::Space, 3.0),
        ];
        self.lay_caps(&keys, self.drop.now());
        self.in_mode(Mode::Browse);
    }

    pub(super) fn other_one(&mut self) {
        self.me.who = self.me.who.next();
        self.orders.push(Order::Who(self.me.who));
        self.friend_is(Mode::Browse);
        self.in_mode(Mode::Browse);
        self.tell(self.kept_words());
    }

    fn friend_is(&mut self, mode: Mode) {
        let who = self.me.who;
        if let Some(someone) = &mut self.guide.someone {
            someone.be(who, mode, false);
            someone.hop();
        }
    }

    fn in_mode(&mut self, mode: Mode) {
        self.sound(Cue::Mode(mode));
        let does = [
            (Tap::Escape, "browse"),
            (Tap::Letter('i'), "type"),
            (Tap::Letter('v'), "select"),
            (Tap::Space, "every other key"),
        ];
        self.write_caps(&does, None, &[]);
        let at = match mode {
            Mode::Browse => Tap::Escape,
            Mode::Type => Tap::Letter('i'),
            Mode::Select => Tap::Letter('v'),
        };
        for cap in &mut self.trying.caps {
            cap.now = cap.tap == at;
        }
        self.friend_is(mode);
    }

    /* One press, from the keyboard or on the glass */

    pub(super) fn cap_pressed(&mut self, index: usize, by_pointer: bool) {
        let Some(tap) = self.trying.caps.get(index).map(|cap| cap.tap) else {
            return;
        };
        if by_pointer {
            self.trying.hands = false;
        }
        self.focus = None;
        self.tapped(tap, false);
    }

    fn tapped(&mut self, tap: Tap, again: bool) {
        if !again {
            self.sound(Cue::Key(tap));
            self.trying.count += 1;
        }
        if self.trying.list && tap != Tap::Space {
            self.show_list(false);
            let named = |letter: char| {
                SPACE_KEYS
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case(&letter.to_string()))
            };
            if let Tap::Letter(letter) = tap
                && let Some((_, does)) = named(letter)
            {
                let what = match does.strip_prefix('+') {
                    Some(group) => format!("There’s a whole list for {group}"),
                    None => does.to_string(),
                };
                self.tell(format!("{what}, once you’re in. Here it’s only the list."));
            }
            return;
        }
        if tap == Tap::Space {
            return self.show_list(!self.trying.list);
        }
        if self.trying.part == Part::Kept {
            match tap {
                Tap::Escape => self.in_mode(Mode::Browse),
                Tap::Letter('i') => self.in_mode(Mode::Type),
                Tap::Letter('v') => self.in_mode(Mode::Select),
                _ => {}
            }
            return;
        }
        if self.trying.part == Part::Picking {
            let tagged = match tap {
                Tap::Letter(letter) => self
                    .story()
                    .and_then(|story| story.tags.iter().find(|(_, tag)| *tag == letter).map(|(link, _)| *link)),
                _ => None,
            };
            if let Some(link) = tagged {
                return self.follow_link(link, false);
            }
            if tap == Tap::Escape {
                return self.put_letters_away();
            }
            self.trying.count -= 1;
            return self.tell("No link has that letter. The green tags show the ones that do.");
        }
        match tap {
            Tap::Letter('s') => self.label_links(),
            Tap::Letter(letter @ ('j' | 'k')) => {
                self.travel(if letter == 'j' { 60.0 } else { -60.0 });
                match self.trying.part {
                    Part::Down => {
                        self.trying.part = Part::More;
                        let does = &Self::all_keys()[..2];
                        self.write_caps(does, Some(Tap::Letter('j')), &[]);
                        self.tell("That’s down. Hold it to keep going, and K goes back up.");
                    }
                    Part::More => {
                        let far = self.story().is_some_and(|story| story.goal >= story.end.min(180.0));
                        if far {
                            self.looking();
                        }
                    }
                    _ => {}
                }
            }
            _ => self.trying.count -= 1,
        }
    }

    pub(super) fn trying_key(&mut self, key: Key, mods: Mods, repeat: bool) -> bool {
        if mods.ctrl || mods.alt {
            return false;
        }
        let tap = match key {
            // Space on a button is the button's.
            Key::Char(' ') if self.by_keys && self.focus.is_some() => return false,
            Key::Char(' ') => Tap::Space,
            Key::Char(letter) => Tap::Letter(letter.to_ascii_lowercase()),
            // Esc still means back, unless there's something of the keys' own to put away.
            Key::Enter if self.trying.part == Part::Kept && self.focus.is_none() => {
                self.act(Act::KeysDone, false);
                return true;
            }
            Key::Escape if self.trying.list || matches!(self.trying.part, Part::Picking | Part::Kept) => Tap::Escape,
            _ => return false,
        };
        // J is drawn on the answer, so pressing it is an answer too.
        if self.trying.part == Part::Asking {
            if tap != Tap::Letter('j') || repeat {
                return true;
            }
            self.begin_keys();
        }
        if key == Key::Char('H') && !matches!(self.trying.part, Part::Picking | Part::Kept) && !self.trying.list {
            if let Some(window) = &mut self.window
                && window.story.leaf != Default::default()
            {
                window.story.open(Default::default());
                window.show(Page::Reading);
            }
            return true;
        }
        let at = self.trying.caps.iter().position(|cap| cap.tap == tap);
        if let (Some(at), false) = (at, repeat) {
            self.trying.caps[at].down = true;
            if let Some(place) = self.piece(Id::Cap(at)).map(|piece| piece.now()) {
                self.press_glass(Id::Cap(at), place.x, place.y);
            }
        }
        if !repeat || matches!(tap, Tap::Letter('j' | 'k')) {
            self.tapped(tap, repeat);
        }
        true
    }

    pub(super) fn keys_up(&mut self) -> bool {
        let mut any = false;
        for cap in &mut self.trying.caps {
            any |= std::mem::replace(&mut cap.down, false);
        }
        if any {
            self.release_glass();
        }
        any
    }

    pub(super) fn scrolled(&mut self, by: f32) -> bool {
        let over = self.pointer.is_some_and(|(x, y)| self.page_box().holds(x, y));
        let still = self.still();
        let reading = self
            .window
            .as_ref()
            .is_some_and(|window| window.kind == Some(Page::Reading));
        if !over || !reading || self.stage != super::play::Stage::Window {
            return false;
        }
        if let Some(story) = self.story() {
            story.by(by, still);
        }
        self.duck();
        true
    }

    /* Whoever lives with the keys */

    /// A drop comes off the drop, settles in the corner of the page, and is someone.
    fn friend_comes(&mut self) {
        if self.trying.friend {
            return;
        }
        self.trying.friend = true;
        self.trying.up = None;
        let from = self.drop.now();
        self.add(
            Id::Meet,
            What::Nothing,
            Goal::round(from.x, from.y, 40.0).clear(0.6),
            Feel(0.6, 0.2),
            24,
        );
        let who = self.me.who;
        if let Some(someone) = &mut self.guide.someone {
            someone.be(who, Mode::Browse, false);
        }
        let settles = self.beat(0.62);
        self.after(settles, |play| {
            play.let_go(Id::Meet, 0.1);
            play.trying.up = Some(Fade::at(1.0));
            play.guide.there = Some(Fade::at(1.0));
            if let Some(someone) = &mut play.guide.someone {
                someone.hop();
            }
            play.blink_soon();
        });
    }

    /// How large it is, and where its middle is.
    pub(super) fn friend_place(&self) -> (f32, f32, f32) {
        let page = self.page_box();
        let most = if self.w < 900.0 { 112.0 } else { 210.0 };
        let size = (page.h * 0.36).min(page.w * 0.4).min(most);
        let aside = self.trying.aside.as_ref().map_or(0.0, |aside| aside.v());
        (
            size,
            page.right() - size / 2.0 - 6.0 - aside.min(page.w - size),
            page.bottom() - size / 2.0 - 2.0,
        )
    }

    fn arrange_friend(&mut self) {
        if !self.trying.friend {
            return;
        }
        let (wide, _) = self.list_size();
        let to = if self.trying.list { wide + 6.0 } else { 0.0 };
        self.trying
            .aside
            .get_or_insert_with(|| Fade::between(0.0, 0.0, 0.0, 0.0, Curve::Out))
            .go(to, 0.35, 0.0);
        let (size, x, y) = self.friend_place();
        self.guide.middle = Some((x, y));
        self.send(Id::Meet, Goal::round(x, y, size * 0.5).clear(0.6));
    }

    /// As in the browser, whoever it is ducks while the page moves.
    fn duck(&mut self) {
        let Some(up) = &mut self.trying.up else {
            return;
        };
        up.go(0.0, 0.3, 0.0);
        self.trying.ducked += 1;
        let ducked = self.trying.ducked;
        self.after(0.5, move |play| {
            if play.trying.ducked == ducked
                && let Some(up) = &mut play.trying.up
            {
                up.go(1.0, 0.3, 0.0);
            }
        });
    }
}

/// Whoever the browser knows by that name.
pub fn who_is(name: &str) -> Option<Who> {
    [Who::Pip, Who::Duo, Who::Drop]
        .into_iter()
        .find(|who| who.name().eq_ignore_ascii_case(name))
}
