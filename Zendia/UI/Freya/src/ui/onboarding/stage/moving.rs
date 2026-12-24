/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Moving in. Each browser found is a drop; pressed, it parts into what it carries. What stays attached comes along,
//! and runs into the sidebar to the place it will live in.

use super::cue::Cue;
use super::facts::{Moved, Order, Source, Thing};
use super::motion::{Feel, Goal};
use super::play::{Act, Id, Key, Place, Play, SourceLook, Step, What};

/// What a drop carries, and whether it's to come along.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    thing: Thing,
    on: bool,
}

/// What the stage is waiting for the browser to say.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    Browser(usize),
    File,
}

#[derive(Default)]
pub struct Moving {
    /// The browser that's parted.
    source: Option<usize>,
    /// Whether files, or passwords that stayed, are in the middle instead.
    filing: bool,
    /// Passwords that wouldn't come: whose.
    locked: Option<usize>,
    profiles: Vec<usize>,
    done: Vec<bool>,
    things: Vec<Held>,
    expect: Option<Expect>,
    answer: Option<Moved>,
    /// Whether what was picked is still on its way into the sidebar.
    flying: usize,
    /// How much of it has landed.
    landed: usize,
    pub folders: Vec<String>,
    pub spaces: usize,
    pub arrived: Vec<Thing>,
    filed: bool,
    pub(super) middle: Goal,
    share: f32,
    drops: f32,
}

impl Moving {
    pub fn anything(&self) -> bool {
        self.filed || self.done.contains(&true)
    }
}

fn sentence(parts: &[&str]) -> String {
    let whole = match parts {
        [] => return String::new(),
        [one] => one.to_string(),
        [one, two] => format!("{one} and {two}"),
        [most @ .., last] => format!("{}, and {last}", most.join(", ")),
    };
    let mut letters = whole.chars();
    letters
        .next()
        .map(|first| format!("{}{}.", first.to_uppercase(), letters.as_str()))
        .unwrap_or_default()
}

impl Play {
    fn source(&self, index: usize) -> Option<&Source> {
        self.facts.sources.get(index)
    }

    fn source_name(&self, index: usize) -> String {
        self.source(index).map(|source| source.name.clone()).unwrap_or_default()
    }

    /// Whether the browser in the middle has profiles to pick from, under the words.
    pub(super) fn has_profiles(&self) -> bool {
        self.step == Step::Move
            && self.moving.expect.is_none()
            && self
                .moving
                .source
                .and_then(|index| self.source(index))
                .is_some_and(|source| source.profiles.len() > 1)
    }

    /// The profiles to pick from, and which is.
    pub(super) fn profiles(&self) -> Option<(Vec<String>, usize)> {
        if !self.has_profiles() {
            return None;
        }
        let index = self.moving.source?;
        let names = self
            .source(index)?
            .profiles
            .iter()
            .map(|profile| profile.name.clone())
            .collect();
        Some((names, self.moving.profiles.get(index).copied().unwrap_or(0)))
    }

    pub(super) fn move_in(&mut self) {
        self.behind(1.3);
        self.moving.source = None;
        self.moving.filing = false;
        self.moving.locked = None;
        self.moving.things.clear();
        self.moving.expect = None;
        self.moving.flying = 0;
        let count = self.facts.sources.len();
        self.moving.profiles.resize(count, 0);
        self.moving.done.resize(count, false);
        let nook = self.nook();
        let clear = if self.dark() { 0.0 } else { 0.12 };
        for index in 0..count {
            let source = &self.facts.sources[index];
            let what = What::Source {
                index,
                mark: source.mark.clone(),
                name: source.name.clone(),
                look: SourceLook::default(),
            };
            let from = Goal::new(nook.x, self.h * (0.35 + index as f32 * 0.07), 24.0, 24.0, 60.0).clear(clear);
            self.add(Id::Source(index), what, from, Feel(0.75, 0.24), 12);
        }
        for (index, (text, act)) in [("From a file", Act::FromFile), ("Nothing to bring", Act::Nothing)]
            .into_iter()
            .enumerate()
        {
            let what = What::Word { text: text.into(), act };
            let from = Goal::new(nook.x, self.h * 0.8, 24.0, 24.0, 26.0).clear(0.15);
            self.add(Id::Word(index), what, from, Feel(0.8, 0.24), 12);
        }
        self.choose(None);
        self.focus_on(if count > 0 { Act::Source(0) } else { Act::Nothing });
    }

