/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Puts the stage ([`super::stage`]) in a window: draws it, moves it, and brings it the pointer, the keyboard and
//! what's read out to people who don't see it.
//!
//! One task a window moves everything, once a frame for as long as something moves. At rest it asks for no frames, and
//! wakes for a press, for news from the browser, or when something is due.

use super::sounds::Sounds;
use super::stage::facts::{Answers, Facts, Moved, Order, Thing, Who};
use super::stage::pen::Role;
use super::stage::play::{Act, Key as StageKey, Mods, Play, Step};
use super::stage::ready::{Mode, Someone};
use super::stage::scene::PALETTES;
use crate::ui::liquid_glass::GlassAppearance;
use crate::ui::liquid_glass::glass::Visual;
use crate::ui::liquid_glass::motion::time_scale;
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::theme::{ResolvedScheme, Rgba, use_theme};
use crate::ui::vim::mascot::MascotFigure;
use async_channel::{Receiver, Sender};
use freya::engine::prelude::Canvas;
use freya::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};
use zendia_browser_core::input_state::Mascot;
use zendia_browser_core::model::InputMode;

/// News for the stage. Threads may send it.
pub enum News {
    /// The pictures are there, so the stage can be.
    Read,
    /// Something changed, so it has to move again.
    Wake,
    /// Something is due, unless it has moved since it was told so.
    Due(u64),
    /// How bringing things over went.
    Moved(Moved),
    /// The search for agents is over.
    Looked,
    /// The system wouldn't make Zendia the default browser.
    Refused,
}

/// Whoever the stage is in: the browser, or the gallery.
pub trait Host {
    /// Read while rendering, so the stage hears of every change.
    fn facts(&self, dark: bool, still: bool) -> Facts;
    fn answers(&self) -> Answers;
    fn step(&self) -> Step;
    fn carry_out(&self, order: Order, news: &Sender<News>);
    /// The stage went to another moment by itself.
    fn went_to(&self, step: Step);
    /// A file was let go over the stage while things are moving in.
    fn take_file(&self, thing: Thing, path: PathBuf, news: &Sender<News>);
}

/// What the mascot on the stage is drawn with: it has to look like the ones in the browser.
type Paints = Rc<Cell<(Rgba, GlassAppearance)>>;

struct Figure {
    mascot: MascotFigure,
    paints: Paints,
}

impl Figure {
    fn new(paints: Paints) -> Self {
        Self {
            mascot: MascotFigure::new(Mascot::Pip, InputMode::Normal),
            paints,
        }
    }
}

impl Someone for Figure {
    fn another(&self) -> Box<dyn Someone> {
        Box::new(Self::new(Rc::clone(&self.paints)))
    }

    fn be(&mut self, who: Who, mode: Mode, portrait: bool) {
        let mascot = match who {
            Who::Pip => Mascot::Pip,
            Who::Duo => Mascot::Duo,
            Who::Drop => Mascot::Drop,
        };
        let mode = match mode {
            Mode::Browse => InputMode::Normal,
            Mode::Type => InputMode::Insert,
            Mode::Select => InputMode::Visual,
        };
        self.mascot.be(mascot, mode, portrait);
    }

    fn hop(&mut self) {
        self.mascot.hop();
    }

    fn tap(&mut self) {
        self.mascot.tap();
    }

    fn blink(&mut self) {
        self.mascot.blink();
    }

    fn look(&mut self, x: f32, y: f32) {
        self.mascot.look(x, y);
    }

    fn step(&mut self, dt: f32, still: bool) -> bool {
        self.mascot.step(dt, still)
    }

    fn paint(&self, canvas: &Canvas, size: f32, _scale: f32) {
        let (ink, appearance) = self.paints.get();
        self.mascot.paint(canvas, size, ink, &appearance);
    }
}

/// Something on the stage, for a screen reader.
#[derive(Clone, Debug, PartialEq)]
struct Told {
    act: Act,
    id: AccessibilityId,
    label: String,
    role: Role,
    area: (f32, f32, f32, f32),
    stop: bool,
}

