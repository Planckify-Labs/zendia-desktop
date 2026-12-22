/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What happens on the tile: which moment it is, what is written, and what a press, a key or some news leads to.
//!
//! Nothing here knows of windows or of Windows. [`Play::advance`] moves it on by so many seconds, and
//! [`Play::take_orders`] says what is asked for since.

use crate::facts::{Doing, Facts, Failure, Looks, News, Order, Task, Trouble, room};
use crate::pages::{Item, Page};
use crate::scene::{BOWL, Landing, Pose, Shown, Springs, pose};
use std::cell::RefCell;
use std::cmp::Ordering;
use zendia::ui::onboarding::stage::motion::{Curve, Fade, Feel, Follow, PRESS, RELEASE, Spring};
use zendia::ui::onboarding::stage::pen::Kept;

/// How long the icon rests before Zendia opens, at the least.
const REST: f32 = 1.5;
/// Between the disc's touching the ground and the icon.
const FILLED: f32 = 0.26;
/// From setting off for the window to Zendia's own showing under it, and then to leaving.
const REVEAL: f32 = 0.55;
const LEAVE: f32 = 0.7;
const LEAVING: f32 = 0.35;
const WORDS: f32 = 0.32;
const DRAWER: f32 = 0.2;
/// A move this small is still a press.
const SLIP: f32 = 5.0;
/// How far out the disc has to be for letting go to mean stop.
const OUT: f32 = 110.0;

const ON: Feel = Feel(0.52, 0.16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Ready,
    /// An older Zendia is here.
    Update,
    /// This very Zendia is here.
    Repair,
    /// A newer Zendia is here.
    Newer,
    /// It doesn't fit.
    Space,
    Installing,
    Stopping,
    /// It is there: the logo as in the icon.
    Settled,
    /// On its way to being Zendia's window.
    Open,
    Failed,
    Remove,
    Removing,
    Removed,
}

/// What can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Act {
    Disc,
    Options,
    Folder,
    DesktopIcon,
    Licence,
    Elsewhere,
    KeepData,
    Copy,
    Done,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Button,
    /// It opens and closes something.
    Opener(bool),
    Toggle(bool),
    Link,
}

/// Somewhere that answers the pointer and the keyboard, in px from the tile's middle.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub act: Act,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    pub label: String,
    pub role: Role,
}

impl Hit {
    fn holds(&self, x: f32, y: f32) -> bool {
        if self.act == Act::Disc {
            let (dx, dy) = (x - self.left - self.width / 2.0, y - self.top - self.height / 2.0);
            return dx.hypot(dy) <= self.radius;
        }
        (self.left..=self.left + self.width).contains(&x) && (self.top..=self.top + self.height).contains(&y)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Enter,
    Space,
    Escape,
    Tab { back: bool },
}

/// What the taskbar shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Taskbar {
    Nothing,
    Share(f32),
    Trouble(f32),
}

/// The disc in somebody's hand.
#[derive(Clone, Copy, Debug)]
struct Carry {
    from: (f32, f32),
    start: (f32, f32),
    far: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Due {
    Settle,
    Rested,
    Reveal,
    Leave,
    Gone,
    Uncopy,
}

pub struct Play {
    facts: Facts,
    looks: Looks,
    /// What Windows calls itself, for the details of a failure.
    system: String,
    moment: Moment,
    failure: Option<Failure>,
    options: bool,
    desktop_icon: bool,
    keep_data: bool,
    copied: bool,
    doing: Doing,
    /// How far it is, and how far it shows.
    done: f32,
    shown: Follow,
    installed: bool,
    rested: bool,
    opened: Option<bool>,
    asked_to_grow: Option<bool>,
    landing: Option<Landing>,

    springs: Springs,
    pub(crate) light: Spring,
    pub(crate) swell: Spring,
    pub(crate) touch: (f32, f32),
    /// What is written, and what was.
    pub(crate) page: Page,
    pub(crate) coming: Fade,
    pub(crate) leaving: Option<(Page, Fade)>,
    pub(crate) drawer: Fade,
    /// The whole stage, at the very end.
    pub(crate) whole: Fade,

    time: f32,
    due: Vec<(f32, Due)>,
    orders: Vec<Order>,
    pointer: Option<(f32, f32)>,
    pub(crate) pressed: Option<Act>,
    pub(crate) focus: Option<Act>,
    pub(crate) by_keys: bool,
    carry: Option<Carry>,
    pub(crate) hits: RefCell<Vec<Hit>>,
    pub(crate) kept: RefCell<Kept>,
}

impl Play {
    pub fn new(facts: Facts, looks: Looks, system: String) -> Self {
        let mut play = Self {
            desktop_icon: facts.desktop_icon,
            facts,
            looks,
            system,
            moment: Moment::Ready,
            failure: None,
            options: false,
            keep_data: true,
            copied: false,
            doing: Doing::Unpacking,
            done: 0.0,
            shown: Follow::default(),
            installed: false,
            rested: false,
            opened: None,
            asked_to_grow: None,
            landing: None,
            springs: Springs::at(Pose::default()),
            light: Spring::new(0.0, Feel(0.2, 0.0), 1.0),
            swell: Spring::new(0.0, PRESS, 100.0),
            touch: (0.0, 0.0),
            page: Page::default(),
            coming: Fade::at(1.0),
            leaving: None,
            drawer: Fade::at(0.0),
            whole: Fade::at(1.0),
            time: 0.0,
            due: Vec::new(),
            orders: Vec::new(),
            pointer: None,
            pressed: None,
            focus: None,
            by_keys: false,
            carry: None,
            hits: RefCell::default(),
            kept: RefCell::default(),
        };
        play.kept.borrow_mut().still = looks.still;
        play.moment = play.first_moment();
        play.page = play.write_page();
        play.springs = Springs::at(play.pose());
        play
    }