    /// The browsers found changed while they were being looked at.
    pub(super) fn sources_changed(&mut self) {
        if self.step == Step::Move && self.moving.expect.is_none() {
            let nook = self.nook();
            self.sweep(nook);
            self.move_in();
        }
    }

    /// Back to all of them, saying how it went or asking.
    fn choose(&mut self, said: Option<(String, String)>) {
        // Going back keeps your place: on the browser, or on the file, you came from.
        let from = match (self.moving.source, self.moving.filing) {
            (Some(index), _) => Some(Act::Source(index)),
            (_, true) => Some(Act::FromFile),
            _ => None,
        };
        self.new_turn();
        self.drop_things(0.2);
        self.sweep_words();
        self.moving.source = None;
        self.moving.filing = false;
        self.moving.locked = None;
        self.moving.expect = None;
        let none = self.facts.sources.is_empty();
        let after = said.is_some();
        let (title, text) = said.unwrap_or_else(|| {
            if none {
                (
                    "No other browser here.".into(),
                    "So there’s nothing to move. If you saved bookmarks or passwords to a file, bring that.".into(),
                )
            } else {
                (
                    "Coming from another browser?".into(),
                    "Press yours to pick what moves over. Zendia only reads it, so nothing changes there.".into(),
                )
            }
        });
        self.say(title, text, Place::Beside);
        let end = if self.moving.anything() {
            "That’s everything"
        } else {
            "Nothing to bring"
        };
        if let Some(word) = self.float_mut(Id::Word(1)) {
            word.what = What::Word {
                text: end.into(),
                act: Act::Nothing,
            };
        }
        for index in 0..self.facts.sources.len() {
            self.feel(Id::Source(index), Feel(0.75, 0.24));
        }
        if after {
            self.focus_on(Act::Nothing);
        } else if let Some(from) = from {
            self.focus_on(from);
        }
    }

    fn drop_things(&mut self, time: f32) {
        for index in 0..self.moving.things.len().max(2) {
            self.let_go(Id::Thing(index), time);
        }
        self.moving.things.clear();
    }

    /// The words only a locked door has.
    fn sweep_words(&mut self) {
        self.let_go(Id::Word(2), 0.2);
        self.let_go(Id::Word(3), 0.2);
    }

