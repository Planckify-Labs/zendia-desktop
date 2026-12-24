/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Onboarding, played: a drop of glass that asks for everything, answers to being touched, and turns into the browser.
//!
//! This is the stage and what's true at every moment on it: the pieces of glass, the sky, what waits for its turn, and
//! what a press or a key means. Each moment has a file of its own. A moment says where its pieces belong
//! ([`Play::arrange`], asked anew every frame, so a resized window needs nothing more) and what its presses do; springs
//! do the rest.

use std::cell::RefCell;
use std::rc::Rc;

use skia_safe::Rect;

use super::ads::Wiping;
use super::apps::Catching;
use super::command::Commanding;
use super::cue::Cue;
use super::end::Ending;
use super::errand::Panel;
use super::facts::{Answers, Facts, Moved, Order, WindowButton};
use super::field::Field;
use super::keys::Trying;
use super::look::Look;
use super::motion::{Curve, Fade, Feel, Goal, PRESS, Piece, RELEASE};
use super::moving::Moving;
use super::pen::{Align, Hit, Kept, Role, Type, Words};
use super::scene::{HOUSES, PALETTES};
use super::sky::{Sky, SkyGoal};
use super::window::{Window, side_wide};

/// The moments, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    Hello,
    Name,
    Light,
    Move,
    Apps,
    Ready,
    Ads,
    Errand,
    Command,
    Keys,
    End,
}

/// What stands on the stage: only the drop, the sidebar as well, or the whole window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Open,
    Slot,
    Window,
}

impl Step {
    pub const ALL: [Step; 11] = [
        Step::Hello,
        Step::Name,
        Step::Light,
        Step::Move,
        Step::Apps,
        Step::Ready,
        Step::Ads,
        Step::Errand,
        Step::Command,
        Step::Keys,
        Step::End,
    ];

    pub fn stage(self) -> Stage {
        match self {
            Step::Hello | Step::Name | Step::Light => Stage::Open,
            Step::Move | Step::Apps | Step::Ready => Stage::Slot,
            _ => Stage::Window,
        }
    }

    fn next(self) -> Step {
        let at = Self::ALL.iter().position(|step| *step == self).unwrap_or(0);
        Self::ALL[(at + 1).min(Self::ALL.len() - 1)]
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Step::Hello => "hello",
            Step::Name => "name",
            Step::Light => "light",
            Step::Move => "move",
            Step::Apps => "apps",
            Step::Ready => "ready",
            Step::Ads => "ads",
            Step::Errand => "agent",
            Step::Command => "command",
            Step::Keys => "keys",
            Step::End => "end",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|step| step.as_str() == name)
    }
}

/// Everything that can be pressed.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Act {
    Back,
    Skip,
    Start,
    PressDrop,
    NameField,
    NameDone,
    Sun,
    Source(usize),
    Bring,
    Profile(usize),
    Carried(usize),
    FromFile,
    Nothing,
    TryAgain,
    LeaveThem,
    TakeFile(usize),
    Site(usize),
    LetGo(usize),
    Enough,
    ShowMe,
    Wipe,
    Go(Step),
    PickAgent(usize),
    CopyFor(usize),
    LookAgain,
    AskField,
    Send,
    Steps,
    OpenBar,
    BarField,
    Command(usize),
    SeeKeys,
    KeepKeys,
    NoKeys,
    OtherOne,
    KeysDone,
    Cap(usize),
    Link(usize),
    WhereField,
    Engine,
    EngineIs(usize),
    MakeDefault,
    NotDefault,
    Window(WindowButton),
    Sound,
}

/// The name and the light the browser's space has, so it's told only what's new to it.
pub(super) struct Given {
    pub name: String,
    pub light: Option<(usize, Option<bool>)>,
}

/// Which piece of glass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Id {
    Drop,
    Ways,
    Tip,
    Side,
    Panel,
    Source(usize),
    Thing(usize),
    Word(usize),
    Site(usize),
    Enough,
    Guide,
    Meet,
    Cap(usize),
    Offer(usize),
    List,
}

/// What a piece says or shows. It has all it's drawn from, so it can still be drawn while it leaves.
#[derive(Clone, Debug, PartialEq)]
pub enum What {
    Nothing,
    Ways(Vec<(&'static str, Act)>),
    Word {
        text: String,
        act: Act,
    },
    Source {
        index: usize,
        mark: String,
        name: String,
        look: SourceLook,
    },
    Thing {
        index: usize,
        icon: &'static str,
        name: &'static str,
        small: String,
        on: bool,
        going: bool,
        file: bool,
        act: Option<Act>,
    },
    Site {
        index: usize,
        mark: String,
        name: String,
    },
    Guide,
    Tip,
    Panel,
    Cap {
        index: usize,
    },
    Offer {
        no: bool,
    },
    List,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SourceLook {
    pub open: bool,
    pub small: bool,
    pub done: bool,
    /// What pressing the open one does: nothing yet, bring all, bring some, or close it.
    pub yes: Option<&'static str>,
}

/// Something loose on the stage.
pub struct Float {
    pub id: Id,
    pub piece: Piece,
    pub what: What,
    /// Higher ones are drawn later, and pressed first.
    pub z: i32,
    pub leaving: bool,
    /// A picture of another life, so ids can be used again while old ones leave.
    pub born: u64,
}

/// What the drop has in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inside {
    Press,
    Name,
    Sun,
    Start,
    Wipe,
    Bar,
    Palette,
    Where,
    Engines,
}

pub struct Shown {
    pub what: Inside,
    pub life: Fade,
    pub leaving: bool,
    /// The bar it was, if it was one.
    pub bar: Option<Bar>,
}

/// Words that can change where they stand: the old ones leave at once, and the new ones come once they've settled.
#[derive(Clone, Debug)]
pub struct Phrase {
    pub text: String,
    next: Option<String>,
    due: f32,
    pub life: Fade,
}

impl Phrase {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            next: None,
            due: 0.0,
            life: Fade::at(1.0),
        }
    }

    pub fn change(&mut self, text: impl Into<String>, after: f32) {
        let text = text.into();
        if self.next.as_ref().unwrap_or(&self.text) == &text {
            return;
        }
        if self.text == text {
            self.next = None;
            self.life.go(1.0, 0.18, 0.0);
            return;
        }
        self.life.go(0.0, 0.18, 0.0);
        self.next = Some(text);
        self.due = after;
    }

    /// What it will say.
    pub fn saying(&self) -> &str {
        self.next.as_deref().unwrap_or(&self.text)
    }

    fn step(&mut self, dt: f32, still: bool) -> bool {
        if self.next.is_some() {
            self.due -= dt;
            if self.due <= 0.0 || still {
                self.text = self.next.take().unwrap_or_default();
                self.life.go(1.0, 0.18, 0.0);
            }
        }
        if still {
            self.life.finish();
        }
        self.life.step(dt) || self.next.is_some()
    }
}

/// What the drop says below the page: words, and what can be answered.
#[derive(Clone, Debug)]
pub struct Bar {
    pub said: Phrase,
    /// The first line stands out, with this under it.
    pub small: Option<String>,
    pub picks: Vec<Pick>,
    /// Shows the two keys that open the command bar.
    pub press: bool,
    pub go: Option<Act>,
    pub widest: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub label: String,
    pub act: Act,
    /// The one the sentence is asking for.
    pub main: bool,
    pub mark: Option<String>,
    pub chosen: Option<bool>,
}

impl Pick {
    pub fn new(label: &str, act: Act) -> Self {
        Self {
            label: label.to_string(),
            act,
            main: false,
            mark: None,
            chosen: None,
        }
    }
}

impl Bar {
    pub fn new(said: impl Into<String>) -> Self {
        Self {
            said: Phrase::new(said),
            small: None,
            picks: Vec::new(),
            press: false,
            go: None,
            widest: 900.0,
        }
    }

    pub fn go(mut self, act: Act) -> Self {
        self.go = Some(act);
        self
    }