    /// Where it stands before anything is asked of it.
    fn first_moment(&mut self) -> Moment {
        if self.facts.task == Task::Remove {
            return Moment::Remove;
        }
        if self.facts.damaged {
            self.failure = Some(Failure {
                trouble: Trouble::Damaged,
                code: 0,
                said: Vec::new(),
            });
            return Moment::Failed;
        }
        let against = self.facts.against_installed();
        if against == Some(Ordering::Less) {
            return Moment::Newer;
        }
        if !self.facts.fits() {
            return Moment::Space;
        }
        match against {
            Some(Ordering::Equal) => Moment::Repair,
            Some(_) => Moment::Update,
            None => Moment::Ready,
        }
    }

    /* What it is */

    pub fn moment(&self) -> Moment {
        self.moment
    }

    pub fn looks(&self) -> Looks {
        self.looks
    }

    pub fn now(&self) -> Pose {
        self.springs.now()
    }

    /// Whether the disc can be pressed.
    pub fn disc_acts(&self) -> bool {
        matches!(
            self.moment,
            Moment::Ready | Moment::Update | Moment::Repair | Moment::Newer | Moment::Failed | Moment::Remove
        )
    }

    pub fn disc_carries(&self) -> bool {
        self.disc_acts() || self.moment == Moment::Installing
    }

    /// What the disc is called to people who don't see it.
    pub fn disc_name(&self) -> &str {
        match self.moment {
            Moment::Installing => "Stop installing",
            _ => self.page.disc.as_deref().unwrap_or("Zendia"),
        }
    }

    pub fn closable(&self) -> bool {
        !matches!(
            self.moment,
            Moment::Settled | Moment::Open | Moment::Stopping | Moment::Removing | Moment::Removed
        )
    }

    pub fn close_name(&self) -> &'static str {
        if self.moment == Moment::Installing {
            "Stop installing"
        } else {
            "Close"
        }
    }

    pub fn carrying(&self) -> bool {
        self.carry.is_some_and(|carry| carry.far)
    }

    pub fn taskbar(&self) -> Taskbar {
        match self.moment {
            Moment::Installing | Moment::Removing => Taskbar::Share(self.shown.v),
            Moment::Failed if self.done > 0.0 => Taskbar::Trouble(self.shown.v.max(0.05)),
            _ => Taskbar::Nothing,
        }
    }

    /// What a screen reader says when the moment changes.
    pub fn says(&self) -> String {
        match self.moment {
            Moment::Settled | Moment::Open => "Zendia is ready, and opens now".into(),
            Moment::Installing | Moment::Removing => {
                // Every quarter, or it would never be quiet.
                let quarter = (self.shown.v * 4.0).floor() * 25.0;
                format!("{}, {quarter}%", self.doing.said())
            }
            _ => self.page.said(),
        }
    }

    /// The tallest the tile gets, for a window that holds it.
    pub fn tallest(&self) -> f32 {
        let page = self.page_of(Moment::Ready);
        let words = page.height(&mut self.kept.borrow_mut(), true);
        pose(Shown::Ready, words).h.max(self.springs.now().h)
    }