    /// Where every browser floats: in the open, or small at the side while one of them is parted.
    pub(super) fn arrange_move(&mut self) {
        let (w, h, narrow) = (self.w, self.h, self.narrow());
        // In the middle of what the sidebar leaves, in the same order whichever side that is.
        let free = w - self.taken();
        let mid = self.across(w - free / 2.0);
        let count = self.facts.sources.len();
        let one = self.moving.source.is_some() || self.moving.filing;
        let share = (h / 830.0)
            .min((free - if narrow { 20.0 } else { 106.0 }) / 424.0)
            .clamp(0.6, 1.0);
        let mut middle = Goal::new(
            mid,
            h * if narrow { 0.52 } else { 0.61 },
            (212.0 * share).max(176.0),
            (212.0 * share).max(170.0),
            0.0,
        );
        // Everything keeps clear of the words, however many lines they take.
        let under = self.said_bottom() + 22.0;
        let line = if narrow { (h * 0.796).min(h - 158.0) } else { h * 0.79 };
        let floor = line - if narrow { 52.0 } else { 40.0 };
        let drops = (104.0 * share).max(if narrow { 84.0 } else { 92.0 });
        middle.y = middle
            .y
            .max(under + middle.h / 2.0)
            .min(h - if narrow { 198.0 } else { 8.0 } - middle.h / 2.0 - drops);
        if !narrow {
            let far = self.across(mid).min(w - 108.0 - middle.w / 2.0 - drops);
            middle.x = self.across(far);
        }
        middle.r = middle.h / 2.0;
        (self.moving.middle, self.moving.share, self.moving.drops) = (middle, share, drops);

        let per_row = if narrow {
            3
        } else if count > 5 {
            count.div_ceil(2)
        } else {
            count.max(1)
        };
        let rows = count.div_ceil(per_row).max(1);
        let gap = ((free - 40.0) / per_row as f32).min(182.0);
        let room = floor - under;
        let big = (gap - 24.0)
            .min(h * 0.21)
            .min(room / rows as f32 - h * 0.07 / rows as f32 - 8.0)
            .clamp(if rows > 1 { 72.0 } else { 84.0 }, 148.0);
        let wide = (w * 0.235).min((room - h * 0.02) / rows.max(2) as f32 - 8.0).min(108.0);
        let source = self.moving.source;
        let yes = match self.moving.things.iter().filter(|held| held.on).count() {
            _ if self.moving.expect.is_some() => None,
            0 => Some("Never mind"),
            taken if taken == self.moving.things.len() => Some("Bring it over"),
            _ => Some("Bring the rest"),
        };
        let mut aside = 0;
        for index in 0..count {
            let open = source == Some(index);
            let small = if narrow { 44.0 } else { (h * 0.08).min(52.0) };
            let others = (count - usize::from(source.is_some())) as f32;
            let to = if open {
                middle
            } else if one {
                let at = aside as f32;
                aside += 1;
                if narrow {
                    let step = ((w - 60.0) / others.max(1.0)).min(74.0);
                    Goal::round(mid + (at - (others - 1.0) / 2.0) * step, h - 146.0, small)
                } else {
                    let step = (h * 0.135).min(90.0).min((h * 0.6) / others.max(1.0));
                    Goal::round(self.across(w - 62.0), h * 0.36 + at * step, small)
                }
            } else if narrow {
                let (row, column) = (index / 3, index % 3);
                let in_row = (count - row * 3).min(3);
                let x = match in_row {
                    1 => 0.5,
                    2 => [0.34, 0.66][column],
                    _ => [0.2, 0.5, 0.8][column],
                };
                let lower = (under - (h * 0.395 - wide / 2.0)).max(0.0);
                let step = (h * 0.165)
                    .max(wide + 10.0)
                    .min((room - wide) / (rows as f32 - 1.0).max(1.0));
                let y = h * [0.41, 0.395, 0.415][column] + row as f32 * step + lower;
                Goal::round(w * x, y, wide)
            } else {
                let (row, column) = (index / per_row, index % per_row);
                let in_row = (count - row * per_row).min(per_row);
                let x = mid + (column as f32 - (in_row as f32 - 1.0) / 2.0) * gap;
                let wave = [0.03, -0.035, 0.02, -0.025, 0.035][index % 5] * if rows > 1 { 0.4 } else { 1.0 };
                let lower = (under - (h * 0.53 - big / 2.0)).max(0.0);
                let y = if rows > 1 {
                    under + big / 2.0 + 10.0 + row as f32 * (big + 18.0) + h * wave
                } else {
                    h * (0.565 + wave) + lower
                };
                Goal::round(x, y, big)
            };
            let done = self.moving.done.get(index).copied().unwrap_or(false);
            let clear = if self.dark() { 0.0 } else { 0.12 };
            self.send(Id::Source(index), to.clear(clear));
            if let Some(Float {
                what: What::Source { look, .. },
                z,
                ..
            }) = self.float_mut(Id::Source(index))
            {
                *look = SourceLook {
                    open,
                    small: !open && one,
                    done,
                    yes: yes.filter(|_| open),
                };
                *z = if open { 13 } else { 12 };
            }
        }
        for index in 0..2 {
            let long = [128.0, 164.0][index] - if narrow { 14.0 } else { 0.0 };
            let (x, y) = if narrow {
                ([-86.0, 92.0][index] * (w / 420.0).min(1.0), line)
            } else {
                ([-104.0, 92.0][index], h * [0.79, 0.815][index])
            };
            let y = if count > 0 { y } else { (h * 0.56).max(under + 40.0) };
            self.send(Id::Word(index), Goal::new(mid + x, y, long, 50.0, 25.0).clear(0.15));
            if let Some(word) = self.float_mut(Id::Word(index)) {
                word.piece.life.go(if one { 0.0 } else { 1.0 }, 0.2, 0.0);
            }
        }
        self.arrange_things();
    }

