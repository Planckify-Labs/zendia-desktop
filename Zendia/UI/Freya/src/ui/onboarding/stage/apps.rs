/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The sites people use every day, to catch: bubbles that are pressed or thrown into the sidebar's tiles.

use super::cue::Cue;
use super::facts::Order;
use super::motion::{Feel, Goal};
use super::play::{Act, Id, Place, Play, Step, What};

#[derive(Default)]
pub struct Catching {
    /// The bubbles that have come out of the sidebar.
    out: Vec<usize>,
    /// The ones on their way into it.
    caught: Vec<usize>,
}

const PLACES: [(f32, f32); 9] = [
    (0.1, 0.42),
    (0.27, 0.6),
    (0.4, 0.4),
    (0.55, 0.63),
    (0.66, 0.41),
    (0.86, 0.5),
    (0.14, 0.78),
    (0.42, 0.82),
    (0.78, 0.76),
];
const PLACES_NARROW: [(f32, f32); 9] = [
    (0.2, 0.36),
    (0.5, 0.33),
    (0.8, 0.37),
    (0.3, 0.48),
    (0.68, 0.49),
    (0.16, 0.61),
    (0.47, 0.6),
    (0.82, 0.62),
    (0.3, 0.72),
];

impl Play {
    pub(super) fn catch(&mut self) {
        let text = if self.moving.anything() {
            "Press a bubble, or throw it at the sidebar."
        } else {
            "Press a bubble, or throw it at the sidebar. Your old browser can still move in later, from Settings."
        };
        self.say("Catch the ones you use.", text, Place::Beside);
        self.behind(1.42);
        self.catching = Catching::default();
        let mut late = 0;
        let loose: Vec<usize> = (0..self.facts.sites.len().min(PLACES.len()))
            .filter(|site| !self.me.sites.contains(site))
            .collect();
        for site in &loose {
            self.set_loose(*site, 0.055 * late as f32);
            late += 1;
        }
        let nook = self.nook();
        let from = Goal::new(nook.x, self.h * 0.8, 20.0, 20.0, 40.0).clear(0.2);
        let what = What::Word {
            text: "That’s all".into(),
            act: Act::Enough,
        };
        self.add(Id::Enough, what, from, Feel(0.8, 0.22), 12);
        self.focus_on(loose.first().map_or(Act::Enough, |site| Act::Site(*site)));
    }

    fn set_loose(&mut self, site: usize, late: f32) {
        let Some(fact) = self.facts.sites.get(site) else {
            return;
        };
        let what = What::Site {
            index: site,
            mark: fact.mark.clone(),
            name: fact.name.clone(),
        };
        let x = if self.narrow() {
            self.w / 2.0
        } else {
            self.across(140.0)
        };
        let from = Goal::new(x, self.h * (0.3 + 0.05 * site as f32), 20.0, 20.0, 40.0).clear(0.75);
        self.add(Id::Site(site), what, from, Feel(0.8, 0.26), 12);
        let late = self.beat(late);
        self.after(late, move |play| play.catching.out.push(site));
    }

    fn afloat(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let (w, h) = (self.w, self.h);
        let left = self.taken();
        let y = if self.narrow() {
            let top = (0.33 * h).max(self.said_bottom() + 44.0);
            top + ((y - 0.33) / 0.43) * ((0.76 * h).min(h - 172.0) - top)
        } else {
            // Lower, when the words need more room.
            let least = self.said_bottom() + 58.0;
            let top = 0.4 * h;
            if least > top {
                least + (y * h - top) * (0.9 * h - least) / (0.9 * h - top)
            } else {
                y * h
            }
        };
        (self.across(left + x * (w - left)), y)
    }

    pub(super) fn arrange_apps(&mut self) {
        let narrow = self.narrow();
        let size = if narrow { 62.0 } else { 82.0 };
        for site in self.catching.out.clone() {
            let (x, y) = self.afloat(if narrow { PLACES_NARROW[site] } else { PLACES[site] });
            self.send(Id::Site(site), Goal::round(x, y, size).clear(0.75));
        }
        let (x, y) = self.afloat(if narrow { (0.72, 0.795) } else { (0.6, 0.9) });
        self.send(Id::Enough, Goal::new(x, y, 128.0, 52.0, 26.0).clear(0.2));
        for site in self.catching.caught.clone() {
            if let Some(tile) = self.tile_of(site) {
                self.send(Id::Site(site), Goal::new(tile.0, tile.1, 34.0, 34.0, 14.0).clear(0.75));
            }
        }
    }

    fn tile_of(&self, site: usize) -> Option<(f32, f32)> {
        let window = self.window.as_ref()?;
        let at = window.tiles.iter().position(|tile| tile.site == site)?;
        let area = *window.places(self.narrow()).tiles.get(at)?;
        Some((area.center_x(), area.center_y()))
    }

    pub(super) fn is_caught(&self, site: usize) -> bool {
        self.catching.caught.contains(&site)
    }

    pub(super) fn keep_site(&mut self, site: usize) {
        if self.me.sites.contains(&site) {
            return;
        }
        let at = self.catching.out.iter().position(|out| *out == site);
        self.catching.out.retain(|out| *out != site);
        self.me.sites.push(site);
        self.sound(Cue::Into(self.me.sites.len()));
        self.orders.push(Order::Sites(self.me.sites.clone()));
        self.wake_town(false);
        self.catching.caught.push(site);
        self.feel(Id::Site(site), Feel(0.5, 0.12));
        if let Some(window) = &mut self.window {
            window.add_tile(site, false);
        }
        // The keyboard goes on to the next bubble.
        let next = at.and_then(|at| self.catching.out.get(at).or(self.catching.out.first()));
        self.focus_on(next.map_or(Act::Enough, |site| Act::Site(*site)));
        let lands = self.beat(0.43);
        self.later(lands, move |play| {
            play.catching.caught.retain(|caught| *caught != site);
            play.let_go(Id::Site(site), 0.12);
            if let Some(window) = &mut play.window {
                window.win.bump(60.0, 0.0);
                if let Some(tile) = window.tiles.iter_mut().find(|tile| tile.site == site) {
                    tile.there.go(1.0, 0.1, 0.0);
                }
            }
        });
    }

    /// Caught by mistake: pressed in the sidebar, it floats back out.
    pub(super) fn let_site_go(&mut self, site: usize) {
        if self.step != Step::Apps || self.is_caught(site) {
            return;
        }
        self.sound(Cue::Out(self.me.sites.len()));
        self.me.sites.retain(|kept| *kept != site);
        self.orders.push(Order::Sites(self.me.sites.clone()));
        if let Some(window) = &mut self.window {
            window.tiles.retain(|tile| tile.site != site);
        }
        self.wake_town(false);
        self.set_loose(site, 0.0);
        self.focus_on(Act::Site(site));
    }

    pub(super) fn site_let_go(&mut self, site: usize) {
        let Some(piece) = self.piece(Id::Site(site)) else {
            return;
        };
        let (at, (speed, _)) = (piece.aim(), piece.speed());
        let over = if self.narrow() {
            at.y > self.h - 130.0
        } else {
            self.across(at.x) < self.taken() + 46.0
        };
        // Thrown at it, it needn't have arrived.
        let speed = if self.is_flipped() { -speed } else { speed };
        if over || speed < -900.0 {
            self.keep_site(site);
        } else {
            self.feel(Id::Site(site), Feel(0.6, 0.3));
        }
    }
}