    fn page_of(&self, moment: Moment) -> Page {
        let facts = &self.facts;
        let version = &facts.version;
        let closes = |have: &crate::facts::Have| have.running;
        let running = facts.have.as_ref().is_some_and(closes);
        match moment {
            Moment::Ready => Page::new(vec![
                Item::name("Zendia"),
                Item::pill(
                    14.0,
                    Act::Options,
                    format!("{} on {}", room(facts.size), facts.place.said()),
                )
                .opens(self.options),
                Item::tiles(
                    10.0,
                    [
                        (
                            Act::Folder,
                            "folder",
                            None,
                            facts.place.title(),
                            format!("{} free", room(facts.place.free)),
                        ),
                        (
                            Act::DesktopIcon,
                            "device-desktop",
                            Some(self.desktop_icon),
                            "Desktop icon".into(),
                            if self.desktop_icon { "On" } else { "Off" }.into(),
                        ),
                    ],
                ),
                Item::link(12.0, Act::Licence, "Free software, under the BSD licence"),
            ])
            .disc("Install"),
            Moment::Update => {
                let old = facts.have.as_ref().map_or("", |have| have.version.as_str());
                let text = if running {
                    format!("You have {old}, and it’s open. It closes for a moment, then your tabs come back.")
                } else {
                    format!("You have {old}. Everything in it stays as it is.")
                };
                Page::new(vec![Item::title(format!("Zendia {version}")), Item::text(text)])
                    .disc("Update")
                    .raised()
            }
            Moment::Repair => {
                let text = if running {
                    "Installing it again repairs it. It closes for a moment, then your tabs come back."
                } else {
                    "Installing it again repairs it. Everything in it stays as it is."
                };
                Page::new(vec![Item::title("You have this one already"), Item::text(text)])
                    .disc("Repair")
                    .raised()
            }
            Moment::Newer => {
                let have = facts.have.as_ref().map_or("", |have| have.version.as_str());
                Page::new(vec![
                    Item::title("You have a newer one"),
                    Item::text(format!("Zendia {have} is on this PC. This is {version}.")),
                ])
                .disc("Open")
                .raised()
            }
            Moment::Space => {
                let place = &facts.place;
                let row = match &facts.elsewhere {
                    Some(place) => Item::row(
                        Act::Elsewhere,
                        "storage",
                        None,
                        format!("Put it on {}", place.drive()),
                        format!("{} free", room(place.free)),
                    ),
                    None => Item::row(
                        Act::Elsewhere,
                        "reload",
                        None,
                        "Look again",
                        "Once you’ve made some room",
                    ),
                };
                Page::new(vec![
                    Item::title(format!("It doesn’t fit on {}", place.drive())),
                    Item::text(format!(
                        "Zendia needs {}. There are {} left.",
                        room(facts.needs),
                        room(place.free)
                    )),
                    row,
                ])
                .disc(room(facts.needs))
            }
            Moment::Installing => Page::new(vec![
                Item::percent(self.shown_percent()),
                Item::doing(self.doing.said()),
                Item::small(10.0, "Lift it out to stop"),
            ]),
            Moment::Stopping => Page::new(vec![
                Item::title("Stopping"),
                Item::text("Putting everything back the way it was."),
            ]),
            Moment::Settled | Moment::Open => Page::default(),
            Moment::Failed => {
                let Some(failure) = &self.failure else {
                    return Page::default();
                };
                let mut items = vec![Item::title(failure.title()), Item::text(failure.text())];
                if failure.trouble != Trouble::Damaged {
                    let label = if self.copied { "Copied" } else { "Copy details" };
                    items.push(Item::pill(14.0, Act::Copy, label));
                }
                Page::new(items).disc(failure.way_on())
            }
            Moment::Remove => {
                let frees = format!("This frees {}.", room(facts.size));
                Page::new(vec![
                    Item::title("Take Zendia off this PC"),
                    Item::text(if running {
                        format!("{frees} Zendia is open, and closes first.")
                    } else {
                        frees
                    }),
                    Item::row(
                        Act::KeepData,
                        "bookmark",
                        Some(self.keep_data),
                        "Bookmarks, passwords, history",
                        if self.keep_data {
                            "Kept, in case you come back"
                        } else {
                            "Deleted too"
                        },
                    ),
                ])
                .disc("Remove")
                .raised()
            }
            Moment::Removing => Page::new(vec![
                Item::percent(self.shown_percent()),
                Item::doing(self.doing.said()),
            ]),
            Moment::Removed => Page::new(vec![
                Item::title("Zendia is off this PC"),
                Item::text(if self.keep_data {
                    "Your bookmarks, passwords and history are still here if you come back."
                } else {
                    "Your bookmarks, passwords and history went with it."
                }),
                Item::pill(16.0, Act::Done, "Close"),
            ]),
        }
    }

    fn shown_percent(&self) -> u32 {
        // 100 means that it is there, which only Windows can say.
        let most = if self.installed { 100.0 } else { 99.0 };
        (self.shown.v * 100.0 + 0.05).floor().clamp(0.0, most) as u32
    }

    fn write_page(&self) -> Page {
        self.page_of(self.moment)
    }

    fn shown_as(&self) -> Shown {
        match self.moment {
            Moment::Ready | Moment::Stopping => Shown::Ready,
            Moment::Update | Moment::Repair | Moment::Newer | Moment::Remove => Shown::Whole,
            Moment::Space => Shown::TooLarge,
            Moment::Installing => Shown::Filling(self.shown.v),
            Moment::Settled => Shown::Icon,
            Moment::Open => self.landing.map_or(Shown::Icon, Shown::Window),
            Moment::Failed => Shown::Off,
            Moment::Removing => Shown::Emptying(self.shown.v),
            Moment::Removed => Shown::Gone,
        }
    }

    fn pose(&self) -> Pose {
        let words = self.page.height(&mut self.kept.borrow_mut(), self.options);
        pose(self.shown_as(), words)
    }

    /* How it goes on */