    fn arrange_things(&mut self) {
        let Moving {
            middle, share, drops, ..
        } = self.moving;
        if let Some(index) = self.moving.source {
            // They hang on the drop: wherever it goes, they come after it.
            let Some(at) = self.piece(Id::Source(index)).map(|piece| piece.now()) else {
                return;
            };
            let turns: &[f32] = match self.moving.things.len() {
                1 => &[90.0],
                2 => &[200.0, -20.0],
                3 => &[200.0, -20.0, 90.0],
                4 => &[197.0, -17.0, 48.0, 132.0],
                _ => &[197.0, -17.0, 38.0, 90.0, 142.0],
            };
            for (index, held) in self.moving.things.clone().into_iter().enumerate() {
                let angle = turns.get(index).copied().unwrap_or(90.0).to_radians();
                let size = if held.on { drops } else { drops * 0.84 };
                let far = drops / 2.0 + if held.on { 0.0 } else { 34.0 * share };
                let to = Goal::round(
                    at.x + angle.cos() * (at.w / 2.0 + far),
                    at.y + angle.sin() * (at.h / 2.0 + far),
                    size,
                );
                self.send(Id::Thing(index), to.clear(if held.on { 0.12 } else { 0.85 }));
            }
        } else if self.moving.locked.is_some() {
            let size = (150.0 * share).max(116.0);
            let y = middle.y - 20.0 * share;
            self.send(Id::Thing(0), Goal::round(middle.x, y, size).clear(0.12));
            for index in 0..2 {
                let to = Goal::new(
                    middle.x + [-106.0, 90.0][index],
                    y + size / 2.0 + 66.0,
                    [122.0, 180.0][index],
                    50.0,
                    25.0,
                );
                self.send(Id::Word(index + 2), to.clear(0.15));
            }
        } else if self.moving.filing {
            let size = (150.0 * share).max(112.0);
            for index in 0..self.moving.things.len() {
                let side = if index > 0 { 1.0 } else { -1.0 };
                let to = Goal::round(
                    middle.x + side * (size / 2.0 + 16.0),
                    middle.y - 20.0 * share + if index > 0 { 12.0 } else { -8.0 },
                    size,
                );
                self.send(Id::Thing(index), to.clear(0.12));
            }
        }
    }

    pub(super) fn source_pressed(&mut self, index: usize) {
        if self.moving.expect.is_some() {
            return;
        }
        if self.moving.source == Some(index) {
            self.bring();
        } else {
            self.part(index);
        }
    }

    /// It parts into what it carries.
    fn part(&mut self, index: usize) {
        let Some(source) = self.source(index) else {
            return;
        };
        let name = source.name.clone();
        self.sound(Cue::Choose(true));
        self.new_turn();
        self.drop_things(0.2);
        self.sweep_words();
        self.moving.source = Some(index);
        self.moving.filing = false;
        self.moving.locked = None;
        self.say(
            format!("Everything from {name}?"),
            "Press anything that should stay behind.",
            Place::Beside,
        );
        self.feel(Id::Source(index), Feel(0.6, 0.24));
        self.hold_things(index);
        self.focus_on(Act::Bring);
    }

    fn hold_things(&mut self, index: usize) {
        let profile = self.moving.profiles.get(index).copied().unwrap_or(0);
        let brings = self
            .source(index)
            .map(|source| source.brings(profile).to_vec())
            .unwrap_or_default();
        let at = self
            .piece(Id::Source(index))
            .map(|piece| piece.now())
            .unwrap_or_default();
        for (index, thing) in brings.iter().enumerate() {
            let what = What::Thing {
                index,
                icon: thing.icon(),
                name: thing.name(),
                small: String::new(),
                on: true,
                going: false,
                file: false,
                act: Some(Act::Carried(index)),
            };
            let from = Goal::new(at.x, at.y, 30.0, 30.0, 60.0).clear(0.12);
            self.add(Id::Thing(index), what, from, Feel(0.45, 0.28), 12);
        }
        self.moving.things = brings.into_iter().map(|thing| Held { thing, on: true }).collect();
    }

    pub(super) fn pick_profile(&mut self, profile: usize) {
        let Some(index) = self.moving.source else {
            return;
        };
        let was = self.moving.profiles[index];
        self.moving.profiles[index] = profile;
        self.sound(Cue::Choose(true));
        let brings = |play: &Self, profile: usize| play.source(index).map(|source| source.brings(profile).to_vec());
        if brings(self, was) == brings(self, profile) {
            for index in 0..self.moving.things.len() {
                if let Some(float) = self.float_mut(Id::Thing(index)) {
                    float.piece.bump(50.0, 0.0);
                }
            }
        } else {
            self.drop_things(0.2);
            self.hold_things(index);
        }
        if let Some(float) = self.float_mut(Id::Source(index)) {
            float.piece.bump(0.0, 70.0);
        }
    }