    pub fn picks(mut self, picks: Vec<Pick>) -> Self {
        self.picks = picks;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Big,
    Middle,
    /// Clear of the sidebar.
    Beside,
}

/// Words in the open sky.
pub struct Said {
    pub title: Phrase,
    pub text: Phrase,
    pub place: Place,
    pub rise: [Fade; 2],
    pub life: Fade,
    pub leaving: bool,
}

struct Touch {
    id: Id,
    /// Where on the piece, as shares of its size.
    at: (f32, f32),
    light: f32,
    down: bool,
    since: f64,
    from: (f32, f32),
    size: (f32, f32),
}

struct Down {
    hit: Option<Hit>,
    piece: Option<Id>,
    from: (f32, f32),
    far: bool,
    field: bool,
}

type Job = Box<dyn FnOnce(&mut Play)>;

struct Waiting {
    at: f64,
    /// The moment it belongs to. It's forgotten when that ends.
    turn: Option<u64>,
    job: Job,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    Char(char),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// How large the window has to be to be laid out for a desk. Below, it's a phone's shape.
pub const NARROW: f32 = 700.0;
pub const MERGE_OPEN: f32 = 46.0;
pub const MERGE_WINDOW: f32 = 12.0;
pub const MERGE_KEYS: f32 = 7.0;

pub struct Play {
    pub(super) facts: Facts,
    pub(super) me: Answers,
    pub(super) step: Step,
    pub(super) stage: Stage,
    pub(super) past: Vec<Step>,
    /// Counts the moments, and the turns within them: what waited for one that's over never happens.
    pub(super) turn: u64,
    pub(super) w: f32,
    pub(super) h: f32,
    pub(super) dpr: f32,
    pub(super) clock: f64,
    waiting: Vec<Waiting>,
    pub(super) sky: Sky,
    /// While the sun is carried: how far into night it is.
    pub(super) night: Option<f32>,
    pub(super) day: Fade,
    pub(super) drop: Piece,
    /// Whether the drop is on the stage, and not in the sidebar's glass.
    pub(super) drop_there: bool,
    pub(super) insides: Vec<Shown>,
    pub(super) floats: Vec<Float>,
    pub(super) window: Option<Window>,
    pub(super) said: Vec<Said>,
    pub(super) merge: Fade,
    touch: Option<Touch>,
    down: Option<Down>,
    pub(super) dragged: Option<Id>,
    pub(super) grab: (f32, f32),
    pub(super) pointer: Option<(f32, f32)>,
    pub(super) hover: Option<Act>,
    pub(super) focus: Option<Act>,
    /// Whether the keyboard was used last, so the focus is to be seen.
    pub(super) by_keys: bool,
    pub(super) orders: Vec<Order>,
    /// What's to be heard.
    pub(super) cues: Vec<Cue>,
    pub(super) muted: bool,
    /// What the browser has already.
    pub(super) given: Given,
    pub kept: Rc<RefCell<Kept>>,
    pub(super) name: Field,
    pub(super) pressed: bool,
    /// Where the sun was left, in the sky's own measure.
    pub(super) sun: Option<(f32, f32)>,
    pub(super) clue: Phrase,
    pub(super) moving: Moving,
    pub(super) catching: Catching,
    pub(super) wiping: Wiping,
    pub(super) panel: Option<Panel>,
    pub(super) commanding: Commanding,
    pub(super) trying: Trying,
    pub(super) ending: Ending,
    pub(super) tip: Option<super::end::Tip>,
    pub(super) guide: super::ready::Ready,
    pub(super) easel: super::draw::Easel,
    pub(super) rehearsal: super::rehearsal::Rehearsal,
    /// How many of its px the valley is drawn with while it moves, for a graphics card that can't keep up.
    pub quality: f32,
    births: u64,
    asked_for_more: bool,
}

impl Play {
    pub fn new(facts: Facts, me: Answers, w: f32, h: f32, at: Step) -> Self {
        let dark = me.dark.unwrap_or(facts.dark);
        let sky = Sky::new(
            SkyGoal {
                y: -0.02,
                r: 0.165,
                night: if dark { 1.0 } else { 0.0 },
                ..Default::default()
            },
            PALETTES[me.light.min(PALETTES.len() - 1)].colours(dark),
        );
        let still = facts.still;
        let name = Field::new(&me.name, 18);
        let given = Given {
            name: me.name.clone(),
            light: None,
        };
        let mut play = Self {
            sky,
            day: Fade::at(if dark { 0.0 } else { 1.0 }),
            drop: Piece::new(Goal::new(w / 2.0, -120.0, 90.0, 120.0, 60.0).clear(1.0), Feel(0.7, 0.3)),
            facts,
            me,
            step: Step::Hello,
            stage: Stage::Open,
            past: Vec::new(),
            turn: 0,
            w: w.max(320.0),
            h: h.max(320.0),
            dpr: 1.0,
            clock: 0.0,
            waiting: Vec::new(),
            night: None,
            drop_there: true,
            insides: Vec::new(),
            floats: Vec::new(),
            window: None,
            said: Vec::new(),
            merge: Fade::at(MERGE_OPEN),
            touch: None,
            down: None,
            dragged: None,
            grab: (0.0, 0.0),
            pointer: None,
            hover: None,
            focus: None,
            by_keys: false,
            orders: Vec::new(),
            cues: Vec::new(),
            muted: false,
            given,
            kept: Rc::new(RefCell::new(Kept::default())),
            name,
            pressed: false,
            sun: None,
            clue: Phrase::new(""),
            moving: Moving::default(),
            catching: Catching::default(),
            wiping: Wiping::default(),
            panel: None,
            commanding: Commanding::default(),
            trying: Trying::default(),
            ending: Ending::default(),
            tip: None,
            guide: Default::default(),
            easel: Default::default(),
            rehearsal: Default::default(),
            quality: 1.0,
            births: 0,
            asked_for_more: false,
        };
        play.kept.borrow_mut().still = still;
        play.add(
            Id::Ways,
            What::Ways(Vec::new()),
            Goal::new(w, 54.0, 0.0, 44.0, 22.0),
            Feel(0.45, 0.1),
            30,
        );
        if at == Step::Hello {
            play.go(at, false);
        } else {
            play.jump(at);
        }
        play
    }

    /* What's true everywhere */

    pub fn step_now(&self) -> Step {
        self.step
    }

    pub fn answers(&self) -> &Answers {
        &self.me
    }

    pub fn size(&self) -> (f32, f32) {
        (self.w, self.h)
    }

    /// What the pointer is over, if it answers a press.
    pub fn under_pointer(&self) -> Option<Role> {
        let over = self.hover.as_ref()?;
        self.kept
            .borrow()
            .hits
            .iter()
            .find(|hit| hit.act == *over)
            .map(|hit| hit.role)
    }

    /// What has the keyboard.
    pub fn focused(&self) -> Option<&Act> {
        self.focus.as_ref()
    }

    /// Whether anything on the stage is at `x`, `y`, for when the browser behind it answers the rest.
    pub fn holds(&self, x: f32, y: f32) -> bool {
        self.hit_at(x, y).is_some() || self.glass_at(x, y).is_some()
    }

    /// What's written, for whoever has it read to them.
    pub fn says(&self) -> String {
        let said = self.said.iter().filter(|said| !said.leaving);
        let parts: Vec<&str> = said
            .flat_map(|said| [said.title.saying(), said.text.saying()])
            .filter(|part| !part.is_empty())
            .collect();
        parts.join(" ")
    }

    pub fn take_orders(&mut self) -> Vec<Order> {
        std::mem::take(&mut self.orders)
    }

    pub(super) fn narrow(&self) -> bool {
        self.w < NARROW
    }

    pub(super) fn still(&self) -> bool {
        self.facts.still
    }

    pub(super) fn dark(&self) -> bool {
        self.me.dark.unwrap_or(self.facts.dark)
    }

    pub(super) fn look(&self) -> Look {
        Look::at(self.day.v())
    }

    pub(super) fn place_name(&self) -> String {
        if self.me.name.is_empty() {
            "Home".into()
        } else {
            self.me.name.clone()
        }
    }

    /// How long a movement is waited for: not at all, for people who asked for none.
    pub(super) fn beat(&self, secs: f32) -> f32 {
        if self.facts.still { 0.0 } else { secs }
    }

    /// Does `job` in `secs`, unless the moment is over by then.
    pub(super) fn after(&mut self, secs: f32, job: impl FnOnce(&mut Play) + 'static) {
        self.waiting.push(Waiting {
            at: self.clock + secs as f64,
            turn: Some(self.turn),
            job: Box::new(job),
        });
    }