    fn go(&mut self, moment: Moment) {
        let feel = match moment {
            Moment::Open => Feel(0.75, 0.06),
            Moment::Settled => Feel(0.72, 0.24),
            Moment::Installing => Feel(0.62, 0.3),
            _ => ON,
        };
        let same = self.moment == moment;
        self.moment = moment;
        if !same {
            self.options = false;
            self.drawer.go(0.0, 0.1, 0.0);
            self.copied = false;
            self.pressed = None;
            if self.focus.is_some_and(|focus| focus != Act::Disc || !self.disc_acts()) {
                self.focus = None;
            }
        }
        let page = self.write_page();
        let old = std::mem::replace(&mut self.page, page);
        if !same {
            if !old.is_empty() {
                self.leaving = Some((old, Fade::between(1.0, 0.0, 0.1, 0.0, Curve::Ease)));
            }
            self.coming = Fade::between(0.0, 1.0, WORDS * 0.65, WORDS * 0.35, Curve::Ease);
        }
        self.aim(feel);
    }

    /// What is written changed, but not the moment.
    fn rewrite(&mut self) {
        let page = self.write_page();
        if page != self.page {
            self.page = page;
            self.aim(ON);
        }
    }

    fn aim(&mut self, feel: Feel) {
        let pose = self.pose();
        self.springs.go(pose, feel, self.carrying());
        self.settle_if_still();
    }

    fn settle_if_still(&mut self) {
        if !self.looks.still {
            return;
        }
        self.springs.jump();
        self.light.jump(self.light.to);
        self.swell.jump(0.0);
        self.coming.finish();
        self.leaving = None;
        self.drawer.finish();
    }

    fn after(&mut self, secs: f32, due: Due) {
        self.due.push((self.time + secs, due));
    }

    /// When it has to be woken, if nothing else does before.
    pub fn wakes_in(&self) -> Option<f32> {
        self.due
            .iter()
            .map(|(at, _)| (at - self.time).max(0.0))
            .min_by(f32::total_cmp)
    }

    /// Moves on by `dt` seconds; false once everything rests.
    pub fn advance(&mut self, dt: f32) -> bool {
        self.time += dt;
        let time = self.time;
        let (now, later): (Vec<_>, Vec<_>) = self.due.drain(..).partition(|(at, _)| *at <= time);
        self.due = later;
        let mut moving = !now.is_empty();
        for (_, due) in now {
            self.fall_due(due);
        }

        if self.looks.still {
            self.shown.jump(self.shown.to);
        }
        let before = self.shown.v;
        moving |= self.shown.step(dt.min(0.1), 5.0);
        if self.shown.v != before || (self.looks.still && self.shown.v != self.done) {
            self.show_progress();
        }
        self.finish_when_filled();

        // A frame that came late mustn't skip a movement.
        let dt = dt.min(0.034);
        moving |= self.springs.step(dt);
        moving |= self.light.step(dt);
        moving |= self.swell.step(dt);
        moving |= self.coming.step(dt);
        moving |= self.drawer.step(dt);
        moving |= self.whole.step(dt);
        if let Some((_, fade)) = &mut self.leaving {
            if fade.step(dt) {
                moving = true;
            } else {
                self.leaving = None;
            }
        }
        moving | self.kept.borrow_mut().step(dt)
    }

    fn show_progress(&mut self) {
        if !matches!(self.moment, Moment::Installing | Moment::Removing) {
            return;
        }
        self.page = self.write_page();
        // What's in the hand stays in it.
        if !self.carrying() {
            let pose = self.pose();
            self.springs.aim(pose, false);
            if self.looks.still {
                self.springs.jump();
            }
        }
    }

    fn finish_when_filled(&mut self) {
        let waits = self.due.iter().any(|(_, due)| *due == Due::Settle);
        if self.installed && self.moment == Moment::Installing && self.shown.v > 0.995 && !self.carrying() && !waits {
            self.after(if self.looks.still { 0.0 } else { FILLED }, Due::Settle);
        }
    }

    fn fall_due(&mut self, due: Due) {
        match due {
            Due::Settle => {
                self.go(Moment::Settled);
                self.after(REST, Due::Rested);
            }
            Due::Rested => {
                self.rested = true;
                self.open_when_rested();
            }
            Due::Reveal => self.orders.push(Order::Reveal),
            Due::Leave => {
                self.whole.go(0.0, LEAVING, 0.0);
                self.after(LEAVING, Due::Gone);
            }
            Due::Gone => self.orders.push(Order::Close),
            Due::Uncopy => {
                self.copied = false;
                self.rewrite();
            }
        }
    }

    fn open_when_rested(&mut self) {
        if self.rested && self.moment == Moment::Settled && self.opened.is_some() {
            self.asked_to_grow = self.opened.take();
        }
    }

    /// Whether it is time to become Zendia's window, and whether that shows its first page. Asked once; then
    /// [`Self::land`].
    pub fn grows(&mut self) -> Option<bool> {
        self.asked_to_grow.take()
    }