    pub(super) fn thing_pressed(&mut self, index: usize) {
        let Some(held) = self.moving.things.get_mut(index) else {
            return;
        };
        held.on = !held.on;
        let now = held.on;
        if let Some(What::Thing { on, small, .. }) = self.float_mut(Id::Thing(index)).map(|float| &mut float.what) {
            *on = now;
            *small = if now { String::new() } else { "stays".into() };
        }
        self.sound(Cue::Choose(now));
    }

    /// What was picked runs into the sidebar, each thing to the place it will live in, while the browser reads it.
    pub(super) fn bring(&mut self) {
        let (Some(index), None) = (self.moving.source, self.moving.expect) else {
            return;
        };
        let taking: Vec<Thing> = self
            .moving
            .things
            .iter()
            .filter(|held| held.on)
            .map(|held| held.thing)
            .collect();
        if taking.is_empty() {
            return self.choose(None);
        }
        let Some(source) = self.source(index) else {
            return;
        };
        let profile = self
            .moving
            .profiles
            .get(index)
            .and_then(|profile| source.profiles.get(*profile));
        let order = Order::Bring {
            source: source.key.clone(),
            profile: profile.map(|profile| profile.id.clone()),
            things: taking,
        };
        let name = source.name.clone();
        self.orders.push(order);
        self.sound(Cue::Choose(true));
        self.moving.landed = 0;
        self.new_turn();
        self.moving.expect = Some(Expect::Browser(index));
        self.moving.answer = None;
        self.say(
            "On its way.",
            format!("Reading a copy of what {name} has."),
            Place::Beside,
        );
        let held = std::mem::take(&mut self.moving.things);
        let mut late = 0.0;
        for (index, held) in held.into_iter().enumerate() {
            if held.on {
                self.land(index, held.thing, late);
                late += self.beat(0.19);
            } else {
                self.let_go(Id::Thing(index), 0.22);
            }
        }
        // A lot of it takes a while, and it says so.
        self.after(4.0, |play| {
            if play.moving.expect.is_some() && play.moving.answer.is_none() {
                let after = play.beat(0.2);
                if let Some(said) = play.saying() {
                    said.text.change("Still reading. There’s a lot in there.", after);
                }
            }
        });
    }

    /// Sends one thing into the sidebar, `late` secs from now.
    fn land(&mut self, index: usize, thing: Thing, late: f32) {
        self.moving.flying += 1;
        let low = self.narrow();
        self.after(late, move |play| {
            let Some(to) = play.window.as_ref().map(|window| window.spot(thing, low)) else {
                return;
            };
            if let Some(float) = play.float_mut(Id::Thing(index)) {
                float
                    .piece
                    .feel(Feel(0.6, 0.02))
                    .to(Goal::round(to.0, to.1, 26.0).clear(0.12));
                float.z = 14;
                if let What::Thing { going, act, small, .. } = &mut float.what {
                    *going = true;
                    *act = None;
                    small.clear();
                }
            }
            let lands = play.beat(0.52);
            play.after(lands, move |play| {
                play.let_go(Id::Thing(index), 0.08);
                if let Some(window) = &mut play.window {
                    window.win.bump(90.0, 0.0);
                }
                play.moving.flying -= 1;
                play.moving.landed += 1;
                play.sound(Cue::Into(play.moving.landed));
                if thing != Thing::Bookmarks && !play.moving.arrived.contains(&thing) {
                    play.moving.arrived.push(thing);
                }
                play.show_moved();
                play.wake_town(false);
                play.has_landed();
            });
        });
    }

    /// The browser says how it went.
    pub(super) fn has_moved(&mut self, moved: Moved) {
        if self.moving.expect.is_none() {
            // A file that was dropped in, or picked in a window of its own.
            if self.step != Step::Move {
                self.keep_moved(&moved);
                return;
            }
            if !self.moving.filing {
                self.files();
            }
            self.moving.expect = Some(Expect::File);
            let thing = moved.things.first().copied();
            let index = thing.and_then(|thing| self.moving.things.iter().position(|held| held.thing == thing));
            if let (Some(index), None) = (index, &moved.failed) {
                let thing = self.moving.things[index].thing;
                for other in 0..2 {
                    if other != index {
                        self.let_go(Id::Thing(other), 0.2);
                    }
                }
                self.moving.things.clear();
                self.land(index, thing, 0.0);
            }
        }
        self.moving.answer = Some(moved);
        self.show_moved();
        self.has_landed();
    }

