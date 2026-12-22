/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Where everything is: one tile of glass with a disc and a bowl on it, the two halves of Zendia's logo
//! (`Meta/packaging/app_icon.py`). A [`Pose`] is one arrangement of them, and [`Springs`] take them from one to the next.
//!
//! Lengths are logical px, from the tile's middle on the screen. The logo's own are in its units: [`BOWL`], [`DISC`].

use zendia::ui::onboarding::stage::motion::{Feel, Spring};

/// The bowl's radius, the radius of its two corners, and the disc's.
pub const BOWL: f32 = 276.0;
pub const CORNER: f32 = 42.0;
pub const DISC: f32 = 162.0;

/// How large the logo's units are while there are words under it.
const SCALE: f32 = 0.42;
pub const TILE: f32 = 420.0;
/// Between the bowl and the words, and between the words and the tile's edge.
pub const OVER_WORDS: f32 = 28.0;
const UNDER_WORDS: f32 = 26.0;
/// Room for the close button's corner over the disc.
const OVER_DISC: f32 = 40.0;

macro_rules! pose {
    ($($name:ident: $unit:expr $(, $doc:literal)?;)*) => {
        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        pub struct Pose { $($(#[doc = $doc])? pub $name: f32,)* }

        const UNITS: &[f32] = &[$($unit),*];

        impl Pose {
            fn values(&self) -> [f32; UNITS.len()] {
                [$(self.$name),*]
            }

            fn of(values: [f32; UNITS.len()]) -> Self {
                let mut values = values.into_iter();
                Self { $($name: values.next().unwrap_or_default(),)* }
            }
        }
    };
}

// The number is how large such values are, for knowing when they have as good as arrived.
pose! {
    x: 100.0, "The tile's middle.";
    y: 100.0;
    w: 100.0;
    h: 100.0;
    corner: 100.0;
    life: 1.0, "How much of the tile is there.";
    mark_x: 100.0, "The middle of the bowl's rim.";
    mark_y: 100.0;
    scale: 1.0, "Px in one of the logo's units.";
    lean: 1.0, "How far the logo leans over: a quarter of the way round in the icon, not at all with words under it.";
    height: 100.0, "How high the disc is over the rim, in the logo's units.";
    disc: 100.0, "The disc's radius, in the logo's units.";
    aside_x: 100.0, "How far the disc is from where it belongs, as when it's carried.";
    aside_y: 100.0;
    disc_life: 1.0;
    sun: 1.0, "How much of the disc's colours are the first light's.";
    dim: 1.0;
    bowl_life: 1.0;
    bowl_tint: 1.0;
    round: 1.0, "How far the bowl has rounded into a drop.";
}

/// A circle: its middle and its radius.
pub type Circle = (f32, f32, f32);

/// The window the tile becomes, from the tile's middle, and where the sun and the drop are in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Landing {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Without them, Zendia opens on its tabs and the logo just goes.
    pub sun_and_drop: Option<[Circle; 2]>,
}

/// What decides a pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shown {
    /// The disc over the bowl, waiting to be pressed.
    Ready,
    /// The disc sinks in as `0..1` goes on.
    Filling(f32),
    /// The logo, disc in bowl, with words under it.
    Whole,
    /// The disc lifts out and goes, as `0..1` goes on.
    Emptying(f32),
    /// Only the words are left.
    Gone,
    /// The disc is too large for the bowl.
    TooLarge,
    /// The disc slid off.
    Off,
    /// The app's icon, larger than life.
    Icon,
    Window(Landing),
}

fn mix(from: f32, to: f32, share: f32) -> f32 {
    from + (to - from) * share.clamp(0.0, 1.0)
}

/// Where everything is with words of this height under it.
pub fn pose(shown: Shown, words: f32) -> Pose {
    let (whole, above) = match shown {
        Shown::Whole | Shown::Emptying(_) => (true, 94.0),
        Shown::TooLarge => (false, 148.0),
        _ => (false, 158.0),
    };
    let tall = OVER_DISC + above + BOWL * SCALE + OVER_WORDS + words + UNDER_WORDS;
    let base = Pose {
        w: TILE,
        h: tall,
        corner: 52.0,
        life: 1.0,
        mark_y: OVER_DISC + above - tall / 2.0,
        scale: SCALE,
        height: if whole { 62.0 } else { 215.0 },
        disc: DISC,
        disc_life: 1.0,
        bowl_life: 1.0,
        bowl_tint: if whole { 0.5 } else { 0.26 },
        ..Pose::default()
    };
    match shown {
        Shown::Ready | Shown::Whole => base,
        Shown::Filling(done) => Pose {
            height: mix(150.0, -104.0, done),
            bowl_tint: mix(0.26, 0.44, done),
            ..base
        },
        Shown::Emptying(done) => Pose {
            height: mix(62.0, 330.0, done),
            disc_life: 1.0 - done.clamp(0.0, 1.0),
            bowl_tint: mix(0.5, 0.2, done),
            ..base
        },
        Shown::Gone => {
            let tall = 48.0 + words + UNDER_WORDS;
            Pose {
                h: tall,
                // The words stay under where the bowl was.
                mark_y: 48.0 - tall / 2.0 - OVER_WORDS - BOWL * SCALE,
                height: 330.0,
                disc_life: 0.0,
                bowl_life: 0.0,
                bowl_tint: 0.1,
                ..base
            }
        }
        Shown::TooLarge => Pose {
            height: 98.0,
            disc: 250.0,
            ..base
        },
        Shown::Off => Pose {
            height: 205.0,
            aside_x: 34.0,
            dim: 0.45,
            ..base
        },
        Shown::Icon => {
            // As in the icon, which is 936 units wide in its frame.
            let scale = TILE / 936.0 * 1.136;
            Pose {
                h: TILE,
                corner: 94.0,
                scale,
                mark_x: -35.0 * scale,
                mark_y: -35.0 * scale,
                lean: std::f32::consts::FRAC_PI_4,
                height: 62.0,
                bowl_tint: 0.5,
                ..base
            }
        }
        Shown::Window(landing) => {
            let icon = pose(Shown::Icon, words);
            let window = Pose {
                x: landing.x,
                y: landing.y,
                w: landing.w,
                h: landing.h,
                corner: 8.0,
                ..icon
            };
            match landing.sun_and_drop {
                Some([sun, drop]) => {
                    let scale = drop.2 / BOWL;
                    Pose {
                        mark_x: drop.0,
                        mark_y: drop.1,
                        scale,
                        round: 1.0,
                        height: 0.0,
                        aside_x: sun.0 - drop.0,
                        aside_y: sun.1 - drop.1,
                        disc: sun.2 / scale,
                        sun: 1.0,
                        bowl_tint: 0.12,
                        ..window
                    }
                }
                None => Pose {
                    mark_x: landing.x + icon.mark_x,
                    mark_y: landing.y + icon.mark_y,
                    disc_life: 0.0,
                    bowl_life: 0.0,
                    ..window
                },
            }
        }
    }
}

impl Pose {
    /// Which way the logo points into the bowl.
    pub fn axis(&self) -> (f32, f32) {
        (self.lean.sin(), self.lean.cos())
    }

    pub fn disc_at(&self) -> Circle {
        let (x, y) = self.axis();
        let up = self.height * self.scale;
        (
            self.mark_x - x * up + self.aside_x,
            self.mark_y - y * up + self.aside_y,
            (self.disc * self.scale).max(0.0),
        )
    }

    pub fn left(&self) -> f32 {
        self.x - self.w / 2.0
    }

    pub fn top(&self) -> f32 {
        self.y - self.h / 2.0
    }

    pub fn words_top(&self) -> f32 {
        self.mark_y + BOWL * self.scale + OVER_WORDS
    }
}

const FIELDS: usize = UNITS.len();
/// What comes and goes doesn't overshoot, as what moves may.
const PLAIN: [usize; 6] = [5, 14, 15, 16, 17, 18];
const ROUND: usize = 19;
const ASIDE: [usize; 2] = [12, 13];

/// The pose as it is now, on its way to the next.
#[derive(Clone, Debug)]
pub struct Springs([Spring; FIELDS]);

impl Springs {
    pub fn at(pose: Pose) -> Self {
        let values = pose.values();
        Self(std::array::from_fn(|k| {
            Spring::new(values[k], Feel(0.5, 0.15), UNITS[k])
        }))
    }

    pub fn now(&self) -> Pose {
        Pose::of(std::array::from_fn(|k| self.0[k].v))
    }

    /// Sets off for `pose`. What is `carried` stays with the hand.
    pub fn go(&mut self, pose: Pose, feel: Feel, carried: bool) {
        for (k, to) in pose.values().into_iter().enumerate() {
            if carried && ASIDE.contains(&k) {
                continue;
            }
            let spring = &mut self.0[k];
            let plain = PLAIN.contains(&k) || k == ROUND;
            spring.feel(if plain { Feel(feel.0, 0.0) } else { feel });
            spring.to = to;
        }
    }

    /// The same way on, to somewhere that moved a little.
    pub fn aim(&mut self, pose: Pose, carried: bool) {
        for (k, to) in pose.values().into_iter().enumerate() {
            if !(carried && ASIDE.contains(&k)) {
                self.0[k].to = to;
            }
        }
    }

    pub fn jump(&mut self) {
        for spring in &mut self.0 {
            spring.jump(spring.to);
        }
    }

    /// Follows the hand.
    pub fn carry(&mut self, x: f32, y: f32) {
        for (k, to) in ASIDE.into_iter().zip([x, y]) {
            self.0[k].feel(Feel(0.12, 0.0));
            self.0[k].to = to;
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for spring in &mut self.0 {
            moving |= spring.step(dt);
        }
        moving
    }

    pub fn resting(&self) -> bool {
        self.0.iter().all(Spring::resting)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_springs_know_which_is_which() {
        let marked = Pose {
            life: 5.0,
            aside_x: 12.0,
            aside_y: 13.0,
            disc_life: 14.0,
            sun: 15.0,
            dim: 16.0,
            bowl_life: 17.0,
            bowl_tint: 18.0,
            round: 19.0,
            ..Pose::default()
        };
        let values = marked.values();
        for (k, value) in values.iter().enumerate() {
            let known = PLAIN.contains(&k) || ASIDE.contains(&k) || k == ROUND;
            assert_eq!(*value, if known { k as f32 } else { 0.0 });
        }
        assert_eq!(Pose::of(values), marked);
    }

    #[test]
    fn the_disc_and_the_words_stay_on_the_tile() {
        for shown in [
            Shown::Ready,
            Shown::Filling(1.0),
            Shown::Whole,
            Shown::TooLarge,
            Shown::Off,
        ] {
            for words in [60.0, 280.0] {
                let pose = pose(shown, words);
                let (x, y, r) = pose.disc_at();
                assert!(y - r > pose.top() + 12.0, "{shown:?}");
                assert!(x.abs() + r < pose.w / 2.0, "{shown:?}");
                let bottom = pose.words_top() + words + UNDER_WORDS;
                assert!((bottom - (pose.y + pose.h / 2.0)).abs() < 0.01, "{shown:?}");
            }
        }
        let gone = pose(Shown::Gone, 100.0);
        assert!((gone.words_top() - (gone.top() + 48.0)).abs() < 0.01);
    }

    #[test]
    fn the_disc_and_the_bowl_land_on_the_sun_and_the_drop() {
        let landing = Landing {
            x: 10.0,
            y: -20.0,
            w: 1280.0,
            h: 860.0,
            sun_and_drop: Some([(10.0, -3.0, 142.0), (10.0, 123.0, 93.0)]),
        };
        let pose = pose(Shown::Window(landing), 0.0);
        let (x, y, r) = pose.disc_at();
        assert!((x - 10.0).abs() < 0.01 && (y + 3.0).abs() < 0.01 && (r - 142.0).abs() < 0.01);
        assert!((pose.scale * BOWL - 93.0).abs() < 0.01);
    }

    #[test]
    fn it_comes_to_rest_where_it_was_sent() {
        let mut springs = Springs::at(pose(Shown::Ready, 96.0));
        let to = pose(Shown::Icon, 0.0);
        springs.go(to, Feel(0.72, 0.24), false);
        let mut frames = 0;
        while springs.step(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 400, "never rests");
        }
        assert_eq!(springs.now(), to);
    }
}