    /// Goes to be Zendia's window. Without one it just leaves.
    pub fn land(&mut self, landing: Option<Landing>) {
        if self.moment != Moment::Settled {
            return;
        }
        let Some(landing) = landing else {
            self.after(0.0, Due::Reveal);
            self.after(0.1, Due::Leave);
            return;
        };
        self.landing = Some(landing);
        self.go(Moment::Open);
        self.after(REVEAL, Due::Reveal);
        self.after(LEAVE, Due::Leave);
    }

    pub fn take_orders(&mut self) -> Vec<Order> {
        std::mem::take(&mut self.orders)
    }

    /* What it hears */

    pub fn hear(&mut self, news: News) {
        match news {
            News::Learned(facts) => self.learn(facts),
            News::Progress { done, doing } => {
                if matches!(self.moment, Moment::Installing | Moment::Removing) {
                    // It never goes back, whatever Windows counts.
                    self.done = self.done.max(done.clamp(0.0, 0.99));
                    self.shown.to = self.done;
                    self.doing = doing;
                    self.show_progress();
                }
            }
            News::Installed => {
                if matches!(self.moment, Moment::Installing | Moment::Stopping) {
                    if self.moment == Moment::Stopping {
                        // It was there before it could be stopped.
                        self.go(Moment::Installing);
                    }
                    self.installed = true;
                    self.done = 1.0;
                    self.shown.to = 1.0;
                    self.orders.push(Order::Open);
                }
            }
            News::Stopped => {
                let back = self.first_moment();
                self.go(back);
            }
            News::Removed => {
                self.done = 1.0;
                self.go(Moment::Removed);
                self.focus = Some(Act::Done);
            }
            News::Failed(failure) => {
                if self.moment != Moment::Settled && self.moment != Moment::Open {
                    self.failure = Some(failure);
                    self.go(Moment::Failed);
                }
            }
            News::Opened { first_run } => {
                self.opened = Some(first_run);
                self.open_when_rested();
            }
            News::Due => {}
        }
    }

    fn learn(&mut self, facts: Facts) {
        self.facts = facts;
        let waits = matches!(
            self.moment,
            Moment::Ready | Moment::Update | Moment::Repair | Moment::Newer | Moment::Space
        );
        // Another folder was picked, or the same one again.
        if !waits && !self.is_locked_out() {
            return self.rewrite();
        }
        let moment = self.first_moment();
        if moment == self.moment {
            self.rewrite();
        } else {
            self.go(moment);
        }
    }

    /// The desktop's settings changed.
    pub fn look(&mut self, looks: Looks) -> bool {
        if looks == self.looks {
            return false;
        }
        self.looks = looks;
        self.kept.borrow_mut().still = looks.still;
        self.settle_if_still();
        true
    }

    /* What a press means */

    pub fn act(&mut self, act: Act) {
        match act {
            Act::Disc if self.moment == Moment::Installing => self.stop(),
            Act::Disc if self.disc_acts() => self.press_disc(),
            Act::Disc => {}
            Act::Options => {
                self.options = !self.options;
                self.drawer.go(if self.options { 1.0 } else { 0.0 }, DRAWER, 0.0);
                self.page = self.write_page();
                self.aim(ON);
            }
            Act::Folder => self.orders.push(Order::PickFolder),
            Act::DesktopIcon => {
                self.desktop_icon = !self.desktop_icon;
                self.rewrite();
            }
            Act::Licence => self.orders.push(Order::Licence),
            Act::Elsewhere => self.orders.push(match &self.facts.elsewhere {
                Some(place) => Order::PutIn(place.clone()),
                None => Order::Look,
            }),
            Act::KeepData => {
                self.keep_data = !self.keep_data;
                self.rewrite();
            }
            Act::Copy => {
                if let Some(failure) = &self.failure {
                    self.orders
                        .push(Order::Copy(failure.details(&self.facts, &self.system)));
                    self.copied = true;
                    self.rewrite();
                    self.due.retain(|(_, due)| *due != Due::Uncopy);
                    self.after(2.0, Due::Uncopy);
                }
            }
            Act::Done => self.orders.push(Order::Close),
            Act::Close => self.leave(),
        }
    }

    fn press_disc(&mut self) {
        let trouble = self.failure.as_ref().map(|failure| &failure.trouble);
        match self.moment {
            Moment::Newer => self.orders.push(Order::OpenInstalled),
            Moment::Failed if trouble == Some(&Trouble::Damaged) => self.orders.push(Order::Download),
            Moment::Failed if self.is_locked_out() => self.orders.push(Order::PickFolder),
            Moment::Failed | Moment::Ready | Moment::Update | Moment::Repair | Moment::Remove => {
                self.begin();
                self.orders.push(match self.facts.task {
                    Task::Install => Order::Install {
                        desktop_icon: self.desktop_icon,
                    },
                    Task::Remove => Order::Remove {
                        keep_data: self.keep_data,
                    },
                });
            }
            _ => {}
        }
    }

