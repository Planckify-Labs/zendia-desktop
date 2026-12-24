/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The agent, where it always is: in the side panel, over the right of the page. A drop comes off the drop and pours
//! out into it. What it's asked here is an example, on an example page; its panel is the app's.

use super::cue::Cue;
use super::facts::{Agent, Order};
use super::field::Field;
use super::motion::{Curve, Fade, Feel, Goal};
use super::pages::Errand;
use super::play::{Act, Bar, Id, Key, Pick, Play, Step, What};
use super::window::Page;

const FIRST: &str = "Find me the cheapest train";

/// What's said in the panel, line by line.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Mine(String),
    /// What it's doing right now.
    Doing(String),
    /// What it did, which opens to say each.
    Did(Vec<String>),
    Told(String),
}

pub struct Panel {
    /// Which of the agents, or none to show how to get one.
    pub agent: Option<usize>,
    pub ask: Field,
    /// Whether the user typed something, so the example isn't written over it.
    pub typed: bool,
    pub lines: Vec<(Line, Fade)>,
    pub busy: bool,
    pub open_steps: bool,
    /// How much of what's in it shows.
    pub life: Fade,
    /// Which command was just copied.
    pub copied: Option<usize>,
    /// Counts the agents shown in it, so what the last one was at stops.
    shown: u64,
    pub scroll: f32,
}

impl Play {
    /// The agents on this computer.
    fn here(&self) -> Vec<usize> {
        let agents = self.facts.agents.iter().enumerate();
        agents.filter(|(_, agent)| agent.here).map(|(index, _)| index).collect()
    }

    pub(super) fn agent(&self) -> Option<&Agent> {
        self.facts.agents.get(self.panel.as_ref()?.agent?)
    }

    pub(super) fn errand(&mut self) {
        if let Some(window) = &mut self.window {
            window.trains = Default::default();
            window.show(Page::Trains);
            window.chat = true;
        }
        let here = self.here();
        self.errand_bar(&here);
        let first = here.first().copied();
        if first.is_some() && !here.contains(&self.me.agent) {
            self.me.agent = first.unwrap_or(0);
        }
        self.open_panel(first.map(|_| self.me.agent));
    }

    fn errand_bar(&mut self, here: &[usize]) {
        let go = Act::Go(Step::Command);
        let name = |play: &Self, index: usize| play.facts.agents[index].name.clone();
        let mut bar = match here {
            [] => Bar::new(
                "An agent could find the cheapest train here for you. Press one to copy its command, or go on without.",
            ),
            [one] => Bar::new(format!(
                "{} is on this computer, so it can use the page for you. Press Enter to send it this one.",
                name(self, *one)
            )),
            many => {
                let count = match many.len() {
                    2 => "two".into(),
                    3 => "three".into(),
                    4 => "four".into(),
                    more => more.to_string(),
                };
                let chosen = if many.contains(&self.me.agent) {
                    self.me.agent
                } else {
                    many[0]
                };
                let picks = many.iter().take(5).map(|index| Pick {
                    mark: Some(self.facts.agents[*index].id.clone()),
                    chosen: Some(*index == chosen),
                    ..Pick::new(&name(self, *index), Act::PickAgent(*index))
                });
                let said = format!("There are {count} agents on this computer. Which one should Zendia use?");
                Bar::new(said).picks(picks.collect())
            }
        };
        bar.widest = 1000.0;
        self.under(bar.go(go));
    }

    fn open_panel(&mut self, agent: Option<usize>) {
        let from = self.drop.now();
        let at = Goal::round(from.right() - 40.0, from.y, 56.0);
        self.add(Id::Panel, What::Panel, at, Feel(0.62, 0.12), 18);
        self.fill_panel(agent, 0.3);
    }