struct Shared {
    play: RefCell<Option<Play>>,
    host: RefCell<Option<Rc<dyn Host>>>,
    news: Sender<News>,
    heard: Receiver<News>,
    /// Whether the task is moving the stage now.
    running: Cell<bool>,
    /// Counts the times the stage came to rest.
    rests: Cell<u64>,
    last: Cell<Instant>,
    /// Where the stage begins in its window.
    origin: Cell<(f32, f32)>,
    held: Cell<Option<Code>>,
    paints: Paints,
    root: AccessibilityId,
    ids: RefCell<HashMap<Act, AccessibilityId>>,
    /// The moments the stage went to that the host hasn't answered yet, and the last it answered with.
    gone_to: RefCell<Vec<Step>>,
    host_at: Cell<Option<Step>>,
    looking: Cell<bool>,
    /// How long a frame has been taking lately, s.
    pace: Cell<f32>,
    /// Whether the browser has been drawn once under the stage.
    prepared: Cell<bool>,
    /// The sound card, once there was something to be heard.
    sounds: RefCell<Option<Sounds>>,
    muted: Cell<bool>,
}

/// Onboarding, in one window.
#[derive(Clone, Copy, PartialEq)]
pub struct Onboarding {
    shared: State<Rc<Shared>>,
    open: State<bool>,
    /// Whether the pictures have been read.
    ready: State<bool>,
    /// Whether the browser has what it starts with, so the stage knows what was answered before.
    begins: State<bool>,
    /// Whether the browser behind the stage is to be drawn.
    shows_browser: State<bool>,
    /// Whether it's drawn now though nobody sees it, so it's no surprise to the graphics card when the valley goes.
    prepares_browser: State<bool>,
    told: State<Vec<Told>>,
    says: State<String>,
    /// Where the stage takes the pointer: all of it, or only its glass once the browser is there.
    solid: State<Vec<(f32, f32, f32, f32)>>,
    cursor: State<CursorIcon>,
}

/// Provides [`Onboarding`] to the window's components. It's `open` from the start, or once it's asked for. If it
/// `waits`, nothing plays before [`Onboarding::begin`].
pub fn use_provide_onboarding(open: bool, waits: bool) -> Onboarding {
    let shared = use_state(|| {
        let (news, heard) = async_channel::unbounded();
        Rc::new(Shared {
            play: RefCell::new(None),
            host: RefCell::new(None),
            news,
            heard,
            running: Cell::new(false),
            rests: Cell::new(0),
            last: Cell::new(Instant::now()),
            origin: Cell::new((0.0, 0.0)),
            held: Cell::new(None),
            paints: Rc::new(Cell::new((Rgba::rgb(0, 0, 0), GlassAppearance::default()))),
            root: AccessibilityId::new_unique(),
            ids: RefCell::default(),
            gone_to: RefCell::default(),
            host_at: Cell::new(None),
            looking: Cell::new(false),
            pace: Cell::new(0.0),
            prepared: Cell::new(false),
            sounds: RefCell::new(None),
            // For tests, which nobody listens to.
            muted: Cell::new(std::env::var_os("ZENDIA_NO_AUDIO").is_some()),
        })
    });
    let onboarding = Onboarding {
        shared,
        open: use_state(|| open),
        ready: use_state(|| false),
        begins: use_state(|| !waits),
        shows_browser: use_state(|| false),
        prepares_browser: use_state(|| false),
        told: use_state(Vec::new),
        says: use_state(String::new),
        solid: use_state(Vec::new),
        cursor: use_state(CursorIcon::default),
    };
    use_provide_context(move || onboarding);
    use_hook(move || {
        // Read where frames come from here, not in the task: there the window may not be known.
        let ticker = RenderingTicker::get();
        let window = Platform::get().current_window();
        spawn(onboarding.run(ticker, window));
        if open {
            onboarding.read_pictures();
        }
    });
    onboarding
}