    /// Whether Windows wouldn't have it in the folder that was picked.
    fn is_locked_out(&self) -> bool {
        self.moment == Moment::Failed
            && self
                .failure
                .as_ref()
                .is_some_and(|failure| matches!(failure.trouble, Trouble::Locked { .. }))
    }

    fn begin(&mut self) {
        self.failure = None;
        self.done = 0.0;
        self.shown.jump(0.0);
        (self.installed, self.rested) = (false, false);
        let (doing, moment) = match self.facts.task {
            Task::Install => (Doing::Unpacking, Moment::Installing),
            Task::Remove => (Doing::Removing, Moment::Removing),
        };
        self.doing = doing;
        // The key that began it may still be held, and must not stop it again.
        self.focus = None;
        self.go(moment);
    }

    fn stop(&mut self) {
        if self.moment == Moment::Installing && !self.installed {
            self.orders.push(Order::Stop);
            self.go(Moment::Stopping);
        }
    }

    /// The window was asked to close.
    pub fn leave(&mut self) {
        match self.moment {
            Moment::Installing => self.stop(),
            _ if self.closable() || self.moment == Moment::Removed => self.orders.push(Order::Close),
            _ => {}
        }
    }

    /// Returns whether the key was for the stage.
    pub fn key(&mut self, key: Key) -> bool {
        match key {
            Key::Escape if self.options => {
                self.act(Act::Options);
                // What had the focus may have gone with them.
                self.focus = self.focus.map(|_| Act::Options);
            }
            Key::Escape => self.leave(),
            Key::Enter | Key::Space => {
                let act = match self.focus {
                    Some(act) => act,
                    None if self.disc_acts() => Act::Disc,
                    None => return false,
                };
                if self.hits.borrow().iter().any(|hit| hit.act == act) || act == Act::Disc {
                    self.act(act);
                }
            }
            Key::Tab { back } => {
                let acts: Vec<Act> = self.hits.borrow().iter().map(|hit| hit.act).collect();
                if acts.is_empty() {
                    return false;
                }
                let at = self.focus.and_then(|focus| acts.iter().position(|act| *act == focus));
                let next = match (at, back) {
                    (Some(at), false) => (at + 1) % acts.len(),
                    (Some(at), true) => (at + acts.len() - 1) % acts.len(),
                    (None, false) => 0,
                    (None, true) => acts.len() - 1,
                };
                self.focus = Some(acts[next]);
                self.by_keys = true;
            }
        }
        true
    }

    /* The hand */

    pub fn under(&self, x: f32, y: f32) -> Option<Act> {
        self.hits
            .borrow()
            .iter()
            .rev()
            .find(|hit| hit.holds(x, y))
            .map(|hit| hit.act)
    }

    pub fn hovered(&self) -> Option<Act> {
        if let Some(act) = self.pressed {
            return Some(act);
        }
        self.pointer.and_then(|(x, y)| self.under(x, y))
    }

    /// Whether the tile is there: a press on it that is on nothing else moves the window.
    pub fn on_tile(&self, x: f32, y: f32) -> bool {
        let pose = self.now();
        let (dx, dy) = ((x - pose.x).abs() - pose.w / 2.0, (y - pose.y).abs() - pose.h / 2.0);
        let (dx, dy) = (dx + pose.corner, dy + pose.corner);
        dx.max(dy) <= pose.corner && dx.max(0.0).hypot(dy.max(0.0)) <= pose.corner
    }

    /// Returns whether something took the press.
    pub fn pointer_down(&mut self, x: f32, y: f32) -> bool {
        self.pointer = Some((x, y));
        self.by_keys = false;
        let Some(act) = self.under(x, y) else {
            return false;
        };
        self.pressed = Some(act);
        self.focus = Some(act);
        if act == Act::Disc {
            let pose = self.springs.now();
            self.carry = Some(Carry {
                from: (x, y),
                start: (pose.aside_x, pose.aside_y),
                far: false,
            });
            self.touch = (x, y);
            self.light.feel(Feel(0.2, 0.0));
            (self.light.to, self.light.v) = (1.0, 1.0);
            self.swell.feel(PRESS);
            self.swell.to = if self.looks.still { 0.0 } else { 3.0 };
        }
        true
    }

    /// Returns whether anything changed.
    pub fn pointer_moved(&mut self, x: f32, y: f32) -> bool {
        let before = self.hovered();
        self.pointer = Some((x, y));
        if let Some(carry) = &mut self.carry {
            let by = (x - carry.from.0, y - carry.from.1);
            carry.far |= by.0.hypot(by.1) >= SLIP;
            self.touch = (x, y);
            if carry.far {
                let start = carry.start;
                self.springs.carry(start.0 + by.0, start.1 + by.1);
            }
            return true;
        }
        before != self.hovered()
    }

    pub fn pointer_gone(&mut self) -> bool {
        self.carry.is_none() && self.pointer.take().is_some()
    }