    fn keep_moved(&mut self, moved: &Moved) {
        for folder in &moved.folders {
            if !self.moving.folders.contains(folder) {
                self.moving.folders.push(folder.clone());
            }
        }
        self.moving.spaces += moved.spaces;
    }

    /// Folders and spaces show in the sidebar once their drop has landed and they're known.
    fn show_moved(&mut self) {
        let landed = self.moving.flying == 0;
        let Some(moved) = self.moving.answer.clone().filter(|_| landed) else {
            return;
        };
        self.keep_moved(&moved);
        let (folders, spaces) = (self.moving.folders.clone(), self.moving.spaces);
        if let Some(window) = &mut self.window {
            window.add_folders(&folders);
            window.spaces = spaces;
        }
        self.wake_town(false);
    }

    /// Everything's in, once it has all landed and the browser is done with it.
    fn has_landed(&mut self) {
        if self.moving.flying > 0 || self.moving.answer.is_none() {
            return;
        }
        let settles = self.beat(0.45);
        self.after(settles, |play| {
            let (Some(expect), Some(moved)) = (play.moving.expect.take(), play.moving.answer.take()) else {
                return;
            };
            match expect {
                Expect::File => play.file_is_in(moved),
                Expect::Browser(index) => play.browser_is_in(index, moved),
            }
        });
    }

    fn browser_is_in(&mut self, index: usize, moved: Moved) {
        let name = self.source_name(index);
        self.sound(if moved.failed.is_some() || moved.locked {
            Cue::Choose(false)
        } else {
            Cue::Done
        });
        if let Some(why) = moved.failed {
            return self.choose(Some((format!("{name} couldn’t be read."), why)));
        }
        if moved.locked {
            return self.door_is_locked(index, !moved.things.is_empty());
        }
        self.moving.done[index] = true;
        let narrow = self.narrow();
        let told: Vec<&str> = [
            Thing::Spaces,
            Thing::Bookmarks,
            Thing::History,
            Thing::Passwords,
            Thing::Cookies,
        ]
        .into_iter()
        .filter(|thing| moved.things.contains(thing) && !(*thing == Thing::Spaces && narrow))
        .take(3)
        .map(Thing::then)
        .collect();
        let text = if told.is_empty() {
            "It had nothing in it that was asked for.".into()
        } else {
            sentence(&told)
        };
        self.choose(Some((format!("{name} has moved in."), text)));
    }

    /// The passwords stayed. They wait in the middle, with what to do about it.
    fn door_is_locked(&mut self, index: usize, others: bool) {
        let name = self.source_name(index);
        let own = self.source(index).is_some_and(Source::locks_itself);
        self.new_turn();
        self.moving.source = None;
        self.moving.filing = true;
        self.moving.locked = Some(index);
        self.say(
            if others {
                "All but the passwords."
            } else {
                "The passwords are locked."
            },
            if own {
                format!("{name} keeps them behind its primary password. Save them to a file there, and bring that.")
            } else {
                format!("{name}’s passwords are locked in this computer’s keyring. Unlock it, then try again.")
            },
            Place::Beside,
        );
        let low = self.narrow();
        let from = self
            .window
            .as_ref()
            .map(|window| window.spot(Thing::Passwords, low))
            .unwrap_or_default();
        let what = What::Thing {
            index: 0,
            icon: Thing::Passwords.icon(),
            name: Thing::Passwords.name(),
            small: "locked".into(),
            on: true,
            going: false,
            file: true,
            act: None,
        };
        let at = Goal::new(from.0, from.1, 30.0, 30.0, 80.0).clear(0.12);
        self.add(Id::Thing(0), what, at, Feel(0.6, 0.28), 12);
        let first = if own {
            ("Bring a file", Act::FromFile)
        } else {
            ("Try again", Act::TryAgain)
        };
        for (at, (text, act)) in [first.clone(), ("Leave them there", Act::LeaveThem)]
            .into_iter()
            .enumerate()
        {
            let what = What::Word { text: text.into(), act };
            let from = Goal::new(from.0, from.1, 24.0, 24.0, 26.0).clear(0.15);
            self.add(Id::Word(at + 2), what, from, Feel(0.8, 0.24), 12);
        }
        self.focus_on(first.1);
    }