pub fn try_use_onboarding() -> Option<Onboarding> {
    try_consume_context::<Onboarding>()
}

/// Frames that have to pass without anything moving before the stage rests: what a frame begins to move, only the next
/// one sees.
const QUIET: u32 = 3;
/// A frame slower than this, over a while, has the valley drawn with fewer px while it moves.
const SLOW_FRAME: f32 = 0.021;

impl Onboarding {
    fn shared(&self) -> Rc<Shared> {
        self.shared.peek().clone()
    }

    pub fn is_open(&self) -> bool {
        *self.open.read()
    }

    /// Whether the stage itself is there, and not only its sky.
    pub fn is_drawn(&self) -> bool {
        self.shared().play.borrow().is_some()
    }

    /// Whether the browser needn't be drawn, for the stage covers all of it.
    pub fn covers_browser(&self) -> bool {
        *self.open.read() && !*self.shows_browser.read() && !*self.prepares_browser.read()
    }

    /// Whether nobody can see the browser, so nobody is to be told what's in it either.
    pub fn hides_browser(&self) -> bool {
        *self.open.read() && !*self.shows_browser.read()
    }

    /// The browser has its last session back, if there is one.
    pub fn begin(mut self) {
        self.begins.set_if_modified(true);
    }

    /// Opens it at the moment the host says, from its beginning if it's open already.
    pub fn open(mut self) {
        self.reset();
        self.open.set(true);
        self.read_pictures();
    }

    /// Begins without sound. The button for it is there all the same.
    pub fn begin_muted(self) {
        self.shared().muted.set(true);
    }

    /// Plays what's to be heard now.
    fn be_heard(play: &mut Play, shared: &Shared) {
        let mut sounds = shared.sounds.borrow_mut();
        let muted = play.is_muted();
        if shared.muted.replace(muted) != muted
            && let Some(sounds) = sounds.as_ref()
        {
            sounds.mute(muted);
        }
        for cue in play.take_cues() {
            sounds.get_or_insert_with(Sounds::open).play(cue);
        }
    }

    fn read_pictures(self) {
        if *self.ready.peek() {
            return;
        }
        let news = self.shared().news.clone();
        std::thread::spawn(move || {
            super::stage::read_pictures();
            let _ = news.try_send(News::Read);
        });
    }

    pub fn close(mut self) {
        self.open.set_if_modified(false);
        self.ready.set_if_modified(false);
        self.reset();
        super::stage::release_pictures();
    }

    fn reset(&mut self) {
        let shared = self.shared();
        shared.play.replace(None);
        // What still sounds rings out.
        shared.sounds.replace(None);
        shared.gone_to.borrow_mut().clear();
        shared.host_at.set(None);
        shared.looking.set(false);
        shared.held.set(None);
        self.shows_browser.set_if_modified(false);
        self.told.set_if_modified(Vec::new());
        self.says.set_if_modified(String::new());
        self.solid.set_if_modified(Vec::new());
        self.cursor.set_if_modified(CursorIcon::default());
    }

    /// Does something to the stage, which then moves for as long as it takes. `change` says whether it did anything.
    fn with(self, change: impl FnOnce(&mut Play) -> bool) {
        let shared = self.shared();
        let mut play = shared.play.borrow_mut();
        let Some(play) = play.as_mut() else {
            return;
        };
        // While it rests, so does its clock, and what's begun now has to begin now.
        let mut moves = !shared.running.get()
            && play.advance(shared.last.replace(Instant::now()).elapsed().as_secs_f32() * time_scale());
        moves |= change(play);
        // At once, and not with the next frame.
        Self::be_heard(play, &shared);
        self.point(play);
        if moves {
            let _ = shared.news.try_send(News::Wake);
        }
    }

    fn point(mut self, play: &Play) {
        self.cursor.set_if_modified(match play.under_pointer() {
            Some(Role::Field) => CursorIcon::Text,
            Some(_) => CursorIcon::Pointer,
            None => CursorIcon::default(),
        });
    }

