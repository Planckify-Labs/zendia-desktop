/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! No last page. The valley shows itself once with everyone home, and then the drop becomes the address bar, and you're
//! already in it. The valley goes from there outwards, and what's behind it is the browser, as it was just set up, on
//! your own desktop.

use crate::ui::chrome::address_bar::state::compute_floating_bar_geometry;

use super::facts::Order;
use super::field::Field;
use super::motion::{Curve, Fade, Feel, Goal, Piece};
use super::pen::{Align, Type, Words};
use super::play::{Act, Inside, Key, Play};
use super::scene::REST;

/// How long the valley has to itself.
const ALONE: f32 = 2.9;

/// The one question left, or what came of it, under the address bar.
pub struct Tip {
    pub text: String,
    pub asks: bool,
    pub piece: Piece,
    pub life: Fade,
}

#[derive(Default)]
pub struct Ending {
    /// Whether the valley has begun to go.
    pub arrived: bool,
    pub engines: bool,
    /// Which engine the keyboard is at.
    pub at: usize,
    pub address: Field,
    /// Whether the browser was told to be there.
    revealed: bool,
    /// Whether the address bar has gone too, and nothing is left on the stage.
    pub over: bool,
    /// How far the list of engines is scrolled, px.
    pub scroll: f32,
}

pub const ENGINE_ROW: f32 = 40.0;

impl Play {
    pub(super) fn end(&mut self) {
        let still = self.still();
        self.give_the_rest();
        self.night = None;
        self.ending = Ending {
            address: Field::new("", 2000),
            ..Ending::default()
        };
        if let Some(window) = &mut self.window {
            window.kind = None;
            window.shown(false);
            window.address = "New Tab".into();
            window.tabs.clear();
        }
        // First the valley, once, with everyone home and nothing in front of it. The drop is back on its stone.
        self.sky.pace = 2.8;
        let to = &mut self.sky.to;
        (to.lift, to.gem, to.show, to.stand) = (0.0, if still { 0.0 } else { 1.0 }, 1.0, 0.0);
        (to.x, to.y, to.r, to.pan) = (0.008, 0.05, 0.2, super::scene::ROUND);
        self.wake_town(true);
        self.drop.feel(Feel(0.9, 0.16));
        self.drop_there = true;
        if let Some(ways) = self.float_mut(super::play::Id::Ways) {
            ways.piece.life.go(0.0, 0.3, 0.0);
        }
        // The browser gets ready behind it, once everything has come to rest.
        self.after(if still { 0.0 } else { 1.7 }, |play| play.reveal());
        self.after(if still { 0.0 } else { ALONE }, |play| play.arrive());
    }

    /// The browser gets what's been shown all along, whether or not it was chosen.
    fn give_the_rest(&mut self) {
        if self.me.used {
            return;
        }
        let name = self.place_name();
        if self.given.name != name {
            self.give_name(name);
        }
        if self.given.light != Some((self.me.light, self.me.dark)) {
            self.give_light();
        }
    }

    pub(super) fn give_name(&mut self, name: String) {
        self.given.name = name.clone();
        self.orders.push(Order::Name(name));
    }

    pub(super) fn give_light(&mut self) {
        self.given.light = Some((self.me.light, self.me.dark));
        self.orders.push(Order::Light {
            light: self.me.light,
            dark: self.dark(),
            hung: self.me.dark.is_some(),
        });
    }

    fn reveal(&mut self) {
        if !std::mem::replace(&mut self.ending.revealed, true) {
            self.orders.push(Order::Reveal);
        }
    }

    /// Where the address bar stands: where the browser opens it.
    fn address_place(&self) -> Goal {
        let (wide, top) = compute_floating_bar_geometry(self.w, self.h);
        Goal::new(self.w / 2.0, top + 31.0, wide, 62.0, 18.0)
    }

    fn engines_place(&self) -> Goal {
        let at = self.address_place();
        let page = self.page_box();
        let low = page.bottom() - 14.0;
        let tall = (16.0 + self.facts.engines.len() as f32 * ENGINE_ROW).min(page.h - 28.0);
        let top = at.top().min(low - tall);
        Goal {
            y: top + tall / 2.0,
            h: tall,
            ..at
        }
    }