    /// Does `job` in `secs`, whatever happens until then.
    pub(super) fn later(&mut self, secs: f32, job: impl FnOnce(&mut Play) + 'static) {
        self.waiting.push(Waiting {
            at: self.clock + secs as f64,
            turn: None,
            job: Box::new(job),
        });
    }

    /// From here on, nothing the moment was waiting for counts.
    pub(super) fn new_turn(&mut self) {
        self.turn += 1;
    }

    /// How long until something is due, for a loop that would otherwise rest.
    pub fn next_due(&self) -> Option<f32> {
        self.waiting
            .iter()
            .filter(|waiting| waiting.turn.is_none_or(|turn| turn == self.turn))
            .map(|waiting| (waiting.at - self.clock).max(0.0) as f32)
            .min_by(f32::total_cmp)
    }

    /* Pieces of glass */

    pub(super) fn add(&mut self, id: Id, what: What, at: Goal, feel: Feel, z: i32) -> &mut Piece {
        self.births += 1;
        self.floats.push(Float {
            id,
            piece: Piece::new(at, feel),
            what,
            z,
            leaving: false,
            born: self.births,
        });
        let last = self.floats.len() - 1;
        &mut self.floats[last].piece
    }

    pub(super) fn float(&self, id: Id) -> Option<&Float> {
        self.floats.iter().find(|float| float.id == id && !float.leaving)
    }

    pub(super) fn float_mut(&mut self, id: Id) -> Option<&mut Float> {
        self.floats.iter_mut().find(|float| float.id == id && !float.leaving)
    }

    /// Sends a piece where it belongs, unless it's in the user's hand.
    pub(super) fn send(&mut self, id: Id, to: Goal) {
        if self.dragged != Some(id)
            && let Some(float) = self.float_mut(id)
        {
            float.piece.to(to);
        }
    }

    pub(super) fn feel(&mut self, id: Id, feel: Feel) {
        if let Some(float) = self.float_mut(id) {
            float.piece.feel(feel);
        }
    }

    /// Lets a piece go: it fades over `time`, wherever it is.
    pub(super) fn let_go(&mut self, id: Id, time: f32) {
        if let Some(float) = self.float_mut(id) {
            float.leaving = true;
            float.piece.life.go(0.0, time, 0.0);
        }
    }

    /// Everything loose runs back into `to` and is gone.
    pub(super) fn sweep(&mut self, to: Goal) {
        for float in &mut self.floats {
            if float.leaving || matches!(float.id, Id::Ways) {
                continue;
            }
            float.leaving = true;
            float.piece.life.go(0.0, 0.25, 0.0);
            float
                .piece
                .feel(Feel(0.4, 0.0))
                .to(Goal::new(to.x, to.y, 24.0, 24.0, 12.0));
        }
    }

    pub(super) fn drop_to(&mut self, to: Goal) {
        if self.dragged != Some(Id::Drop) {
            self.drop.to(to);
        }
    }

    /// Puts something in the drop. What was there goes out as the glass changes shape.
    pub(super) fn fill(&mut self, what: Option<Inside>, bar: Option<Bar>, after: f32) {
        for old in &mut self.insides {
            old.leaving = true;
            old.life.go(0.0, 0.16, 0.0);
        }
        if let Some(what) = what {
            self.insides.push(Shown {
                what,
                life: Fade::between(0.0, 1.0, 0.16, self.beat(after), Curve::Ease),
                leaving: false,
                bar,
            });
        }
    }

    pub(super) fn inside(&self) -> Option<&Shown> {
        self.insides.last().filter(|shown| !shown.leaving)
    }

    pub(super) fn bar(&self) -> Option<&Bar> {
        self.inside().and_then(|shown| shown.bar.as_ref())
    }

    pub(super) fn bar_mut(&mut self) -> Option<&mut Bar> {
        self.insides
            .last_mut()
            .filter(|shown| !shown.leaving)
            .and_then(|shown| shown.bar.as_mut())
    }

    /// Says something below the page, in the drop.
    pub(super) fn under(&mut self, bar: Bar) {
        self.drop.feel(Feel(0.5, 0.18));
        self.fill(Some(Inside::Bar), Some(bar), 0.17);
    }

    pub(super) fn tell(&mut self, text: impl Into<String>) {
        let after = self.beat(0.15);
        if let Some(bar) = self.bar_mut() {
            bar.said.change(text, after);
        }
    }

    /* Words in the sky */

    pub(super) fn hush(&mut self) {
        for said in &mut self.said {
            if !said.leaving {
                said.leaving = true;
                said.life.go(0.0, 0.16, 0.0);
            }
        }
    }

    pub(super) fn say(&mut self, title: impl Into<String>, text: impl Into<String>, place: Place) {
        self.hush();
        self.said.push(Said {
            title: Phrase::new(title),
            text: Phrase::new(text),
            place,
            rise: [0.0, 0.07].map(|delay| Fade::between(0.0, 1.0, 0.55, delay, Curve::Out)),
            life: Fade::at(1.0),
            leaving: false,
        });
    }

    pub(super) fn saying(&mut self) -> Option<&mut Said> {
        self.said.last_mut().filter(|said| !said.leaving)
    }

    /// The title and what's under it, as laid out in this window, and where each stands: its middle and its top.
    pub(super) fn said_words(&self, said: &Said) -> [(Words, f32, f32); 2] {
        let (w, h) = (self.w, self.h);
        let look = self.look();
        let beside = said.place == Place::Beside && !self.narrow();
        let size = match said.place {
            Place::Big => (w * 0.09).min(h * 0.13).clamp(46.0, 124.0),
            Place::Beside if h < 700.0 && !self.narrow() => h * 0.074,
            _ => (w * 0.062).min(h * 0.094).clamp(36.0, 84.0),
        };
        let spacing = if said.place == Place::Big { -0.055 } else { -0.045 };
        let (middle, wide) = if beside {
            let taken = self.taken();
            (self.across((taken + w) / 2.0 - 8.0), (w - taken - 34.0).min(1080.0))
        } else {
            (w / 2.0, (w - if self.narrow() { 28.0 } else { 32.0 }).min(1100.0))
        };
        let top = if self.narrow() { (h * 0.09).max(92.0) } else { h * 0.11 };
        let title = Words::new(
            said.title.text.clone(),
            Type::new(size, 600).spacing(spacing * size).lead(size),
            look.ink,
        )
        .wide(wide)
        .align(Align::Middle)
        .even();
        let small = (w * 0.0155).clamp(16.0, 21.0);
        let text = Words::new(said.text.text.clone(), Type::new(small, 400), look.said)
            .wide(wide.min(small * 27.6))
            .align(Align::Middle)
            .even();
        let (long, tall) = self.kept.borrow_mut().measure(&title);
        // Clear of the ways out, where the title reaches that far.
        let ways = self.ways_wide();
        let reaches = self.across(middle) + long / 2.0 > w - 32.0 - ways - 14.0;
        let top = if beside && ways > 0.0 && reaches {
            top.max(92.0)
        } else {
            top
        };
        let below = if said.title.text.is_empty() {
            top
        } else {
            top + tall + 16.0
        };
        [(title, middle, top), (text, middle, below)]
    }

    /// Where the words in the sky end, so nothing floats into them.
    pub(super) fn said_bottom(&self) -> f32 {
        let Some(said) = self.said.last().filter(|said| !said.leaving) else {
            return 0.0;
        };
        let [_, (text, _, top)] = self.said_words(said);
        let tall = if said.text.text.is_empty() {
            0.0
        } else {
            self.kept.borrow_mut().measure(&text).1
        };
        top + tall + if self.has_profiles() { 56.0 } else { 0.0 }
    }

    /* Getting about */

    pub(super) fn go(&mut self, step: Step, back: bool) {
        if !back && self.turn > 0 {
            self.past.push(self.step);
            self.sound_goes_on(step);
        }
        let was = self.stage;
        self.clear();
        self.step = step;
        self.stage = step.stage();
        // Around the window, pieces stand close together and shouldn't run into one.
        let merge = match (self.stage, step) {
            (_, Step::Keys) => MERGE_KEYS,
            (Stage::Window, _) => MERGE_WINDOW,
            _ => MERGE_OPEN,
        };
        self.merge.go(merge, 0.3, 0.0);
        self.offer();
        match (was, self.stage) {
            (Stage::Slot | Stage::Window, Stage::Open) => self.gather(),
            (Stage::Open, Stage::Slot) => return self.pour(),
            (Stage::Window, Stage::Slot) => self.fold(),
            (Stage::Slot, Stage::Slot) => self.tuck(),
            (_, Stage::Window) => self.unfold(),
            _ => {}
        }
        self.begin();
    }