    async fn run(mut self, ticker: RenderingTicker, window: PlatformWindow) {
        let shared = self.shared();
        while let Ok(news) = shared.heard.recv().await {
            if matches!(news, News::Due(rest) if rest != shared.rests.get()) {
                continue;
            }
            shared.running.set(true);
            self.hear(news);
            let mut quiet = 0;
            window.send(UserEvent::RequestRedraw);
            while quiet < QUIET {
                ticker.tick().await;
                while let Ok(news) = shared.heard.try_recv() {
                    self.hear(news);
                }
                let Some(moving) = self.frame() else {
                    break;
                };
                quiet = if moving { 0 } else { quiet + 1 };
                window.send(UserEvent::RequestRedraw);
            }
            self.publish(true);
            self.prepares_browser.set_if_modified(false);
            shared.running.set(false);
            shared.rests.set(shared.rests.get() + 1);
            shared.pace.set(0.0);
            let due = shared.play.borrow().as_ref().and_then(Play::wakes_in);
            if let Some(due) = due {
                let (rest, news) = (shared.rests.get(), shared.news.clone());
                let wait = Duration::from_secs_f32((due / time_scale().max(0.01)).min(3600.0));
                spawn_in_window(async move {
                    timer(wait).await;
                    let _ = news.try_send(News::Due(rest));
                });
            }
        }
    }

    fn hear(mut self, news: News) {
        let shared = self.shared();
        if matches!(news, News::Read) {
            self.ready.set_if_modified(true);
        }
        if matches!(news, News::Looked) {
            shared.looking.set(false);
        }
        let mut play = shared.play.borrow_mut();
        let Some(play) = play.as_mut() else {
            return;
        };
        match news {
            News::Read | News::Wake => {}
            News::Due(_) if !shared.prepared.get() && play.rests_for(0.4) => {
                shared.prepared.set(true);
                self.prepares_browser.set_if_modified(true);
            }
            News::Due(_) => play.may_rehearse(),
            News::Moved(moved) => play.moved(moved),
            News::Looked => play.looked(),
            News::Refused => play.default_refused(),
        }
    }

    /// One frame, and whether there's to be another. None if there's no stage.
    fn frame(mut self) -> Option<bool> {
        let shared = self.shared();
        let (moving, orders, step, reveals) = {
            let mut play = shared.play.borrow_mut();
            let play = play.as_mut()?;
            let real = shared.last.replace(Instant::now()).elapsed().as_secs_f32();
            // After a rest everything that has passed counts, but a frame that came late mustn't skip a movement.
            let first = shared.pace.get() == 0.0;
            let rehearsed = play.rehearses();
            let secs = match (first, rehearsed) {
                (true, _) => real,
                // It took longer for what nobody sees, and what begins now begins at its beginning.
                (_, true) => real.min(1.0 / 60.0),
                _ => real.min(0.1),
            };
            if first || rehearsed {
                shared.pace.set(1.0 / 60.0);
            } else {
                keep_up(play, &shared, real);
            }
            let moving = play.advance(secs * time_scale());
            if moving {
                play.no_rehearsal();
            }
            Self::be_heard(play, &shared);
            self.point(play);
            (moving, play.take_orders(), play.step_now(), play.reveals())
        };
        let host = shared.host.borrow().clone();
        if let Some(host) = &host {
            if shared.gone_to.borrow().last().copied().or(shared.host_at.get()) != Some(step) {
                shared.gone_to.borrow_mut().push(step);
                host.went_to(step);
            }
            for order in orders {
                if order == Order::LookForAgents {
                    shared.looking.set(true);
                }
                host.carry_out(order, &shared.news);
            }
        }
        self.shows_browser.set_if_modified(reveals);
        self.publish(false);
        Some(moving || shared.play.borrow().as_ref().is_some_and(Play::rehearses))
    }