    fn fill_panel(&mut self, agent: Option<usize>, after: f32) {
        let shown = self.panel.as_ref().map_or(1, |panel| panel.shown + 1);
        self.panel = Some(Panel {
            agent,
            ask: Field::new("", 200),
            typed: false,
            lines: Vec::new(),
            busy: false,
            open_steps: false,
            life: Fade::between(0.0, 1.0, 0.16, self.beat(after), Curve::Ease),
            copied: None,
            shown,
            scroll: 0.0,
        });
        let accent = self.agent().map_or([0.51, 0.67, 1.0], |agent| agent.accent);
        if let Some(window) = &mut self.window {
            window.accent = accent;
            window.at_work.go(0.0, 0.35, 0.0);
        }
        if agent.is_none() {
            let first = self.facts.agents.iter().position(|agent| !agent.get.is_empty());
            self.focus_on(first.map_or(Act::LookAgain, Act::CopyFor));
            return;
        }
        self.focus_on(Act::AskField);
        // It writes the first question itself, for whoever doesn't know what to ask.
        let starts = self.beat(after + 0.32);
        self.after(starts, move |play| play.write_first(shown, 1));
    }

    fn write_first(&mut self, shown: u64, letters: usize) {
        let still = self.still();
        let count = FIRST.chars().count();
        let Some(panel) = self.panel.as_mut().filter(|panel| panel.shown == shown && !panel.typed) else {
            return;
        };
        let letters = if still { count } else { letters };
        let text: String = FIRST.chars().take(letters).collect();
        panel.ask.set(&text);
        if letters < count {
            self.after(0.034, move |play| play.write_first(shown, letters + 1));
        }
    }

    pub(super) fn panel_leaves(&mut self) {
        if let Some(window) = &mut self.window {
            window.chat = false;
            window.panel = 0.0;
            window.at_work.go(0.0, 0.35, 0.0);
        }
        if let Some(panel) = &mut self.panel {
            panel.life.go(0.0, 0.12, 0.0);
        }
        if self.float(Id::Panel).is_some() {
            let turn = self.turn;
            self.later(0.3, move |play| {
                if play.turn >= turn && play.float(Id::Panel).is_none() {
                    play.panel = None;
                }
            });
        }
    }

    pub(super) fn step_panel(&mut self, dt: f32) -> bool {
        let still = self.still();
        let Some(panel) = &mut self.panel else {
            return false;
        };
        let mut moving = false;
        for life in panel.lines.iter_mut().map(|(_, life)| life).chain([&mut panel.life]) {
            if still {
                life.finish();
            }
            moving |= life.step(dt);
        }
        moving
    }

    pub(super) fn arrange_errand(&mut self) {
        self.arrange_bar();
        let page = self.page_box();
        let narrow = self.narrow();
        let (w, h) = if narrow {
            (page.w - 16.0, page.h * 0.6)
        } else {
            ((page.w * 0.47).min(420.0), page.h - 20.0)
        };
        if let Some(window) = &mut self.window {
            window.panel = if narrow { 0.0 } else { w + 14.0 };
        }
        let to = if narrow {
            Goal::new(page.x, page.bottom() - 8.0 - h / 2.0, w, h, 16.0)
        } else {
            Goal::new(page.right() - 10.0 - w / 2.0, page.y, w, h, 16.0)
        };
        self.send(Id::Panel, to);
    }

    pub(super) fn pick_agent(&mut self, index: usize) {
        self.sound(Cue::Choose(true));
        self.me.agent = index;
        let agent = self.facts.agents[index].id.clone();
        self.orders.push(Order::Agent(agent));
        if let Some(bar) = self.bar_mut() {
            for pick in &mut bar.picks {
                pick.chosen = Some(pick.act == Act::PickAgent(index));
            }
        }
        if let Some(window) = &mut self.window {
            window.trains = Default::default();
        }
        self.fill_panel(Some(index), 0.12);
    }

    pub(super) fn copy_for(&mut self, index: usize) {
        let Some(agent) = self.facts.agents.get(index) else {
            return;
        };
        self.orders.push(Order::Copy(agent.get.clone()));
        self.sound(Cue::Choose(true));
        if let Some(panel) = &mut self.panel {
            panel.copied = Some(index);
        }
        self.after(1.6, move |play| {
            if let Some(panel) = play.panel.as_mut().filter(|panel| panel.copied == Some(index)) {
                panel.copied = None;
            }
        });
    }

    pub(super) fn look_again(&mut self) {
        if !self.facts.looking {
            self.sound(Cue::Choose(true));
            self.orders.push(Order::LookForAgents);
        }
    }

