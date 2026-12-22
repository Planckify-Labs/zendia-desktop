/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The sky's numbers, each on its way somewhere or at rest, and how a sun hung somewhere colours it.

use super::motion::Follow;
use super::scene::{COLOURS, Colours, PALETTES, Scene};

/// Where the sky and the ground are going.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SkyGoal {
    pub pan: f32,
    pub lift: f32,
    pub lit: f32,
    pub show: f32,
    pub stand: f32,
    /// How much of the drop's light is on the ground.
    pub gem: f32,
    pub x: f32,
    pub y: f32,
    pub r: f32,
    /// How far the valley has made way for what's behind the window.
    pub gone: f32,
    pub night: f32,
}

const NUMBERS: usize = 11;

impl SkyGoal {
    fn list(&self) -> [f32; NUMBERS] {
        [
            self.pan, self.lift, self.lit, self.show, self.stand, self.gem, self.x, self.y, self.r, self.gone,
            self.night,
        ]
    }
}

pub struct Sky {
    pub to: SkyGoal,
    pub colours_to: Colours,
    /// How fast it all goes there.
    pub pace: f32,
    now: [Follow; NUMBERS],
    colours: [[Follow; 3]; COLOURS],
    pub moving: bool,
}

impl Sky {
    pub fn new(to: SkyGoal, colours_to: Colours) -> Self {
        let mut sky = Self {
            to,
            colours_to,
            pace: 4.4,
            now: Default::default(),
            colours: Default::default(),
            moving: false,
        };
        sky.land();
        sky
    }

    pub fn land(&mut self) {
        for (now, to) in self.now.iter_mut().zip(self.to.list()) {
            now.jump(to);
        }
        for (now, to) in self.colours.iter_mut().flatten().zip(self.colours_to.iter().flatten()) {
            now.jump(*to);
        }
        self.moving = false;
    }

    pub fn step(&mut self, dt: f32, still: bool) -> bool {
        if still {
            let moved = self.now().pan != self.to.pan;
            self.land();
            return moved;
        }
        let mut moving = false;
        for (now, to) in self.now.iter_mut().zip(self.to.list()) {
            now.to = to;
            moving |= now.step(dt, self.pace);
        }
        for (now, to) in self.colours.iter_mut().flatten().zip(self.colours_to.iter().flatten()) {
            now.to = *to;
            moving |= now.step(dt, self.pace);
        }
        self.moving = moving;
        moving
    }

    pub fn now(&self) -> SkyGoal {
        let [pan, lift, lit, show, stand, gem, x, y, r, gone, night] = self.now.map(|number| number.v);
        SkyGoal {
            pan,
            lift,
            lit,
            show,
            stand,
            gem,
            x,
            y,
            r,
            gone,
            night,
        }
    }

    pub fn colours(&self) -> Colours {
        self.colours.map(|colour| colour.map(|part| part.v))
    }

    /// What the valley is drawn from, with the drop lying where `gem` says.
    pub fn scene(&self, gem: [f32; 3]) -> Scene {
        let now = self.now();
        Scene {
            pan: now.pan,
            night: now.night,
            sun: [now.x, now.y, now.r.max(0.001)],
            lift: now.lift,
            lit: now.lit,
            sway: self.now[0].speed.clamp(-3.0, 3.0) * 0.5,
            show: now.show,
            stand: now.stand,
            gem: [gem[0], gem[1], gem[2], if now.gem < 0.002 { 0.0 } else { now.gem }],
            colours: self.colours(),
        }
    }
}

/// The light a sun hung `across` the sky (-1 to 1) makes, `y` high.
pub struct Hung {
    /// Which of the colours it's nearest, unless it's just over the line from `was`.
    pub light: usize,
    pub night: f32,
    pub colours: Colours,
}

pub fn light_at(across: f32) -> usize {
    let last = PALETTES.len() - 1;
    (((across + 1.0) / 2.0).clamp(0.0, 1.0) * last as f32).round() as usize
}

pub fn hang(across: f32, y: f32, was: usize) -> Hung {
    let last = PALETTES.len() - 1;
    let along = ((across + 1.0) / 2.0).clamp(0.0, 1.0) * last as f32;
    let from = (along.floor() as usize).min(last - 1);
    let share = along - from as f32;
    let night = 1.0 - ((y + 0.13) / 0.11).clamp(0.0, 1.0);
    let mix = |a: Colours, b: Colours, k: f32| -> Colours {
        std::array::from_fn(|i| std::array::from_fn(|n| a[i][n] + (b[i][n] - a[i][n]) * k))
    };
    let at = |dark: bool| mix(PALETTES[from].colours(dark), PALETTES[from + 1].colours(dark), share);
    // A border is crossed a little past it, so resting on one doesn't flip back and forth.
    let light = if (along - was as f32).abs() > 0.6 {
        light_at(across)
    } else {
        was
    };
    Hung {
        light,
        night,
        colours: mix(at(false), at(true), night),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sun_on_the_border_keeps_its_colour() {
        let between = (1.0 + 0.55) / 5.0 * 2.0 - 1.0;
        assert_eq!(hang(between, 0.0, 1).light, 1);
        assert_eq!(hang(between, 0.0, 2).light, 2);
        assert_eq!(hang(1.0, 0.0, 1).light, 5);
    }

    #[test]
    fn high_is_day_and_low_is_night() {
        assert_eq!(hang(0.0, 0.13, 0).night, 0.0);
        assert_eq!(hang(0.0, -0.24, 0).night, 1.0);
    }
}