    /// Tells the window what's on the stage. While it moves, only what can't wait: what has the keyboard, and whether
    /// the browser behind takes the pointer.
    fn publish(mut self, rests: bool) {
        let shared = self.shared();
        let play = shared.play.borrow();
        let Some(play) = play.as_ref() else {
            return;
        };
        let (width, height) = play.size();
        let through = play.lets_through();
        if rests || through != (self.solid.peek().first() != Some(&(0.0, 0.0, width, height))) {
            self.solid.set_if_modified(if through {
                play.solid()
            } else {
                vec![(0.0, 0.0, width, height)]
            });
        }
        let id_of = |act: &Act| {
            let mut ids = shared.ids.borrow_mut();
            *ids.entry(act.clone()).or_insert_with(AccessibilityId::new_unique)
        };
        let focus = play.focused().map(id_of).unwrap_or(shared.root);
        let shown = self.told.peek().iter().any(|told| told.id == focus);
        if !rests && (shown || focus == shared.root) {
            return;
        }
        let told: Vec<Told> = play
            .kept
            .borrow()
            .hits
            .iter()
            .map(|hit| Told {
                act: hit.act.clone(),
                id: id_of(&hit.act),
                label: hit.label.clone(),
                role: hit.role,
                area: (hit.area.left, hit.area.top, hit.area.width(), hit.area.height()),
                stop: hit.stop,
            })
            .collect();
        let focus = if told.iter().any(|told| told.id == focus) {
            focus
        } else {
            shared.root
        };
        self.told.set_if_modified(told);
        self.says.set_if_modified(play.says());
        if *Platform::get().current_window().focused_accessibility_id.peek() != focus {
            focus.request_focus();
        }
    }

    /// Every key goes to the stage while it covers the browser. False for what the browser is to have.
    pub fn key_down(self, event: &Event<KeyboardEventData>) -> bool {
        let shared = self.shared();
        let mods = Mods {
            ctrl: event.modifiers.contains(Modifiers::CONTROL),
            shift: event.modifiers.contains(Modifiers::SHIFT),
            alt: event.modifiers.contains(Modifiers::ALT),
        };
        let repeat = shared.held.replace(Some(event.code)) == Some(event.code) && event.code != Code::Unidentified;
        let mut took = true;
        self.with(|play| {
            let does = press_key(play, &event.key, mods, repeat);
            if !does && play.lets_through() {
                took = false;
                // Whoever goes on with the browser has left the stage.
                let modifier = matches!(
                    event.key,
                    Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt | NamedKey::Meta)
                );
                if !modifier {
                    play.leave_stage(None);
                    return true;
                }
            }
            does
        });
        if took {
            event.stop_propagation();
            event.prevent_default();
        }
        took
    }

    pub fn key_up(self) {
        self.shared().held.set(None);
        self.with(Play::key_up);
    }
}

fn press_key(play: &mut Play, key: &Key, mods: Mods, repeat: bool) -> bool {
    let key = match key {
        Key::Named(NamedKey::Enter) => StageKey::Enter,
        Key::Named(NamedKey::Escape) => StageKey::Escape,
        Key::Named(NamedKey::Tab) => StageKey::Tab,
        Key::Named(NamedKey::Backspace) => StageKey::Backspace,
        Key::Named(NamedKey::Delete) => StageKey::Delete,
        Key::Named(NamedKey::ArrowLeft) => StageKey::Left,
        Key::Named(NamedKey::ArrowRight) => StageKey::Right,
        Key::Named(NamedKey::ArrowUp) => StageKey::Up,
        Key::Named(NamedKey::ArrowDown) => StageKey::Down,
        Key::Named(NamedKey::Home) => StageKey::Home,
        Key::Named(NamedKey::End) => StageKey::End,
        Key::Named(NamedKey::Insert) if mods.shift => return paste(play),
        Key::Character(text) => {
            let mut letters = text.chars();
            match (letters.next(), letters.next()) {
                (Some('v' | 'V'), None) if mods.ctrl && play.typing() => return paste(play),
                (Some(letter @ ('c' | 'C' | 'x' | 'X')), None) if mods.ctrl && play.typing() => {
                    if let Some(text) = play.copy(letter.eq_ignore_ascii_case(&'x')) {
                        crate::ui::agent::markdown::copy_to_clipboard(&text);
                    }
                    return true;
                }
                (Some(letter), None) => StageKey::Char(letter),
                // An input method sends whole words.
                (Some(_), Some(_)) => return play.paste(text),
                (None, _) => return false,
            }
        }
        _ => return false,
    };
    play.key(key, mods, repeat)
}