    pub(super) fn arrange_end(&mut self) {
        if !self.ending.arrived {
            let size = (self.h * 0.173).min(230.0);
            let y = self.h * (0.5 - REST) - size / 2.0;
            self.drop_to(Goal::round(self.w / 2.0, y, size).clear(1.0));
            return;
        }
        if self.ending.over {
            return;
        }
        let bar = self.address_place();
        self.drop_to(if self.ending.engines { self.engines_place() } else { bar });
        let hidden = self.ending.engines;
        let size = self.tip.as_ref().map(|tip| self.tip_size(&tip.text, tip.asks));
        if let (Some(tip), Some((w, h))) = (&mut self.tip, size) {
            let round = if tip.asks { 28.0 } else { 23.0 };
            tip.piece
                .to(Goal::new(bar.x, bar.bottom() + 22.0 + h / 2.0, w, h, round));
            if tip.life.to > 0.0 || !hidden {
                tip.piece.life.go(if hidden { 0.0 } else { tip.life.to }, 0.2, 0.0);
            }
        }
    }

    /// The question's words, laid out, for its size and for drawing.
    pub(super) fn tip_words(&self, text: &str) -> Words {
        let wide = (self.w - 40.0).min(560.0) - 40.0;
        Words::new(text, Type::new(16.0, 500).lead(22.4), self.look().ink)
            .wide(wide)
            .align(Align::Middle)
            .even()
    }

    fn tip_size(&self, text: &str, asks: bool) -> (f32, f32) {
        let (w, h) = self.kept.borrow_mut().measure(&self.tip_words(text));
        if asks {
            (w.max(238.0) + 44.0, h + 44.0 + 40.0)
        } else {
            (w + 40.0, h + 24.0)
        }
    }

    pub(super) fn step_tip(&mut self, dt: f32) -> bool {
        let still = self.still();
        let Some(tip) = &mut self.tip else {
            return false;
        };
        let moving = tip.piece.step(dt, still) | tip.life.step(dt);
        if tip.life.to == 0.0 && !tip.piece.life.moving() && tip.piece.life.to == 0.0 {
            self.tip = None;
        }
        moving
    }

    /// Then the valley makes way, and the browser comes through it. A key or a press doesn't wait for that.
    pub(super) fn arrive_early(&mut self) -> bool {
        if self.ending.arrived {
            return false;
        }
        self.arrive();
        true
    }

    fn arrive(&mut self) {
        if std::mem::replace(&mut self.ending.arrived, true) {
            return;
        }
        self.new_turn();
        self.reveal();
        self.drop.feel(Feel(0.7, 0.18));
        self.sky.pace = 2.1;
        (self.sky.to.gone, self.sky.to.gem) = (1.0, 0.0);
        self.where_to(0.38);
        if let Some(ways) = self.float_mut(super::play::Id::Ways) {
            ways.piece.life.go(1.0, 0.4, 0.0);
        }
        // The one question left, once there's something to look at.
        if !self.me.asked && !self.facts.is_default_browser {
            let looks = self.beat(1.9);
            self.after(looks, |play| {
                play.hint(
                    "Make Zendia your default browser? Links from other apps will open here.",
                    true,
                );
            });
        }
    }

    fn where_to(&mut self, after: f32) {
        self.fill(Some(Inside::Where), None, after);
        self.focus_on(Act::WhereField);
    }

    fn hint(&mut self, text: &str, asks: bool) {
        let life = Fade::at(1.0);
        match &mut self.tip {
            Some(tip) => {
                (tip.text, tip.asks) = (text.into(), asks);
                tip.life = life;
            }
            None => {
                let from = self.drop.now();
                self.tip = Some(Tip {
                    text: text.into(),
                    asks,
                    piece: Piece::new(Goal::round(from.x, from.y, 40.0), Feel(0.5, 0.16)),
                    life,
                });
            }
        }
    }

    fn unhint(&mut self) {
        if let Some(tip) = &mut self.tip {
            tip.life.go(0.0, 0.2, 0.0);
            tip.piece.life.go(0.0, 0.2, 0.0);
        }
    }

    /// Once it's begun, there's no way back into it.
    fn started(&mut self) {
        self.past.clear();
        if let Some(ways) = self.float_mut(super::play::Id::Ways) {
            ways.what = super::play::What::Ways(Vec::new());
            ways.piece.life.go(0.0, 0.2, 0.0);
        }
    }

    pub(super) fn default_answer(&mut self, yes: bool) {
        self.me.asked = true;
        self.started();
        if yes {
            self.orders.push(Order::DefaultBrowser);
            self.hint("Links open in Zendia now.", false);
            self.after(2.6, |play| play.unhint());
        } else {
            self.unhint();
        }
        self.focus_on(Act::WhereField);
    }

