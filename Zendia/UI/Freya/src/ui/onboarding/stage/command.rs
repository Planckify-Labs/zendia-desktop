/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! One shortcut. The drop opens into the command bar, over the page, and what's run there runs.

use super::cue::Cue;
use super::field::Field;
use super::motion::{Feel, Goal, Piece};
use super::play::{Act, Bar, Inside, Key, Mods, Play, Step};
use super::window::Page;

pub const ROW: f32 = 46.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Does {
    Split,
    Scheme,
    Shot,
    Compact,
    Side,
}

pub struct Entry {
    pub does: Does,
    pub name: &'static str,
    pub about: &'static str,
    pub icon: &'static str,
}

#[derive(Default)]
pub struct Commanding {
    pub open: bool,
    used: bool,
    /// Which of those found is marked.
    pub at: usize,
    pub find: Field,
    /// A picture of the page, on its way to the downloads.
    pub shot: Option<Piece>,
}

impl Commanding {
    pub fn changed(&mut self) {
        self.at = 0;
    }
}

fn entries(dark: bool) -> [Entry; 5] {
    let entry = |does, name, about, icon| Entry {
        does,
        name,
        about,
        icon,
    };
    let scheme = if dark {
        ("Switch to Light Mode", "light")
    } else {
        ("Switch to Dark Mode", "dark")
    };
    [
        entry(Does::Split, "New Split View", "Two pages side by side", "split"),
        entry(Does::Scheme, scheme.0, "Appearance", scheme.1),
        entry(Does::Shot, "Capture Screenshot", "Of this page", "screenshot"),
        entry(Does::Compact, "Toggle Compact Mode", "Only the page", "sidebar"),
        entry(Does::Side, "Toggle Tabs on Right", "Move the sidebar", "sidebar"),
    ]
}

impl Play {
    pub(super) fn command(&mut self) {
        self.wiping.on = false;
        if let Some(window) = &mut self.window {
            window.show(Page::Article);
        }
        self.commanding = Commanding::default();
        self.command_bar();
    }

    fn command_bar(&mut self) {
        self.commanding.open = false;
        let used = self.commanding.used;
        let said = if used {
            "Every command is in there. Try another, or go on."
        } else {
            "To find a tab, a page or a command, press"
        };
        let mut bar = Bar::new(said).go(Act::Go(Step::Keys));
        bar.press = true;
        self.under(bar);
        self.focus_on(if used { Act::Go(Step::Keys) } else { Act::OpenBar });
    }

    pub(super) fn found(&self) -> Vec<Entry> {
        let find = self.commanding.find.text.to_lowercase();
        let words: Vec<&str> = find.split_whitespace().collect();
        entries(self.dark())
            .into_iter()
            .filter(|entry| {
                let about = format!("{} {}", entry.name, entry.about).to_lowercase();
                words.iter().all(|word| about.contains(word))
            })
            .collect()
    }

    pub(super) fn open_bar(&mut self) {
        if self.commanding.open {
            return;
        }
        self.commanding.open = true;
        self.sound(Cue::Choose(true));
        self.commanding.find = Field::new("", 80);
        self.commanding.at = 0;
        self.drop.feel(Feel(0.4, 0.15));
        self.fill(Some(Inside::Palette), None, 0.12);
        self.focus_on(Act::BarField);
    }

    pub(super) fn arrange_command(&mut self) {
        if self.commanding.open {
            let page = self.page_box();
            let split = self.window.as_ref().is_some_and(|window| window.is_split());
            let tall = 62.0 + 5.0 * ROW + 16.0;
            let x = if split { page.right() + 4.0 } else { page.x };
            let y = (tall / 2.0 + 30.0).max(self.h * 0.4);
            self.drop_to(Goal::new(x, y, (self.w - 28.0).min(560.0), tall, 22.0));
        } else {
            self.arrange_bar();
        }
        // The picture flies to the sidebar's foot, where downloads are.
        let page = self.page_box();
        if let Some(shot) = &self.commanding.shot
            && shot.life.to == 0.0
            && !shot.life.moving()
        {
            self.commanding.shot = None;
        }
        let _ = page;
    }

    pub(super) fn command_key(&mut self, key: Key, mods: Mods) -> bool {
        match key {
            Key::Char('k' | 'K') if mods.ctrl => self.open_bar(),
            Key::Escape if self.commanding.open => {
                self.sound(Cue::Choose(false));
                self.command_bar();
                self.focus_on(Act::OpenBar);
            }
            Key::Up | Key::Down if self.commanding.open => {
                let count = self.found().len();
                if count > 0 {
                    let by = if key == Key::Down { 1 } else { count - 1 };
                    self.commanding.at = (self.commanding.at + by) % count;
                }
            }
            Key::Enter if self.commanding.open => self.run_command(self.commanding.at),
            _ => return false,
        }
        true
    }

    pub(super) fn run_command(&mut self, at: usize) {
        let Some(does) = self.found().get(at).map(|entry| entry.does) else {
            return;
        };
        self.commanding.used = true;
        self.sound(Cue::Choose(true));
        self.command_bar();
        let runs = self.beat(0.16);
        self.after(runs, move |play| play.run(does));
    }

    fn run(&mut self, does: Does) {
        let (w, h) = (self.w, self.h);
        match does {
            Does::Scheme => self.me.dark = Some(!self.dark()),
            Does::Shot => return self.take_shot(),
            _ => {}
        }
        let Some(window) = &mut self.window else {
            return;
        };
        match does {
            Does::Split => window.split(w, h),
            Does::Compact => window.compact = !window.compact,
            Does::Side => window.on_left = !window.on_left,
            _ => {}
        }
    }

    fn take_shot(&mut self) {
        let Some(from) = self.window.as_ref().map(|window| window.page.now()) else {
            return;
        };
        let mut shot = Piece::new(from, Feel(0.55, 0.14));
        shot.to(Goal::new(
            from.right() - 150.0,
            from.bottom() - 190.0,
            230.0,
            230.0 * from.h / from.w.max(1.0),
            14.0,
        ));
        self.commanding.shot = Some(shot);
        self.after(1.3, |play| {
            let y = play.h - play.ground_box().0 - 30.0;
            let on_left = play.window.as_ref().is_none_or(|window| window.on_left);
            let x = if on_left { 60.0 } else { play.w - 60.0 };
            if let Some(shot) = &mut play.commanding.shot {
                shot.feel(Feel(0.5, 0.0)).to(Goal::new(x, y, 24.0, 20.0, 6.0));
                shot.life.go(0.0, 0.14, 0.32);
            }
        });
    }

    pub(super) fn step_shot(&mut self, dt: f32) -> bool {
        let still = self.still();
        self.commanding.shot.as_mut().is_some_and(|shot| shot.step(dt, still))
    }

    /// The marked command follows the pointer.
    pub(super) fn mark_hovered(&mut self) -> bool {
        let Some(Act::Command(at)) = self.hover else {
            return false;
        };
        std::mem::replace(&mut self.commanding.at, at) != at
    }
}