fn paste(play: &mut Play) -> bool {
    if let Ok(text) = freya::clipboard::Clipboard::get() {
        play.paste(text.lines().next().unwrap_or_default());
    }
    true
}

/// Draws the valley with fewer px when frames keep coming late.
fn keep_up(play: &mut Play, shared: &Shared, frame: f32) {
    // One late frame is no trend, and neither is a pause, but two are.
    let pace = shared.pace.get() + (frame.min(0.034) - shared.pace.get()) * 0.2;
    shared.pace.set(pace);
    if pace > SLOW_FRAME && play.quality > 0.5 {
        play.quality = (play.quality * 0.8).max(0.5);
        shared.pace.set(1.0 / 60.0);
    }
}

/// The stage, as large as its parent.
#[derive(Clone)]
pub struct OnboardingStage {
    onboarding: Onboarding,
    host: Rc<dyn Host>,
    /// Whether it listens to the keyboard itself, where nothing passes keys on to it.
    keys: bool,
}

impl PartialEq for OnboardingStage {
    fn eq(&self, other: &Self) -> bool {
        self.onboarding == other.onboarding && Rc::ptr_eq(&self.host, &other.host) && self.keys == other.keys
    }
}

impl OnboardingStage {
    pub fn new(onboarding: Onboarding, host: Rc<dyn Host>) -> Self {
        Self {
            onboarding,
            host,
            keys: false,
        }
    }

    pub fn with_keys(mut self) -> Self {
        self.keys = true;
        self
    }

    /// Brings the stage up to date with its window and the browser.
    fn catch_up(&self) {
        let onboarding = self.onboarding;
        let shared = onboarding.shared();
        let theme = use_theme();
        let appearance = use_glass_appearance();
        let window = Platform::get().current_window();
        let dpr = (*window.scale_factor.read()).max(0.1) as f32;
        let root = *window.root_size.read();
        shared.paints.set((theme.palette.night, appearance));
        shared.host.replace(Some(Rc::clone(&self.host)));

        let mut facts = self
            .host
            .facts(theme.scheme == ResolvedScheme::Dark, appearance.reduce_motion);
        facts.looking = shared.looking.get();
        let step = self.host.step();
        if !*onboarding.ready.read() || !*onboarding.begins.read() {
            return;
        }
        if shared.play.borrow().is_none() {
            let mut play = Play::new(facts, self.host.answers(), root.width, root.height, step);
            play.resize(root.width, root.height, dpr);
            play.mute(shared.muted.get());
            if !shared.muted.get() {
                shared.sounds.replace(Some(Sounds::open()));
            }
            play.meet(Box::new(Figure::new(Rc::clone(&shared.paints))));
            shared.play.replace(Some(play));
            shared.host_at.set(Some(step));
            shared.last.set(Instant::now());
            shared.root.request_focus();
            let _ = shared.news.try_send(News::Wake);
            return;
        }
        // The host's answers come a little later than the stage's own steps. Only what the stage didn't do itself moves
        // it.
        let jumps = shared.host_at.replace(Some(step)) != Some(step) && {
            let mut gone_to = shared.gone_to.borrow_mut();
            match gone_to.iter().position(|gone| *gone == step) {
                Some(at) => {
                    gone_to.drain(..=at);
                    false
                }
                None => {
                    gone_to.clear();
                    true
                }
            }
        };
        onboarding.with(|play| {
            let learned = play.learn(facts);
            let (width, height) = play.size();
            let resized = play.resize(width, height, dpr);
            let jumps = jumps && play.step_now() != step;
            if jumps {
                play.jump(step);
            }
            learned || resized || jumps
        });
    }
}