    pub(super) fn try_passwords_again(&mut self) {
        let Some(index) = self.moving.locked.take() else {
            return;
        };
        let Some(source) = self.source(index) else {
            return;
        };
        let profile = self
            .moving
            .profiles
            .get(index)
            .and_then(|profile| source.profiles.get(*profile));
        let order = Order::Bring {
            source: source.key.clone(),
            profile: profile.map(|profile| profile.id.clone()),
            things: vec![Thing::Passwords],
        };
        self.orders.push(order);
        self.sound(Cue::Choose(true));
        self.moving.landed = 0;
        self.new_turn();
        self.sweep_words();
        self.moving.source = Some(index);
        self.moving.filing = false;
        self.moving.things.clear();
        self.moving.expect = Some(Expect::Browser(index));
        self.moving.answer = None;
        self.say("Trying again.", "", Place::Beside);
        self.land(0, Thing::Passwords, 0.0);
    }

    pub(super) fn leave_passwords(&mut self) {
        let Some(index) = self.moving.locked else {
            return self.choose(None);
        };
        self.moving.done[index] = true;
        let name = self.source_name(index);
        self.choose(Some((
            format!("{name} has moved in."),
            "Its passwords stayed there. You can bring them later, from Settings.".into(),
        )));
    }

    pub(super) fn files(&mut self) {
        self.sound(Cue::Choose(true));
        if let Some(index) = self.moving.locked.take() {
            self.moving.done[index] = true;
        }
        self.new_turn();
        self.drop_things(0.2);
        self.sweep_words();
        self.moving.source = None;
        self.moving.filing = true;
        self.say(
            "Exported a file?",
            "Drop it anywhere in here, or press the kind you have.",
            Place::Beside,
        );
        let at = self.piece(Id::Word(0)).map(|piece| piece.now()).unwrap_or_default();
        let kinds = [(Thing::Bookmarks, "HTML or JSON"), (Thing::Passwords, "CSV")];
        for (index, (thing, small)) in kinds.into_iter().enumerate() {
            let what = What::Thing {
                index,
                icon: thing.icon(),
                name: thing.name(),
                small: small.into(),
                on: true,
                going: false,
                file: true,
                act: Some(Act::TakeFile(index)),
            };
            let from = Goal::new(at.x, at.y, 30.0, 30.0, 80.0).clear(0.12);
            self.add(Id::Thing(index), what, from, Feel(0.6, 0.28), 12);
            self.moving.things.push(Held { thing, on: true });
        }
        self.focus_on(Act::TakeFile(0));
    }

    pub(super) fn pick_file(&mut self, index: usize) {
        if let Some(held) = self.moving.things.get(index) {
            self.orders.push(Order::PickFile(held.thing));
            self.sound(Cue::Choose(true));
        }
    }

    fn file_is_in(&mut self, moved: Moved) {
        self.sound(if moved.failed.is_some() {
            Cue::Choose(false)
        } else {
            Cue::Done
        });
        if let Some(why) = moved.failed {
            return self.choose(Some(("That file couldn’t be read.".into(), why)));
        }
        self.moving.filed = true;
        let told: Vec<&str> = moved.things.iter().map(|thing| thing.then()).collect();
        self.choose(Some(("That file is in.".into(), sentence(&told))));
    }

    /// Dropped on the sidebar, it comes over.
    pub(super) fn source_let_go(&mut self, index: usize) {
        let Some(at) = self.piece(Id::Source(index)).map(|piece| piece.aim()) else {
            return;
        };
        self.feel(Id::Source(index), Feel(0.6, 0.24));
        let over = if self.narrow() {
            at.y > self.h - 190.0
        } else {
            self.across(at.x) < self.taken() + 106.0
        };
        if !over || self.moving.expect.is_some() {
            return;
        }
        if self.moving.source == Some(index) {
            return self.bring();
        }
        self.part(index);
        let parts = self.beat(0.42);
        self.after(parts, |play| play.bring());
    }

    pub(super) fn move_key(&mut self, key: Key) -> bool {
        if key != Key::Escape || self.moving.expect.is_some() {
            return false;
        }
        if self.moving.locked.is_some() {
            self.leave_passwords();
        } else if self.moving.source.is_some() || self.moving.filing {
            self.choose(None);
        } else {
            return false;
        }
        true
    }
}

use super::play::Float;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_moved_in_is_one_sentence() {
        assert_eq!(sentence(&["sites still know you"]), "Sites still know you.");
        assert_eq!(sentence(&["a", "b"]), "A and b.");
        assert_eq!(sentence(&["a", "b", "c"]), "A, b, and c.");
    }
}