    /// The moment itself, once the stage is set for it.
    pub(super) fn begin(&mut self) {
        match self.step {
            Step::Hello => self.hello(),
            Step::Name => self.ask_name(),
            Step::Light => self.hang_sun(),
            Step::Move => self.move_in(),
            Step::Apps => self.catch(),
            Step::Ready => self.be_ready(),
            Step::Ads => self.wipe(),
            Step::Errand => self.errand(),
            Step::Command => self.command(),
            Step::Keys => self.try_keys(),
            Step::End => self.end(),
        }
    }

    pub(super) fn back(&mut self) {
        if let Some(to) = self.past.pop() {
            self.sound(Cue::Step { to, back: true });
            self.go(to, true);
        }
    }

    /// Straight to a moment, as if everything before it had been answered.
    pub fn jump(&mut self, step: Step) {
        let before = if step == Step::End { Step::Ads } else { step };
        self.past = Step::ALL.into_iter().filter(|other| *other < before).collect();
        if step > Step::Name && self.me.name.is_empty() {
            self.me.name = "Home".into();
        }
        self.go(step, true);
    }

    /// On to the next one, leaving this one as it is.
    fn skip(&mut self) {
        match self.step {
            Step::Light => return self.keep_light(),
            Step::Name => self.name_done(),
            _ => self.go(self.step.next(), false),
        }
    }

    /// The ways out of a moment, always in the same corner.
    fn offer(&mut self) {
        let ways = match self.step {
            Step::Hello => vec![("Skip setup", Act::Start)],
            Step::Name | Step::Light | Step::Move | Step::Apps => vec![("Back", Act::Back), ("Skip", Act::Skip)],
            Step::Ready | Step::End => vec![("Back", Act::Back)],
            _ => vec![("Back", Act::Back), ("Start browsing", Act::Start)],
        };
        let ways = Self::with_sound(self.step, ways);
        if let Some(float) = self.float_mut(Id::Ways) {
            float.what = What::Ways(ways);
        }
    }

    pub(super) fn ways_wide(&self) -> f32 {
        match self.float(Id::Ways).map(|float| &float.what) {
            Some(What::Ways(ways)) if !ways.is_empty() => {
                let labels: f32 = ways.iter().map(|(label, act)| self.way_wide(label, act)).sum();
                labels + 10.0
            }
            _ => 0.0,
        }
    }

    pub(super) fn way_wide(&self, label: &str, act: &Act) -> f32 {
        if *act == Act::Sound {
            return 44.0;
        }
        let words = Words::new(label, Type::new(15.0, 600), self.look().ink);
        (self.kept.borrow_mut().measure(&words).0 + 28.0).max(44.0)
    }

    /// Everything a moment put up goes with it. The window and the drop stay.
    fn clear(&mut self) {
        self.new_turn();
        self.dragged = None;
        self.down = None;
        self.focus = None;
        self.tip = None;
        self.fill(None, None, 0.0);
        self.panel_leaves();
        let to = if self.window.is_some() && self.stage == Stage::Slot {
            self.nook()
        } else {
            self.drop.aim()
        };
        self.sweep(to);
        self.guide.asleep();
        self.trying.leave();
        if let Some(window) = &mut self.window {
            window.shown(true);
        }
    }

    /// Where the drop goes when it runs into the sidebar.
    pub(super) fn nook(&self) -> Goal {
        let (x, y) = if self.narrow() {
            (self.w / 2.0, self.h - 60.0)
        } else {
            (self.across(150.0), self.h * 0.6)
        };
        Goal::round(x, y, 30.0)
    }

    /// The village keeps count: its tower wakes for the name, and a house for each thing that has moved in or been
    /// caught.
    pub(super) fn wake_town(&mut self, all: bool) {
        let folders = self.window.as_ref().map_or(0, |window| window.folders.len());
        let count = usize::from(!self.me.name.is_empty())
            + folders.max(self.moving.folders.len())
            + self.moving.arrived.len()
            + self.me.sites.len();
        self.sky.to.lit = if all { HOUSES } else { (count as f32).min(HOUSES - 1.0) };
    }

    /* One frame */

    /// Moves everything on by the `secs` that have passed. False once nothing moves, and the picture can stay as it is.
    pub fn advance(&mut self, secs: f32) -> bool {
        self.clock += secs as f64;
        let dt = secs.clamp(0.001, 0.034);
        self.asked_for_more = false;
        // What's under the pointer may have moved away.
        if self.down.is_none() && self.pointer.is_some() {
            self.see_hover();
        }
        self.run_due();
        self.arrange();
        let still = self.facts.still;
        let mut moving = self.set_sky(dt, still);
        moving |= self.drop.step(dt, still);
        for float in &mut self.floats {
            moving |= float.piece.step(dt, still);
        }
        for shown in &mut self.insides {
            if still {
                shown.life.finish();
            }
            moving |= shown.life.step(dt);
            if let Some(bar) = &mut shown.bar {
                moving |= bar.said.step(dt, still);
            }
        }
        for said in &mut self.said {
            for fade in said.rise.iter_mut().chain([&mut said.life]) {
                if still {
                    fade.finish();
                }
                moving |= fade.step(dt);
            }
            moving |= said.title.step(dt, still) | said.text.step(dt, still);
        }
        moving |= self.clue.step(dt, still);
        moving |= self.merge.step(dt);
        moving |= self.day.step(dt);
        moving |= self.step_touch(dt);
        if let Some(window) = &mut self.window {
            moving |= window.step(dt, still);
        }
        moving |= self.wiping.step(dt, still);
        moving |= self.step_panel(dt);
        moving |= self.step_story(dt);
        moving |= self.guide.step(dt);
        moving |= self.step_someone(dt);
        moving |= self.step_shot(dt);
        moving |= self.trying.step(dt);
        moving |= self.step_tip(dt);
        moving |= self.kept.borrow_mut().step(dt);
        let gone = |life: &Fade, leaving: bool| leaving && !life.moving();
        self.floats.retain(|float| !gone(&float.piece.life, float.leaving));
        self.insides.retain(|shown| !gone(&shown.life, shown.leaving));
        self.said.retain(|said| !gone(&said.life, said.leaving));
        moving || self.asked_for_more
    }

    fn run_due(&mut self) {
        // What's done may ask for more, due at once.
        for _ in 0..64 {
            let turn = self.turn;
            self.waiting
                .retain(|waiting| waiting.turn.is_none_or(|own| own == turn));
            let due = self
                .waiting
                .iter()
                .enumerate()
                .filter(|(_, waiting)| waiting.at <= self.clock + 1e-4)
                .min_by(|a, b| a.1.at.total_cmp(&b.1.at))
                .map(|(index, _)| index);
            let Some(index) = due else {
                return;
            };
            let waiting = self.waiting.remove(index);
            self.asked_for_more = true;
            (waiting.job)(self);
        }
    }

    fn set_sky(&mut self, dt: f32, still: bool) -> bool {
        let dark = self.dark();
        self.sky.to.night = self.night.unwrap_or(if dark { 1.0 } else { 0.0 });
        if self.night.is_none() {
            self.sky.colours_to = PALETTES[self.me.light.min(PALETTES.len() - 1)].colours(dark);
        }
        self.day
            .go(if dark { 0.0 } else { 1.0 }, if still { 0.0 } else { 0.3 }, 0.0);
        self.sky.step(dt, still)
    }

    /// Lets everything arrive at once, for tests and for people who asked for no motion.
    pub fn settle(&mut self) {
        for _ in 0..1200 {
            if !self.advance(1.0 / 60.0) && self.next_due().is_none_or(|due| due > 1.5) {
                break;
            }
        }
    }

    pub fn resize(&mut self, w: f32, h: f32, dpr: f32) -> bool {
        let (w, h) = (w.max(320.0), h.max(320.0));
        if (self.w, self.h) == (w, h) && self.dpr == dpr {
            return false;
        }
        let first = self.clock == 0.0;
        (self.w, self.h, self.dpr) = (w, h, dpr);
        if first {
            self.drop.jump(Goal {
                x: w / 2.0,
                ..self.drop.now()
            });
        }
        self.wiping.resized();
        true
    }