fn role_of(role: Role) -> AccessibilityRole {
    match role {
        Role::Button => AccessibilityRole::Button,
        Role::Toggle(_) => AccessibilityRole::CheckBox,
        Role::Choice(_) => AccessibilityRole::RadioButton,
        Role::Field => AccessibilityRole::TextInput,
        Role::Slider => AccessibilityRole::Slider,
        Role::Link => AccessibilityRole::Link,
    }
}

impl Component for OnboardingStage {
    fn render(&self) -> impl IntoElement {
        let onboarding = self.onboarding;
        self.catch_up();
        let shared = onboarding.shared();

        let callback = use_hook({
            let shared = Rc::clone(&shared);
            move || {
                RenderCallback::new(move |ctx| {
                    let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                        return;
                    };
                    let play = shared.play.borrow();
                    let Some(play) = play.as_ref() else {
                        return;
                    };
                    let place = Visual::of(canvas, ctx.size.width, ctx.size.height, ctx.scale_factor).device;
                    // SAFETY: The surface is only read from, and is gone before the canvas is drawn on again.
                    let beneath = play
                        .goes()
                        .then(|| unsafe { canvas.surface() })
                        .flatten()
                        .map(|mut surface| surface.image_snapshot());
                    let restore = canvas.save();
                    canvas.reset_matrix();
                    canvas.translate((place.left, place.top));
                    play.paint(canvas, beneath.as_ref());
                    canvas.restore_to_count(restore);
                })
            }
        });

        let at = move |event: &Event<PointerEventData>| {
            let (location, origin) = (event.global_location(), onboarding.shared().origin.get());
            (location.x as f32 - origin.0, location.y as f32 - origin.1)
        };
        let on_sized = move |event: Event<SizedEventData>| {
            onboarding.shared().origin.set((event.area.min_x(), event.area.min_y()));
            let (width, height) = (event.area.width(), event.area.height());
            let dpr = (*Platform::get().current_window().scale_factor.peek()).max(0.1) as f32;
            let same = onboarding
                .shared()
                .play
                .borrow()
                .as_ref()
                .is_none_or(|play| play.size() == (width, height));
            if !same && width > 0.0 && height > 0.0 {
                onboarding.with(|play| play.resize(width, height, dpr));
            }
        };
        // Moves and releases count wherever they happen, for what's carried doesn't always keep up with the pointer.
        let on_move = move |event: Event<PointerEventData>| {
            let (x, y) = at(&event);
            onboarding.with(|play| play.pointer_moved(x, y));
        };
        let on_up = move |event: Event<PointerEventData>| {
            let (x, y) = at(&event);
            onboarding.with(|play| play.pointer_up(x, y));
        };
        let on_any_down = move |event: Event<PointerEventData>| {
            let (x, y) = at(&event);
            let leaves = {
                let shared = onboarding.shared();
                let play = shared.play.borrow();
                play.as_ref()
                    .is_some_and(|play| play.lets_through() && !play.holds(x, y))
            };
            if leaves {
                onboarding.with(|play| {
                    play.leave_stage(None);
                    true
                });
            }
        };
        let on_down = move |event: Event<PointerEventData>| {
            if event.button().is_none_or(|button| button == MouseButton::Left) {
                let (x, y) = at(&event);
                event.stop_propagation();
                onboarding.with(|play| play.pointer_down(x, y));
            }
        };
        let on_wheel = move |event: Event<WheelEventData>| {
            let (location, origin) = (event.global_location, onboarding.shared().origin.get());
            let (x, y) = (location.x as f32 - origin.0, location.y as f32 - origin.1);
            let by = -event.delta_y as f32;
            onboarding.with(|play| play.wheel(x, y, by));
        };
        let on_file_drop = {
            let host = Rc::clone(&self.host);
            move |event: Event<FileEventData>| {
                let shared = onboarding.shared();
                let moves_in = shared
                    .play
                    .borrow()
                    .as_ref()
                    .is_some_and(|play| play.step_now() == Step::Move);
                let file = event
                    .file_paths
                    .iter()
                    .find_map(|path| Some((thing_in(path)?, path.clone())));
                if let (true, Some((thing, path))) = (moves_in, file) {
                    host.take_file(thing, path, &shared.news);
                }
            }
        };