    /// One was installed while the panel said how.
    pub(super) fn agents_changed(&mut self) {
        if self.step != Step::Errand || self.panel.as_ref().is_some_and(|panel| panel.busy) {
            return;
        }
        let here = self.here();
        let shows = self.panel.as_ref().and_then(|panel| panel.agent);
        if shows.is_none() && !here.is_empty() {
            self.me.agent = here[0];
            self.errand_bar(&here);
            self.fill_panel(Some(here[0]), 0.12);
        } else if here.len() > 1 && self.bar().is_some_and(|bar| bar.picks.len() != here.len().min(5)) {
            self.errand_bar(&here);
            self.focus_on(Act::AskField);
        }
    }

    pub(super) fn toggle_steps(&mut self) {
        if let Some(panel) = &mut self.panel {
            panel.open_steps = !panel.open_steps;
            let opens = panel.open_steps;
            self.sound(Cue::Choose(opens));
        }
    }

    pub(super) fn errand_key(&mut self, key: Key) -> bool {
        if key != Key::Enter || self.focus != Some(Act::AskField) {
            return false;
        }
        // Once it's done something, Enter with nothing written goes on.
        let is_done = self.panel.as_ref().is_some_and(|panel| {
            !panel.busy && panel.ask.text.trim().is_empty() && matches!(panel.lines.last(), Some((Line::Told(_), _)))
        });
        if is_done {
            self.go(Step::Command, false);
        } else {
            self.send_errand();
        }
        true
    }

    pub(super) fn send_errand(&mut self) {
        let Some(panel) = self.panel.as_mut().filter(|panel| panel.agent.is_some() && !panel.busy) else {
            return;
        };
        // Sent before it's all there, it's still the whole of it.
        let text = if panel.typed {
            panel.ask.text.trim().to_string()
        } else {
            FIRST.to_string()
        };
        if text.is_empty() {
            return;
        }
        panel.busy = true;
        panel.typed = true;
        panel.open_steps = false;
        panel.ask.clear();
        let errand = Errand::of(&text);
        let shown = panel.shown;
        self.sound(Cue::Choose(true));
        self.focus_on(Act::AskField);
        self.add_line(Line::Mine(text));
        self.add_line(Line::Doing("Reading the page".into()));
        if let Some(window) = &mut self.window {
            window.at_work.go(1.0, 0.35, 0.0);
        }
        if self.here().len() < 2
            && let Some(name) = self.agent().map(|agent| agent.name.clone())
        {
            self.tell(format!("{name} is on it. The panel shows each thing it does."));
        }
        let mine = move |play: &Play| play.panel.as_ref().is_some_and(|panel| panel.shown == shown);
        let beat = |play: &Play, secs: f32| play.beat(secs);
        let reads = beat(self, 0.9);
        self.after(reads, move |play| {
            if !mine(play) {
                return;
            }
            play.now_doing(Line::Doing(format!("Pressing {}", errand.button())));
            if let Some(window) = &mut play.window {
                window.trains.pressed = Some(errand);
            }
            let presses = beat(play, 0.26);
            play.after(presses, move |play| {
                if !mine(play) {
                    return;
                }
                if let Some(window) = &mut play.window {
                    window.trains.sort(errand);
                }
                let looks = beat(play, 0.9);
                play.after(looks, move |play| {
                    if mine(play) {
                        play.errand_done(errand);
                    }
                });
            });
        });
    }

    fn add_line(&mut self, line: Line) {
        let time = if self.still() { 0.0 } else { 0.18 };
        if let Some(panel) = &mut self.panel {
            panel
                .lines
                .push((line, Fade::between(0.0, 1.0, time, 0.0, Curve::Ease)));
        }
    }

    fn now_doing(&mut self, line: Line) {
        if let Some((last, _)) = self.panel.as_mut().and_then(|panel| panel.lines.last_mut()) {
            *last = line;
        }
    }

    fn errand_done(&mut self, errand: Errand) {
        self.sound(Cue::Done);
        self.now_doing(Line::Did(vec![
            "Read the page".into(),
            format!("Pressed {}", errand.button()),
        ]));
        self.add_line(Line::Told(errand.reply()));
        if let Some(panel) = &mut self.panel {
            panel.busy = false;
        }
        if let Some(window) = &mut self.window {
            window.at_work.go(0.0, 0.35, 0.0);
        }
        if self.here().len() < 2 {
            self.tell(
                "Chat, at the bottom of the sidebar, opens this on any page. Ask it for the quickest one, or go on.",
            );
        }
    }
}