    /// The facts changed: another agent was found, or the system went dark.
    pub fn learn(&mut self, facts: Facts) -> bool {
        if self.facts == facts {
            return false;
        }
        let was = std::mem::replace(&mut self.facts, facts);
        self.kept.borrow_mut().still = self.facts.still;
        if was.sources != self.facts.sources {
            self.sources_changed();
        }
        if was.agents != self.facts.agents || was.looking != self.facts.looking {
            self.agents_changed();
        }
        self.asked_for_more = true;
        true
    }

    /// The search for agents is over, and what it found is known.
    pub fn looked(&mut self) {
        let facts = Facts {
            looking: false,
            ..self.facts.clone()
        };
        self.learn(facts);
    }

    pub fn moved(&mut self, moved: Moved) {
        self.has_moved(moved);
        self.asked_for_more = true;
    }

    fn arrange(&mut self) {
        self.arrange_ways();
        self.arrange_window();
        match self.step {
            Step::Hello => self.arrange_hello(),
            Step::Name => self.arrange_name(),
            Step::Light => self.arrange_light(),
            Step::Move => self.arrange_move(),
            Step::Apps => self.arrange_apps(),
            Step::Ready => self.arrange_ready(),
            Step::Ads => self.arrange_ads(),
            Step::Errand => self.arrange_errand(),
            Step::Command => self.arrange_command(),
            Step::Keys => self.arrange_keys(),
            Step::End => self.arrange_end(),
        }
    }

    fn arrange_ways(&mut self) {
        let (w, h) = (self.w, self.h);
        let wide = self.ways_wide();
        let first = self.float(Id::Ways).is_some_and(|ways| ways.piece.aim().w == 0.0);
        let to = if self.stage == Stage::Window && self.step != Step::End {
            // While there's a page, they stand below it like everything else.
            if w < 1000.0 {
                Goal::new(w / 2.0, h - 28.0, wide, 44.0, 22.0)
            } else {
                let room = self.window.as_ref().map_or(128.0, |window| window.room);
                Goal::new(w - 18.0 - wide / 2.0, h - room / 2.0, wide, 44.0, 22.0)
            }
        } else if wide == 0.0 {
            Goal::new(w + 90.0, 54.0, 0.0, 44.0, 22.0)
        } else {
            let (edge, top) = if self.narrow() { (18.0, 44.0) } else { (32.0, 54.0) };
            Goal::new(w - edge - wide / 2.0, top, wide, 44.0, 22.0)
        };
        let to = Goal {
            x: self.across(to.x),
            ..to
        };
        if first {
            if let Some(ways) = self.float_mut(Id::Ways) {
                ways.piece.jump(to);
            }
        } else {
            self.send(Id::Ways, to);
        }
    }

    /* A press, as the app's glass answers one (`liquid_glass/press.rs`): lit under the pointer, a few px bigger, and
    pulled a little after a drag, on the same springs. */

    fn piece_mut(&mut self, id: Id) -> Option<&mut Piece> {
        match id {
            Id::Drop => Some(&mut self.drop),
            Id::Side => self.window.as_mut().map(|window| &mut window.win),
            _ => self.float_mut(id).map(|float| &mut float.piece),
        }
    }

    pub(super) fn piece(&self, id: Id) -> Option<&Piece> {
        match id {
            Id::Drop => Some(&self.drop),
            Id::Side => self.window.as_ref().map(|window| &window.win),
            _ => self.float(id).map(|float| &float.piece),
        }
    }

    fn glass_at(&self, x: f32, y: f32) -> Option<Id> {
        let side = self
            .window
            .as_ref()
            .filter(|_| self.stage == Stage::Slot)
            .map(|window| (Id::Side, 1, window.win.now()));
        let drop = self.drop_there.then(|| (Id::Drop, 20, self.drop.now()));
        self.floats
            .iter()
            .filter(|float| !float.leaving && float.what != What::Nothing)
            .map(|float| (float.id, float.z, float.piece.now()))
            .chain(side)
            .chain(drop)
            .filter(|(_, _, place)| place.holds(x, y))
            .max_by_key(|(_, z, _)| *z)
            .map(|(id, _, _)| id)
    }

    pub(super) fn press_glass(&mut self, id: Id, x: f32, y: f32) {
        let still = self.facts.still;
        let since = self.clock;
        let Some(piece) = self.piece_mut(id) else {
            return;
        };
        let at = piece.now();
        let grown = 1.0 + 6.0 / at.w.max(at.h).max(1.0);
        if !still {
            piece.flex([grown, grown, 0.0, 0.0], PRESS);
        }
        self.touch = Some(Touch {
            id,
            at: ((x - at.left()) / at.w.max(1.0), (y - at.top()) / at.h.max(1.0)),
            light: 1.0,
            down: true,
            since,
            from: (x, y),
            size: (at.w.max(1.0), at.h.max(1.0)),
        });
    }

    fn pull_glass(&mut self, x: f32, y: f32) {
        if self.facts.still {
            return;
        }
        let Some(touch) = self.touch.as_ref().filter(|touch| touch.down) else {
            return;
        };
        let ((w, h), id) = (touch.size, touch.id);
        let aspect = w / h;
        let (dx, dy) = ((x - touch.from.0) / aspect, y - touch.from.1);
        let length = dx.hypot(dy);
        if length <= 0.0 {
            return;
        }
        let (nx, ny) = (dx / length, dy / length);
        let base = 1.0 + 6.0 / w.max(h);
        let rubber = 1.0 - 1.0 / (1.0 + length / h / (5.0 * aspect));
        let stretch = 1.0 + (6.0 / h) * rubber * (nx.abs() - ny.abs()).abs();
        let (wide, tall) = if nx.abs() > ny.abs() {
            (stretch, 1.0 / stretch)
        } else {
            (1.0 / stretch, stretch)
        };
        if let Some(piece) = self.piece_mut(id) {
            piece.flex([base * wide, base * tall, nx * 8.0 * rubber, ny * 8.0 * rubber], PRESS);
        }
    }

    pub(super) fn release_glass(&mut self) {
        let Some(touch) = self.touch.as_ref().filter(|touch| touch.down) else {
            return;
        };
        // However short the click, it has time to show.
        let since = touch.since;
        let left = (0.09 - (self.clock - since)).max(0.0) as f32;
        self.later(left, move |play| {
            let Some(touch) = play.touch.as_mut().filter(|touch| touch.since == since) else {
                return;
            };
            touch.down = false;
            let id = touch.id;
            if let Some(piece) = play.piece_mut(id) {
                piece.flex([1.0, 1.0, 0.0, 0.0], RELEASE);
            }
        });
    }

    fn step_touch(&mut self, dt: f32) -> bool {
        let Some(touch) = &mut self.touch else {
            return false;
        };
        if touch.down {
            return false;
        }
        touch.light -= dt / 0.22;
        if touch.light <= 0.0 {
            self.touch = None;
        }
        true
    }

    /// Where a press's light is, in px on the stage, and how strong.
    pub(super) fn touch_on(&self, id: Id) -> Option<(f32, f32, f32)> {
        let touch = self.touch.as_ref().filter(|touch| touch.id == id)?;
        let at = self.piece(id)?.shown();
        Some((at.left() + touch.at.0 * at.w, at.top() + touch.at.1 * at.h, touch.light))
    }

    /* The pointer */

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        let holds = |area: &Rect| x >= area.left && x < area.right && y >= area.top && y < area.bottom;
        self.kept
            .borrow()
            .hits
            .iter()
            .rev()
            .find(|hit| holds(&hit.area))
            .cloned()
    }

    fn see_hover(&mut self) -> bool {
        let hover = self.pointer.and_then(|(x, y)| self.hit_at(x, y)).map(|hit| hit.act);
        let changed = hover != self.hover;
        self.hover = hover;
        changed
    }