    /// The system wouldn't have it.
    pub fn default_refused(&mut self) {
        if self.step == super::play::Step::End && self.tip.is_some() {
            self.hint("Your system didn’t allow that. You can set it in Settings.", false);
        }
    }

    /// Which engine it searches with, chosen on the bar that will use it.
    pub(super) fn engines(&mut self) {
        self.ending.engines = true;
        self.ending.at = self.me.engine;
        self.drop.feel(Feel(0.4, 0.12));
        self.fill(Some(Inside::Engines), None, 0.12);
        self.focus_on(Act::EngineIs(self.me.engine));
        self.see_engine();
    }

    fn see_engine(&mut self) {
        let shown = self.engines_place().h - 16.0;
        let top = self.ending.at as f32 * ENGINE_ROW;
        let most = (self.facts.engines.len() as f32 * ENGINE_ROW - shown).max(0.0);
        self.ending.scroll = self
            .ending
            .scroll
            .clamp((top + ENGINE_ROW - shown).max(0.0), top)
            .min(most);
    }

    pub(super) fn engine_is(&mut self, index: usize) {
        self.me.engine = index;
        self.orders.push(Order::Engine(index));
        self.shut_engines();
    }

    fn shut_engines(&mut self) {
        self.ending.engines = false;
        self.drop.feel(Feel(0.4, 0.12));
        self.where_to(0.16);
    }

    pub(super) fn end_key(&mut self, key: Key) -> bool {
        if self.ending.engines {
            let count = self.facts.engines.len().max(1);
            match key {
                Key::Down => self.ending.at = (self.ending.at + 1) % count,
                Key::Up => self.ending.at = (self.ending.at + count - 1) % count,
                Key::Escape => self.shut_engines(),
                Key::Enter => return false,
                _ => return true,
            }
            if self.ending.engines {
                self.by_keys = true;
                self.focus_on(Act::EngineIs(self.ending.at));
                self.see_engine();
            }
            return true;
        }
        match key {
            Key::Enter if self.focus == Some(Act::WhereField) => self.set_off(),
            Key::Escape => self.leave_stage(None),
            _ => return false,
        }
        true
    }

    fn set_off(&mut self) {
        let to = self.ending.address.text.trim().to_string();
        if to.is_empty() {
            return;
        }
        self.leave_stage(Some(to));
    }

    /// The last of the stage goes: the bar runs up into the browser's own, and it's only the browser from now on.
    pub fn leave_stage(&mut self, to: Option<String>) {
        if self.step != super::play::Step::End || std::mem::replace(&mut self.ending.over, true) {
            return;
        }
        self.new_turn();
        self.started();
        self.unhint();
        self.fill(None, None, 0.0);
        self.focus = None;
        let away = Goal::new(self.across(self.taken() / 2.0 - 8.0), 62.0, 40.0, 30.0, 15.0);
        self.drop.feel(Feel(0.5, 0.0)).to(away);
        self.drop.life = Fade::between(1.0, 0.0, 0.14, self.beat(0.26), Curve::Ease);
        if let Some(to) = to {
            self.orders.push(Order::Visit(to));
        }
        let goes = self.beat(0.42);
        self.after(goes, |play| play.orders.push(Order::Done));
    }

    /// Whether the browser behind the stage is what's to be pressed, away from the bar.
    pub fn lets_through(&self) -> bool {
        self.step == super::play::Step::End && self.ending.arrived && self.sky.now().gone > 0.7
    }

    /// Whether the valley is on its way out, so what's behind it shows.
    pub fn goes(&self) -> bool {
        self.sky.now().gone > 0.0
    }

    /// The glass that's still there once the browser is: left, top, width and height of each piece.
    pub fn solid(&self) -> Vec<(f32, f32, f32, f32)> {
        let ways = self.float(super::play::Id::Ways).map(|ways| &ways.piece);
        let drop = Some(&self.drop).filter(|_| self.drop_there);
        let tip = self.tip.as_ref().map(|tip| &tip.piece);
        [ways, drop, tip]
            .into_iter()
            .flatten()
            .filter(|piece| piece.life.v() > 0.1)
            .map(|piece| {
                let at = piece.now();
                (at.left(), at.top(), at.w, at.h)
            })
            .collect()
    }

    /// Whether the browser behind the stage is to be seen, or will be soon.
    pub fn reveals(&self) -> bool {
        self.ending.revealed
    }
}