    pub fn pointer_up(&mut self, x: f32, y: f32) -> bool {
        self.pointer = Some((x, y));
        let Some(pressed) = self.pressed.take() else {
            return false;
        };
        let on_it = self.under(x, y) == Some(pressed);
        let Some(carry) = self.carry.take() else {
            if on_it {
                self.act(pressed);
            }
            return true;
        };
        self.light.feel(Feel(0.4, 0.0));
        self.light.to = 0.0;
        self.swell.feel(RELEASE);
        self.swell.to = 0.0;
        if !carry.far {
            if on_it && self.disc_acts() {
                self.act(Act::Disc);
            }
            return true;
        }
        let (dx, dy) = (carry.start.0 + x - carry.from.0, carry.start.1 + y - carry.from.1);
        let over = dx.abs() < BOWL * self.now().scale && dy > 30.0;
        let out = dx.hypot(dy) > OUT;
        self.aim(Feel(0.5, 0.2));
        match self.moment {
            Moment::Installing if out => self.stop(),
            Moment::Ready | Moment::Failed if over => self.act(Act::Disc),
            _ => {}
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{Have, Place};

    const GB: u64 = 1 << 30;

    fn facts() -> Facts {
        Facts {
            task: Task::Install,
            version: "0.2.0".into(),
            size: 750 << 20,
            needs: 900 << 20,
            have: None,
            place: Place {
                folder: r"C:\Users\Ann\AppData\Local\Programs\Zendia".into(),
                free: 214 * GB,
            },
            elsewhere: None,
            desktop_icon: true,
            damaged: false,
        }
    }

    fn have(version: &str) -> Facts {
        Facts {
            have: Some(Have {
                version: version.into(),
                running: true,
            }),
            ..facts()
        }
    }

    fn play(facts: Facts) -> Play {
        Play::new(facts, Looks::default(), "Windows".into())
    }

    /// Lets `secs` pass, as the window does. The hits come from drawing, which these tests don't.
    fn pass(play: &mut Play, secs: f32) -> Vec<Order> {
        let mut orders = play.take_orders();
        for _ in 0..(secs * 60.0) as usize {
            play.advance(1.0 / 60.0);
            orders.extend(play.take_orders());
        }
        orders
    }

    #[test]
    fn what_is_here_decides_where_it_begins() {
        assert_eq!(play(facts()).moment(), Moment::Ready);
        assert_eq!(play(have("0.1.1")).moment(), Moment::Update);
        assert_eq!(play(have("0.2.0")).moment(), Moment::Repair);
        assert_eq!(play(have("0.3.0")).moment(), Moment::Newer);
        let full = |facts: Facts| Facts {
            needs: 300 * GB,
            ..facts
        };
        assert_eq!(play(full(facts())).moment(), Moment::Space);
        // Nothing gets installed over a newer one, so its room doesn't matter.
        assert_eq!(play(full(have("0.3.0"))).moment(), Moment::Newer);
        let damaged = Facts {
            damaged: true,
            ..facts()
        };
        assert_eq!(play(damaged).moment(), Moment::Failed);
    }

    #[test]
    fn one_press_installs_and_zendia_opens_by_itself() {
        let mut play = play(facts());
        assert!(play.key(Key::Enter));
        assert_eq!(play.moment(), Moment::Installing);
        assert_eq!(pass(&mut play, 0.5), [Order::Install { desktop_icon: true }]);
        for tenth in 0..10 {
            play.hear(News::Progress {
                done: tenth as f32 / 9.0,
                doing: Doing::Copying,
            });
            pass(&mut play, 0.1);
        }
        assert_eq!(play.moment(), Moment::Installing);
        play.hear(News::Installed);
        assert_eq!(pass(&mut play, 1.5), [Order::Open]);
        assert_eq!(play.moment(), Moment::Settled);
        // It waits for Zendia to have drawn itself.
        assert_eq!(pass(&mut play, 3.0), []);
        assert_eq!(play.grows(), None);
        play.hear(News::Opened { first_run: true });
        assert_eq!(play.grows(), Some(true));
        assert_eq!(play.grows(), None);
        play.land(Some(Landing {
            x: 0.0,
            y: 0.0,
            w: 1280.0,
            h: 860.0,
            sun_and_drop: None,
        }));
        assert_eq!(play.moment(), Moment::Open);
        assert_eq!(pass(&mut play, 2.0), [Order::Reveal, Order::Close]);
    }

    #[test]
    fn a_quick_zendia_still_lets_the_icon_rest() {
        let mut play = play(facts());
        play.act(Act::Disc);
        play.hear(News::Installed);
        play.hear(News::Opened { first_run: false });
        pass(&mut play, 1.2);
        assert_eq!(play.grows(), None);
        pass(&mut play, 3.0);
        assert_eq!(play.grows(), Some(false));
        play.land(None);
        assert_eq!(pass(&mut play, 1.0), [Order::Reveal, Order::Close]);
    }

    #[test]
    fn the_number_never_goes_back_and_a_hundred_means_there() {
        let mut play = play(facts());
        play.act(Act::Disc);
        let tell = |play: &mut Play, done| {
            play.hear(News::Progress {
                done,
                doing: Doing::Copying,
            });
        };
        tell(&mut play, 1.0);
        pass(&mut play, 3.0);
        assert_eq!(play.shown_percent(), 99);
        tell(&mut play, 0.2);
        pass(&mut play, 1.0);
        assert_eq!(play.shown_percent(), 99);
        play.hear(News::Installed);
        assert_eq!(play.shown_percent(), 99);
        play.shown.jump(1.0);
        assert_eq!(play.shown_percent(), 100);
    }

    #[test]
    fn stopping_puts_it_back_unless_it_comes_too_late() {
        let mut stopped = play(facts());
        stopped.act(Act::Disc);
        stopped.key(Key::Escape);
        assert_eq!(stopped.moment(), Moment::Stopping);
        assert!(stopped.take_orders().contains(&Order::Stop));
        // While it goes back there is nothing to close.
        stopped.key(Key::Escape);
        assert_eq!(stopped.take_orders(), []);
        stopped.hear(News::Stopped);
        assert_eq!(stopped.moment(), Moment::Ready);

        let mut late = play(facts());
        late.act(Act::Disc);
        late.act(Act::Close);
        late.hear(News::Installed);
        pass(&mut late, 3.0);
        assert_eq!(late.moment(), Moment::Settled);
    }

    #[test]
    fn escape_closes_the_options_first() {
        let mut play = play(facts());
        play.act(Act::Options);
        assert!(play.options);
        play.key(Key::Escape);
        assert!(!play.options);
        assert_eq!(play.take_orders(), []);
        play.key(Key::Escape);
        assert_eq!(play.take_orders(), [Order::Close]);
    }

    #[test]
    fn what_was_chosen_goes_with_the_order() {
        let mut install = play(facts());
        install.act(Act::DesktopIcon);
        install.act(Act::Disc);
        assert_eq!(install.take_orders(), [Order::Install { desktop_icon: false }]);

        let mut remove = play(Facts {
            task: Task::Remove,
            ..have("0.2.0")
        });
        assert_eq!(remove.moment(), Moment::Remove);
        remove.act(Act::KeepData);
        remove.act(Act::Disc);
        assert_eq!(remove.take_orders(), [Order::Remove { keep_data: false }]);
        remove.hear(News::Removed);
        assert_eq!(remove.moment(), Moment::Removed);
        remove.key(Key::Escape);
        assert_eq!(remove.take_orders(), [Order::Close]);
    }

    #[test]
    fn a_failure_can_be_copied_and_tried_again() {
        let mut play = play(facts());
        play.act(Act::Disc);
        play.take_orders();
        play.hear(News::Failed(Failure {
            trouble: Trouble::InUse {
                app: None,
                file: Some("zendia.exe".into()),
            },
            code: 1603,
            said: vec!["Error 1306".into()],
        }));
        assert_eq!(play.moment(), Moment::Failed);
        play.act(Act::Copy);
        let orders = play.take_orders();
        let [Order::Copy(details)] = orders.as_slice() else {
            panic!("{orders:?}");
        };
        assert!(details.contains("1603") && details.contains("Error 1306") && details.contains("Windows"));
        play.act(Act::Disc);
        assert_eq!(play.moment(), Moment::Installing);
    }

    #[test]
    fn a_held_key_does_not_stop_what_it_began() {
        let mut play = play(facts());
        play.focus = Some(Act::Disc);
        play.key(Key::Enter);
        play.key(Key::Enter);
        assert_eq!(play.moment(), Moment::Installing);
    }

    #[test]
    fn a_locked_folder_asks_for_another() {
        let mut play = play(facts());
        play.act(Act::Disc);
        play.take_orders();
        play.hear(News::Failed(Failure {
            trouble: Trouble::Locked {
                folder: r"C:\Program Files\Zendia".into(),
            },
            code: 1603,
            said: Vec::new(),
        }));
        play.act(Act::Disc);
        assert_eq!(play.take_orders(), [Order::PickFolder]);
        assert_eq!(play.moment(), Moment::Failed);
        play.hear(News::Learned(facts()));
        assert_eq!(play.moment(), Moment::Ready);
    }

    #[test]
    fn it_moves_on_once_there_is_room() {
        let mut play = play(Facts {
            needs: 300 * GB,
            ..facts()
        });
        play.act(Act::Elsewhere);
        assert_eq!(play.take_orders(), [Order::Look]);
        play.hear(News::Learned(facts()));
        assert_eq!(play.moment(), Moment::Ready);
    }

    #[test]
    fn with_less_motion_everything_is_where_it_goes() {
        let still = Looks {
            still: true,
            ..Looks::default()
        };
        let mut play = Play::new(facts(), still, String::new());
        play.act(Act::Options);
        assert!(play.springs.resting());
        play.act(Act::Disc);
        assert!(play.springs.resting() && !play.coming.moving());
    }

    #[test]
    fn it_rests_when_nothing_happens() {
        let mut play = play(facts());
        assert!(!play.advance(1.0 / 60.0));
        assert_eq!(play.wakes_in(), None);
    }
}