        // The sky, for the moment it takes to read the pictures.
        let dark = use_theme().scheme == ResolvedScheme::Dark;
        let ready = *onboarding.ready.read() && *onboarding.begins.read();
        let sky = (!ready).then(|| {
            let light = self.host.answers().light.min(PALETTES.len() - 1);
            let [red, green, blue] = PALETTES[light].colours(dark)[0].map(|part| (part * 255.0).round() as u8);
            Color::from_rgb(red, green, blue)
        });

        let cursor = *onboarding.cursor.read();
        let solid = onboarding.solid.read().clone();
        let solid = solid
            .into_iter()
            .enumerate()
            .map(|(index, (left, top, width, height))| {
                rect()
                    .key(index)
                    .position(Position::new_absolute().left(left).top(top))
                    .width(Size::px(width))
                    .height(Size::px(height))
                    .cursor(cursor)
                    .on_pointer_down(on_down)
                    .on_wheel(on_wheel)
                    .on_file_drop(on_file_drop.clone())
                    .into_element()
            });
        let told = onboarding.told.read().clone();
        let told = told.into_iter().map(|told| {
            let (left, top, width, height) = told.area;
            let act = told.act;
            let on = match told.role {
                Role::Toggle(on) | Role::Choice(on) => Some(on),
                _ => None,
            };
            rect()
                .key(told.id)
                .position(Position::new_absolute().left(left).top(top))
                .width(Size::px(width))
                .height(Size::px(height))
                .interactive(Interactive::No)
                .a11y_id(told.id)
                .a11y_focusable(told.stop)
                .a11y_role(role_of(told.role))
                .a11y_alt(told.label)
                .a11y_builder(move |node| {
                    node.add_action(AccessibilityAction::Click);
                    if let Some(on) = on {
                        node.set_toggled(on.into());
                    }
                })
                .on_accessibility_action(move |event: Event<AccessibilityActionEventData>| {
                    if event.action == AccessibilityAction::Click {
                        onboarding.with(|play| {
                            play.act(act.clone(), false);
                            true
                        });
                    }
                })
                .into_element()
        });

        rect()
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .map(sky, |element, sky| element.background(sky))
            .a11y_id(shared.root)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Main)
            .a11y_alt(onboarding.says.read().clone())
            .on_sized(on_sized)
            .on_global_pointer_move(on_move)
            .on_global_pointer_up(on_up)
            .on_global_pointer_down(on_any_down)
            .on_ime_preedit(move |event: Event<ImePreeditEventData>| {
                let text = event.data().text.clone();
                onboarding.with(|play| play.compose(&text));
            })
            .maybe(self.keys, |element| {
                element
                    .on_global_key_down(move |event: Event<KeyboardEventData>| {
                        onboarding.key_down(&event);
                    })
                    .on_global_key_up(move |_: Event<KeyboardEventData>| onboarding.key_up())
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .interactive(Interactive::No)
                    .background(Fill::Callback(callback)),
            )
            .children(solid)
            .children(told)
    }
}

/// What a file that was dropped in has in it.
fn thing_in(path: &std::path::Path) -> Option<Thing> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "html" | "htm" | "json" | "jsonlz4" => Some(Thing::Bookmarks),
        "csv" => Some(Thing::Passwords),
        _ => None,
    }
}
