/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The colours of what's written on the glass, by day and by night.

use super::pen::{Ink, blend, grey, hex};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub ink: Ink,
    pub ink2: Ink,
    /// What's said in the open sky, under the title.
    pub said: Ink,
    /// Plates on glass, the fainter one and the stronger.
    pub well: Ink,
    pub well2: Ink,
    pub solid: Ink,
    pub on_solid: Ink,
    pub paper: Ink,
    pub text: Ink,
    pub text2: Ink,
    pub soft: Ink,
    /// The brand's green as a line, readable on this paper.
    pub line: Ink,
    pub key: Ink,
    pub group: Ink,
}

/// The brand's green. Only on what's current or chosen.
pub const GO: Ink = hex(0xc3e88d);
pub const ON_GO: Ink = hex(0x16210a);

const DAY: Look = Look {
    ink: hex(0x1d192b),
    ink2: hex(0x463f5a),
    said: hex(0x3a344c),
    well: [30.0 / 255.0, 20.0 / 255.0, 60.0 / 255.0, 0.075],
    well2: grey(1.0, 0.62),
    solid: hex(0x1d192b),
    on_solid: hex(0xfcfaff),
    paper: hex(0xffffff),
    text: hex(0x1c1a24),
    text2: hex(0x5e5a6c),
    soft: hex(0xf3f1f7),
    line: hex(0x4b9128),
    key: hex(0x8a4500),
    group: hex(0x6432bd),
};

const NIGHT: Look = Look {
    ink: hex(0xfbf8ff),
    ink2: hex(0xddd5ea),
    said: hex(0xf1ebf9),
    well: grey(1.0, 0.1),
    well2: grey(1.0, 0.18),
    solid: hex(0xfcfaff),
    on_solid: hex(0x1d1a28),
    paper: hex(0x17161f),
    text: hex(0xeeebf6),
    text2: hex(0xa9a4ba),
    soft: hex(0x22202d),
    line: GO,
    key: hex(0xffab87),
    group: hex(0xd0b3ff),
};

impl Look {
    /// `day` runs from 0 (night) to 1.
    pub fn at(day: f32) -> Self {
        if day <= 0.0 {
            return NIGHT;
        }
        if day >= 1.0 {
            return DAY;
        }
        let mix = |pick: fn(&Look) -> Ink| blend(pick(&NIGHT), pick(&DAY), day);
        Look {
            ink: mix(|look| look.ink),
            ink2: mix(|look| look.ink2),
            said: mix(|look| look.said),
            well: mix(|look| look.well),
            well2: mix(|look| look.well2),
            solid: mix(|look| look.solid),
            on_solid: mix(|look| look.on_solid),
            paper: mix(|look| look.paper),
            text: mix(|look| look.text),
            text2: mix(|look| look.text2),
            soft: mix(|look| look.soft),
            line: mix(|look| look.line),
            key: mix(|look| look.key),
            group: mix(|look| look.group),
        }
    }
}