    /// Every one of these says whether the stage has to be drawn again.
    pub fn pointer_moved(&mut self, x: f32, y: f32) -> bool {
        self.pointer = Some((x, y));
        self.trying.look_at(self.clock);
        let Some(down) = &mut self.down else {
            let looks = self.follow_eyes();
            return self.see_hover() | self.hovered() | self.mark_hovered() | looks;
        };
        if !down.far && (x - down.from.0).hypot(y - down.from.1) < 5.0 {
            return false;
        }
        let first = !down.far;
        down.far = true;
        if down.field {
            self.field_drag(x);
            return true;
        }
        let carried = down.hit.as_ref().is_some_and(|hit| hit.carried);
        match down.piece {
            Some(id) if carried => {
                if first {
                    self.dragged = Some(id);
                }
                self.carry_on(id, x, y);
            }
            _ => {}
        }
        self.pull_glass(x, y);
        true
    }

    pub fn pointer_left(&mut self) -> bool {
        if self.down.is_some() {
            return false;
        }
        self.pointer = None;
        self.see_hover()
    }

    pub fn pointer_down(&mut self, x: f32, y: f32) -> bool {
        self.pointer = Some((x, y));
        let showed = std::mem::replace(&mut self.by_keys, false);
        if self.step == Step::End && self.arrive_early() {
            return true;
        }
        let hit = self.hit_at(x, y);
        let piece = hit.as_ref().and_then(|hit| hit.piece).or_else(|| self.glass_at(x, y));
        if let Some(id) = piece {
            self.press_glass(id, x, y);
        }
        let field = hit.as_ref().is_some_and(|hit| self.is_field(&hit.act));
        if let (true, Some(hit)) = (field, &hit) {
            self.focus = Some(hit.act.clone());
            self.field_press(x);
        } else if hit.as_ref().is_some_and(|hit| hit.carried)
            && let Some(id) = piece
        {
            let at = self.piece(id).map(|piece| piece.now()).unwrap_or_default();
            self.grab = (x - at.x, y - at.y);
            self.take_hold(id, x, y);
        }
        let any = hit.is_some() || piece.is_some();
        self.down = Some(Down {
            hit,
            piece,
            from: (x, y),
            far: false,
            field,
        });
        any || showed
    }

    pub fn pointer_up(&mut self, x: f32, y: f32) -> bool {
        self.release_glass();
        let Some(down) = self.down.take() else {
            return false;
        };
        if let Some(id) = self.dragged.take() {
            self.let_down(id, x, y);
        } else if let Some(hit) = down.hit
            && !down.field
            && !(down.far && hit.carried)
            && self.hit_at(x, y).is_some_and(|over| over.act == hit.act)
        {
            self.act(hit.act, true);
        }
        self.pointer = Some((x, y));
        true
    }

    pub fn wheel(&mut self, x: f32, y: f32, by: f32) -> bool {
        self.pointer = Some((x, y));
        self.scrolled(by)
    }

    /// Something carried is taken in hand, moved, and let down again.
    fn take_hold(&mut self, id: Id, x: f32, y: f32) {
        match (self.step, id) {
            (Step::Light, Id::Drop) => {
                let (sx, sy) = self.to_sky(x, y);
                let now = self.sky.now();
                self.grab = (sx - now.x, sy - now.y);
            }
            (Step::Ads, Id::Drop) => self.wipe_from(x, y),
            _ => {}
        }
    }

    fn carry_on(&mut self, id: Id, x: f32, y: f32) {
        match (self.step, id) {
            (Step::Light, Id::Drop) => {
                let (sx, sy) = self.to_sky(x, y);
                self.hang_at(sx - self.grab.0, sy - self.grab.1);
                self.clue.change("", 0.0);
            }
            (Step::Ads, Id::Drop) => self.wipe_to(x, y),
            _ => {
                let grab = self.grab;
                if let Some(piece) = self.piece_mut(id) {
                    let to = Goal {
                        x: x - grab.0,
                        y: y - grab.1,
                        ..piece.aim()
                    };
                    piece.feel(Feel(0.09, 0.0)).to(to);
                }
            }
        }
    }

    fn let_down(&mut self, id: Id, x: f32, _y: f32) {
        match (self.step, id) {
            (Step::Light, Id::Drop) => self.sun_let_go("Press to keep"),
            (Step::Move, Id::Source(index)) => self.source_let_go(index),
            (Step::Apps, Id::Site(index)) => self.site_let_go(index),
            (Step::Ads, Id::Drop) => self.wipe_rests(),
            _ => {
                let _ = x;
            }
        }
    }

    /// Whether everything stands the other way round, the valley too, for the browser has its sidebar on the right.
    pub(super) fn is_flipped(&self) -> bool {
        self.facts.sidebar.right
    }

    /// Where something is that would be `x` from the left if the sidebar stood there. Works both ways.
    pub(super) fn across(&self, x: f32) -> f32 {
        if self.is_flipped() { self.w - x } else { x }
    }

    /// How much of the stage's side the sidebar takes, when it's on its own.
    pub(super) fn taken(&self) -> f32 {
        if self.narrow() {
            0.0
        } else {
            side_wide(&self.facts) + 24.0
        }
    }

    /// From the stage's px to the sky's own measure, and back.
    pub(super) fn to_sky(&self, x: f32, y: f32) -> (f32, f32) {
        ((self.across(x) - self.w / 2.0) / self.h, (self.h / 2.0 - y) / self.h)
    }

    pub(super) fn to_stage(&self, x: f32, y: f32) -> (f32, f32) {
        (self.across(self.w / 2.0 + x * self.h), self.h / 2.0 - y * self.h)
    }

    /* What a press means */

    pub fn act(&mut self, act: Act, by_pointer: bool) {
        // What was pressed keeps the focus, for whoever goes on with the keyboard. The window's buttons and the sound are
        // none of it.
        if !matches!(act, Act::Window(_) | Act::Sound) {
            self.focus = Some(act.clone());
        }
        match act {
            Act::Window(button) => self.orders.push(Order::Window(button)),
            Act::Sound => self.toggle_sound(),
            Act::Back => self.back(),
            Act::Skip => self.skip(),
            Act::Start => {
                if self.me.name.is_empty() {
                    self.me.name = "Home".into();
                }
                self.go(Step::End, false);
            }
            Act::PressDrop => self.press_drop(),
            Act::NameDone => self.name_done(),
            Act::Sun => self.keep_light(),
            Act::Source(index) => self.source_pressed(index),
            Act::Bring => self.bring(),
            Act::Profile(index) => self.pick_profile(index),
            Act::Carried(index) => self.thing_pressed(index),
            Act::FromFile => self.files(),
            Act::Nothing => self.go(Step::Apps, false),
            Act::TryAgain => self.try_passwords_again(),
            Act::LeaveThem => self.leave_passwords(),
            Act::TakeFile(index) => self.pick_file(index),
            Act::Site(index) => self.keep_site(index),
            Act::LetGo(index) => self.let_site_go(index),
            Act::Enough => self.go(Step::Ready, false),
            Act::ShowMe => self.go(Step::Ads, false),
            Act::Wipe => {}
            Act::Go(step) => self.go(step, false),
            Act::PickAgent(index) => self.pick_agent(index),
            Act::CopyFor(index) => self.copy_for(index),
            Act::LookAgain => self.look_again(),
            Act::Send => self.send_errand(),
            Act::Steps => self.toggle_steps(),
            Act::OpenBar => self.open_bar(),
            Act::Command(index) => self.run_command(index),
            Act::SeeKeys => self.begin_keys(),
            Act::KeepKeys => self.keep_keys(),
            Act::NoKeys => self.no_keys(),
            Act::OtherOne => self.other_one(),
            Act::KeysDone => self.go(Step::End, false),
            Act::Cap(index) => self.cap_pressed(index, by_pointer),
            Act::Link(index) => self.follow_link(index, by_pointer),
            Act::Engine => self.engines(),
            Act::EngineIs(index) => self.engine_is(index),
            Act::MakeDefault => self.default_answer(true),
            Act::NotDefault => self.default_answer(false),
            Act::NameField | Act::AskField | Act::BarField | Act::WhereField => {}
        }
    }

    /* The keyboard */

    pub(super) fn is_field(&self, act: &Act) -> bool {
        matches!(act, Act::NameField | Act::AskField | Act::BarField | Act::WhereField)
    }

    pub(super) fn field_mut(&mut self) -> Option<&mut Field> {
        match self.focus {
            Some(Act::NameField) => Some(&mut self.name),
            Some(Act::AskField) => self.panel.as_mut().map(|panel| &mut panel.ask),
            Some(Act::BarField) => Some(&mut self.commanding.find),
            Some(Act::WhereField) => Some(&mut self.ending.address),
            _ => None,
        }
    }

    /// Whether keys go into a line of text, so the app sends what's typed as text.
    pub fn typing(&self) -> bool {
        self.focus.as_ref().is_some_and(|act| self.is_field(act))
    }

    fn field_press(&mut self, x: f32) {
        let kept = self.kept.clone();
        if let Some(field) = self.field_mut() {
            field.press(x, &mut kept.borrow_mut());
        }
    }

    fn field_drag(&mut self, x: f32) {
        let kept = self.kept.clone();
        if let Some(field) = self.field_mut() {
            field.drag(x, &mut kept.borrow_mut());
        }
    }

    pub(super) fn field_changed(&mut self) {
        match self.focus {
            Some(Act::NameField) => self.drop.bump(0.0, 90.0),
            Some(Act::BarField) => self.commanding.changed(),
            Some(Act::AskField) => {
                if let Some(panel) = &mut self.panel {
                    panel.typed = true;
                }
            }
            _ => {}
        }
    }

    pub fn paste(&mut self, text: &str) -> bool {
        let took = self.field_mut().is_some_and(|field| field.insert(text));
        if took {
            self.field_changed();
        }
        took
    }

    /// What's being composed in the line that's being typed in, before it's text.
    pub fn compose(&mut self, text: &str) -> bool {
        let took = self.field_mut().is_some_and(|field| field.compose(text));
        if took {
            self.field_changed();
        }
        took
    }

    /// What's selected in the line that's being typed in, for copying; cut out of it if `cut`.
    pub fn copy(&mut self, cut: bool) -> Option<String> {
        let field = self.field_mut()?;
        let text = field.selected()?;
        if cut {
            field.insert("");
            self.field_changed();
        }
        Some(text)
    }

    /// A key goes down. Everything is taken while onboarding covers the window.
    pub fn key(&mut self, key: Key, mods: Mods, repeat: bool) -> bool {
        // Whoever types before the field is there has begun to fill it in, so none of it is lost.
        let writes = matches!(key, Key::Char(letter) if letter != ' ') && !mods.ctrl && !mods.alt;
        if self.step == Step::Hello && self.pressed && writes {
            self.go(Step::Name, false);
        }
        if self.step == Step::End && self.arrive_early() && !writes {
            return true;
        }
        if self.typing()
            && let Some(field) = self.field_mut()
        {
            let before = field.text.clone();
            if field.key(key, mods) {
                if field.text != before {
                    self.field_changed();
                }
                return true;
            }
        }
        if self.moment_key(key, mods, repeat) {
            return true;
        }
        match key {
            Key::Tab => self.tab(mods.shift),
            Key::Enter | Key::Char(' ') if !repeat => self.press_focus(),
            Key::Escape if self.step != Step::End => self.back(),
            _ => return false,
        }
        true
    }

    pub fn key_up(&mut self) -> bool {
        self.keys_up()
    }

    fn moment_key(&mut self, key: Key, mods: Mods, repeat: bool) -> bool {
        match self.step {
            Step::Name if key == Key::Enter && self.typing() => {
                self.name_done();
                true
            }
            Step::Light => self.sun_key(key),
            Step::Move => self.move_key(key),
            Step::Apps if key == Key::Enter && self.focus.is_none() => {
                self.go(Step::Ready, false);
                true
            }
            Step::Ads => self.wipe_key(key),
            Step::Errand => self.errand_key(key),
            Step::Command => self.command_key(key, mods),
            Step::Keys => self.trying_key(key, mods, repeat),
            Step::End => self.end_key(key),
            _ => false,
        }
    }

    fn tab(&mut self, back: bool) {
        self.by_keys = true;
        let stops: Vec<Act> = self
            .kept
            .borrow()
            .hits
            .iter()
            .filter(|hit| hit.stop)
            .map(|hit| hit.act.clone())
            .collect();
        if stops.is_empty() {
            return;
        }
        let at = self
            .focus
            .as_ref()
            .and_then(|focus| stops.iter().position(|act| act == focus));
        let next = match (at, back) {
            (Some(at), false) => (at + 1) % stops.len(),
            (Some(at), true) => (at + stops.len() - 1) % stops.len(),
            (None, false) => 0,
            (None, true) => stops.len() - 1,
        };
        self.focus = Some(stops[next].clone());
    }

    /// The keyboard presses in the middle.
    fn press_focus(&mut self) {
        let hit = {
            let kept = self.kept.borrow();
            let focus = self.focus.clone();
            kept.hits.iter().find(|hit| Some(&hit.act) == focus.as_ref()).cloned()
        };
        let Some(hit) = hit else {
            return;
        };
        self.by_keys = true;
        if let Some(id) = hit.piece {
            self.press_glass(id, hit.area.center_x(), hit.area.center_y());
            self.release_glass();
        }
        self.act(hit.act, false);
    }

    pub(super) fn hot(&self, act: &Act) -> bool {
        self.hover.as_ref() == Some(act) || (self.by_keys && self.focus.as_ref() == Some(act))
    }

    pub(super) fn focus_on(&mut self, act: Act) {
        self.focus = Some(act);
    }
}

#[cfg(test)]
mod tests {
    use super::super::facts::{Agent, Profile, Sidebar, Site, Source, Thing};
    use super::*;

    fn facts(right: bool) -> Facts {
        let site = |name: &str| Site {
            mark: "github".into(),
            name: name.into(),
        };
        Facts {
            hour: 10,
            sources: vec![Source {
                key: "chrome".into(),
                mark: "chrome".into(),
                name: "Chrome".into(),
                profiles: vec![Profile {
                    id: "Default".into(),
                    name: "Default".into(),
                    brings: vec![Thing::Bookmarks, Thing::History],
                }],
            }],
            agents: vec![Agent {
                id: "claude".into(),
                name: "Claude".into(),
                accent: [0.8, 0.5, 0.3],
                here: true,
                get: "get it".into(),
            }],
            sites: ["One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"]
                .map(site)
                .into(),
            engines: vec!["First".into(), "Second".into()],
            sidebar: Sidebar {
                right,
                wide: 229.0,
                ..Sidebar::default()
            },
            ..Facts::default()
        }
    }

    fn at(step: Step, right: bool) -> Play {
        let mut play = Play::new(facts(right), Answers::default(), 1280.0, 820.0, step);
        run(&mut play, 6.0);
        play
    }

    /// Lets `secs` pass, a frame at a time. In how many of them something moved.
    fn run(play: &mut Play, secs: f32) -> usize {
        let frames = 0..(secs * 60.0) as usize;
        frames.filter(|_| play.advance(1.0 / 60.0)).count()
    }

    /// What can be pressed is known once it's drawn.
    fn draw(play: &mut Play) {
        let mut surface = skia_safe::surfaces::raster_n32_premul((1280, 820)).expect("a canvas");
        play.quality = 0.1;
        play.paint(surface.canvas(), None);
    }

    fn enter(play: &mut Play) {
        draw(play);
        play.key(Key::Enter, Mods::default(), false);
        play.key_up();
    }

    fn write(play: &mut Play, text: &str) {
        for letter in text.chars() {
            play.key(Key::Char(letter), Mods::default(), false);
            play.key_up();
        }
    }

    #[test]
    fn no_letter_is_lost_to_whoever_types_before_the_field_is_there() {
        let mut play = at(Step::Hello, true);
        enter(&mut play);
        write(&mut play, "Sam");
        assert_eq!(play.name.text, "Sam");

        let mut play = at(Step::Command, true);
        let ctrl = Mods {
            ctrl: true,
            ..Mods::default()
        };
        play.key(Key::Char('k'), ctrl, false);
        write(&mut play, "tabs");
        assert_eq!(play.commanding.find.text, "tabs");

        let mut play = Play::new(facts(true), Answers::default(), 1280.0, 820.0, Step::End);
        write(&mut play, "example.org");
        assert_eq!(play.ending.address.text, "example.org");
    }

    #[test]
    fn every_moment_comes_to_rest() {
        for step in Step::ALL {
            let mut play = Play::new(facts(true), Answers::default(), 1280.0, 820.0, step);
            run(&mut play, 9.0);
            // Whoever is there blinks now and then.
            let moved = run(&mut play, 4.0);
            assert!(moved < 4, "{step:?} still moves, in {moved} frames");
        }
    }

    #[test]
    fn enter_leads_through_the_setup_and_the_browser_hears_of_it() {
        let mut play = at(Step::Hello, false);
        enter(&mut play);
        run(&mut play, 3.0);
        assert_eq!(play.step_now(), Step::Name);
        assert!(play.paste("Studio"));
        enter(&mut play);
        run(&mut play, 3.0);
        assert_eq!(play.step_now(), Step::Light);
        enter(&mut play);
        run(&mut play, 4.0);
        assert_eq!(play.step_now(), Step::Move);
        let orders = play.take_orders();
        assert!(orders.contains(&Order::Name("Studio".into())), "{orders:?}");
        assert!(
            orders
                .iter()
                .any(|order| matches!(order, Order::Light { hung: true, .. })),
            "{orders:?}"
        );
    }

    #[test]
    fn whoever_skips_gets_what_was_shown_and_only_once() {
        let mut play = at(Step::Hello, false);
        play.take_orders();
        play.act(Act::Start, true);
        run(&mut play, 5.0);
        let orders = play.take_orders();
        assert!(orders.contains(&Order::Name("Home".into())), "{orders:?}");
        let light = Order::Light {
            light: 0,
            dark: false,
            hung: false,
        };
        assert!(orders.contains(&light), "{orders:?}");
        assert!(orders.contains(&Order::Reveal), "{orders:?}");

        // In a browser that's in use already, nothing changes unasked.
        let own = Answers {
            used: true,
            ..Answers::default()
        };
        let mut play = Play::new(facts(false), own, 1280.0, 820.0, Step::Ready);
        run(&mut play, 4.0);
        play.act(Act::Start, true);
        run(&mut play, 5.0);
        let told = |order: &Order| matches!(order, Order::Name(_) | Order::Light { .. });
        assert!(!play.take_orders().iter().any(told));
    }

    #[test]
    fn a_sidebar_on_the_right_turns_the_stage_round() {
        for (right, step) in [Step::Move, Step::Apps, Step::Ready]
            .into_iter()
            .flat_map(|step| [(false, step), (true, step)])
        {
            let holds = if right { 1280.0 - 60.0 } else { 60.0 };
            let play = at(step, right);
            let window = play.window.as_ref().expect("the sidebar is there");
            assert!(window.win.now().holds(holds, 400.0), "right: {right}");
            let sidebar = window.win.now();
            for float in &play.floats {
                let at = float.piece.now();
                let apart = (at.x - sidebar.x).abs() > (at.w + sidebar.w) / 2.0;
                assert!(apart, "{:?} is over the sidebar, right: {right}", float.id);
            }
            let mut small = Play::new(facts(right), Answers::default(), 1000.0, 604.0, step);
            run(&mut small, 6.0);
            let ways = small.float(Id::Ways).expect("a way out").piece.now();
            let (title, middle, top) = &small.said_words(&small.said[0])[0];
            let (long, _) = small.kept.borrow_mut().measure(title);
            let apart = (middle - ways.x).abs() > (long + ways.w) / 2.0 || *top > ways.bottom();
            assert!(apart, "{step:?}, right: {right}: the title runs into the ways out");
            // What there is stands about the middle of the rest.
            let floats = play.floats.iter().filter(|float| float.id != Id::Ways);
            let drop = play.drop_there.then_some(&play.drop);
            let (sum, count) = floats
                .map(|float| &float.piece)
                .chain(drop)
                .fold((0.0, 0.0), |(sum, count), piece| (sum + piece.now().x, count + 1.0));
            let free = if right { 1280.0 - 253.0 } else { 1280.0 + 253.0 } / 2.0;
            if step != Step::Apps {
                assert!(
                    (sum / count - free).abs() < 90.0,
                    "{step:?}, right: {right}: {} for {free}",
                    sum / count
                );
            }
        }
        let play = at(Step::Light, true);
        let (x, y) = play.to_sky(300.0, 200.0);
        let (back_x, back_y) = play.to_stage(x, y);
        assert!((back_x - 300.0).abs() < 0.01 && (back_y - 200.0).abs() < 0.01);
    }

    #[test]
    fn a_site_thrown_at_the_sidebar_is_caught_on_either_side() {
        for right in [false, true] {
            let mut play = at(Step::Apps, right);
            play.take_orders();
            draw(&mut play);
            let at = play.piece(Id::Site(0)).expect("it floats").now();
            play.pointer_down(at.x, at.y);
            let edge = if right { 1280.0 - 100.0 } else { 100.0 };
            for step in 1..=20 {
                play.pointer_moved(at.x + (edge - at.x) * step as f32 / 20.0, at.y);
                play.advance(1.0 / 60.0);
            }
            play.pointer_up(edge, at.y);
            run(&mut play, 1.0);
            let orders = play.take_orders();
            assert!(orders.contains(&Order::Sites(vec![0])), "right: {right}, {orders:?}");
        }
    }

    #[test]
    fn enter_goes_on_once_the_agent_has_answered() {
        let mut play = at(Step::Errand, true);
        enter(&mut play);
        run(&mut play, 6.0);
        assert_eq!(play.step_now(), Step::Errand);
        enter(&mut play);
        run(&mut play, 2.0);
        assert_eq!(play.step_now(), Step::Command);
    }

    #[test]
    fn what_is_done_is_heard_and_nothing_else() {
        let mut play = at(Step::Hello, false);
        draw(&mut play);
        while play.wakes_in() != play.next_due() {
            play.may_rehearse();
            draw(&mut play);
        }
        run(&mut play, 20.0);
        assert_eq!(play.take_cues(), [], "nothing was done yet");
        enter(&mut play);
        run(&mut play, 3.0);
        assert_eq!(play.take_cues(), [Cue::Start]);
        write(&mut play, "Sam");
        enter(&mut play);
        run(&mut play, 3.0);
        let on = |to| Cue::Step { to, back: false };
        assert_eq!(play.take_cues(), [on(Step::Light)]);
        play.key(Key::Escape, Mods::default(), false);
        let back = Cue::Step {
            to: Step::Name,
            back: true,
        };
        assert_eq!(play.take_cues(), [back]);

        // Coming back to where it was left isn't something that was done.
        for step in Step::ALL {
            assert_eq!(at(step, true).take_cues(), [], "{step:?}");
        }

        let mut play = at(Step::Apps, false);
        play.act(Act::Site(3), true);
        play.act(Act::Site(1), true);
        run(&mut play, 1.0);
        play.act(Act::LetGo(3), true);
        assert_eq!(play.take_cues(), [Cue::Into(1), Cue::Into(2), Cue::Out(2)]);
        play.act(Act::Start, true);
        run(&mut play, 12.0);
        assert_eq!(play.take_cues(), [Cue::Finish]);
    }

    #[test]
    fn the_sound_goes_off_from_its_button_and_the_name_goes_on() {
        let mut play = at(Step::Name, false);
        draw(&mut play);
        let button = |play: &Play| {
            let kept = play.kept.borrow();
            let hit = kept.hits.iter().find(|hit| hit.act == Act::Sound).expect("a button");
            (hit.area.center_x(), hit.area.center_y(), hit.role)
        };
        let (x, y, role) = button(&play);
        assert_eq!(role, Role::Toggle(true));
        play.pointer_down(x, y);
        play.pointer_up(x, y);
        assert!(play.is_muted() && play.typing());
        draw(&mut play);
        assert_eq!(button(&play).2, Role::Toggle(false));
        enter(&mut play);
        run(&mut play, 3.0);
        assert_eq!((play.step_now(), play.take_cues()), (Step::Light, Vec::new()));
        play.act(Act::Sound, true);
        assert_eq!(play.take_cues(), [Cue::Choose(true)]);
    }

    #[test]
    fn nothing_moves_for_people_who_asked_for_that() {
        for step in Step::ALL {
            let still = Facts {
                still: true,
                ..facts(true)
            };
            let mut play = Play::new(still, Answers::default(), 1280.0, 820.0, step);
            run(&mut play, 0.5);
            let moved = run(&mut play, 8.0);
            assert!(moved < 4, "{step:?} moves, in {moved} frames");
        }
    }
}
