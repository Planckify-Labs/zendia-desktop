/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What is written under the bowl: a few lines, one under the other, each in the middle of the tile.

use crate::draw::Inks;
use crate::play::{Act, Hit, Play, Role};
use crate::scene::TILE;
use skia_safe::Rect;
use zendia::ui::onboarding::stage::pen::{Align, Ink, Kept, Pen, Type, Words, blend};

/// How wide the lines may be.
const WIDE: f32 = TILE - 2.0 * 28.0;
const PILL: f32 = 44.0;
const ROW: f32 = 68.0;
const TILES: f32 = 124.0;
const BETWEEN: f32 = 10.0;
const PLATE: f32 = 20.0;

/// One of a page's squares or rows: what it does, its icon, whether it is on (if it can be), and its two lines.
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    act: Act,
    icon: &'static str,
    on: Option<bool>,
    name: String,
    said: String,
}

#[derive(Clone, Debug, PartialEq)]
enum What {
    Text {
        text: String,
        size: f32,
        lead: f32,
        weight: i32,
        spacing: f32,
        soft: bool,
    },
    Percent(u32),
    Pill {
        act: Act,
        text: String,
        opens: Option<bool>,
    },
    Tiles([Plate; 2]),
    Row(Plate),
    Link {
        act: Act,
        text: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    /// Over it.
    gap: f32,
    what: What,
    /// Whether it is only there while the options are open.
    drawer: bool,
}

impl Item {
    fn new(gap: f32, what: What) -> Self {
        Self {
            gap,
            what,
            drawer: false,
        }
    }

    fn words(gap: f32, text: impl Into<String>, size: f32, lead: f32, weight: i32, spacing: f32) -> Self {
        let text = text.into();
        Self::new(
            gap,
            What::Text {
                text,
                size,
                lead,
                weight,
                spacing,
                soft: false,
            },
        )
    }

    fn soft(mut self) -> Self {
        if let What::Text { soft, .. } = &mut self.what {
            *soft = true;
        }
        self
    }

    pub fn name(text: &str) -> Self {
        Self::words(0.0, text, 30.0, 36.0, 600, -0.7)
    }

    pub fn title(text: impl Into<String>) -> Self {
        Self::words(0.0, text, 28.0, 34.0, 600, -0.6)
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::words(6.0, text, 15.0, 22.0, 400, 0.0).soft()
    }

    pub fn doing(text: impl Into<String>) -> Self {
        Self::words(4.0, text, 15.0, 22.0, 500, 0.0)
    }

    pub fn small(gap: f32, text: &str) -> Self {
        Self::words(gap, text, 13.0, 20.0, 400, 0.0).soft()
    }

    pub fn percent(share: u32) -> Self {
        Self::new(0.0, What::Percent(share))
    }

    pub fn pill(gap: f32, act: Act, text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new(gap, What::Pill { act, text, opens: None })
    }

    /// The pill opens the drawer, which is `open`.
    pub fn opens(mut self, open: bool) -> Self {
        if let What::Pill { opens, .. } = &mut self.what {
            *opens = Some(open);
        }
        self
    }

    /// Two squares side by side, in the drawer.
    pub fn tiles(gap: f32, plates: [(Act, &'static str, Option<bool>, String, String); 2]) -> Self {
        let plates = plates.map(|(act, icon, on, name, said)| Plate {
            act,
            icon,
            on,
            name,
            said,
        });
        Self {
            drawer: true,
            ..Self::new(gap, What::Tiles(plates))
        }
    }

    pub fn row(
        act: Act,
        icon: &'static str,
        on: Option<bool>,
        name: impl Into<String>,
        said: impl Into<String>,
    ) -> Self {
        Self::new(
            16.0,
            What::Row(Plate {
                act,
                icon,
                on,
                name: name.into(),
                said: said.into(),
            }),
        )
    }

    pub fn link(gap: f32, act: Act, text: &str) -> Self {
        Self {
            drawer: true,
            ..Self::new(gap, What::Link { act, text: text.into() })
        }
    }

    fn height(&self, kept: &mut Kept) -> f32 {
        match &self.what {
            What::Text { .. } => {
                let words = self.laid([0.0; 4], [0.0; 4]);
                words.map_or(0.0, |words| kept.measure(&words).1)
            }
            What::Percent(_) => 48.0,
            What::Pill { .. } => PILL,
            What::Tiles(_) => TILES,
            What::Row(_) => ROW,
            What::Link { .. } => 20.0,
        }
    }

    fn laid(&self, ink: Ink, faint: Ink) -> Option<Words> {
        let What::Text {
            text,
            size,
            lead,
            weight,
            spacing,
            soft,
        } = &self.what
        else {
            return None;
        };
        let ty = Type::new(*size, *weight).lead(*lead).spacing(*spacing);
        let words = Words::new(text.clone(), ty, if *soft { faint } else { ink });
        Some(words.wide(WIDE).align(Align::Middle).even())
    }
}

/// What is on the tile in one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    items: Vec<Item>,
    /// What is written on the disc.
    pub disc: Option<String>,
    /// Whether that is higher than the disc's middle, for the bowl covers its lower half.
    pub raised: bool,
}

impl Page {
    pub fn new(items: Vec<Item>) -> Self {
        Self {
            items,
            ..Self::default()
        }
    }

    pub fn disc(mut self, text: impl Into<String>) -> Self {
        self.disc = Some(text.into());
        self
    }

    pub fn raised(mut self) -> Self {
        self.raised = true;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn height(&self, kept: &mut Kept, open: bool) -> f32 {
        self.items
            .iter()
            .filter(|item| open || !item.drawer)
            .map(|item| item.gap + item.height(kept))
            .sum()
    }

    /// Its text, read out.
    pub fn said(&self) -> String {
        let texts: Vec<&str> = self
            .items
            .iter()
            .filter_map(|item| match &item.what {
                What::Text { text, .. } => Some(text.trim_end_matches('.')),
                _ => None,
            })
            .collect();
        texts.join(". ")
    }

    /// Writes it with its top at `top`. `live` while it can be pressed.
    pub fn draw(&self, pen: &Pen, play: &Play, inks: &Inks, top: f32, live: bool, hits: &mut Vec<Hit>) {
        let drawer = play.drawer.v();
        let mut y = top;
        for item in &self.items {
            if item.drawer && drawer <= 0.0 {
                continue;
            }
            y += item.gap;
            let tall = pen.with_kept(|kept| item.height(kept));
            // While the drawer closes, what is in it shows but no longer answers.
            let answers = live && (!item.drawer || play.options_open());
            let mut draw = || item.draw(pen, play, inks, y, answers.then_some(&mut *hits));
            if item.drawer {
                let area = Rect::from_xywh(-TILE / 2.0, y - 4.0, TILE, tall + 8.0);
                pen.faded(drawer, area, draw);
            } else {
                draw();
            }
            y += tall;
        }
    }
}

impl Item {
    fn draw(&self, pen: &Pen, play: &Play, inks: &Inks, y: f32, hits: Option<&mut Vec<Hit>>) {
        let mut found = Vec::new();
        match &self.what {
            What::Text { .. } => {
                if let Some(words) = self.laid(inks.ink, inks.soft) {
                    pen.centred(&words, 0.0, y);
                }
            }
            What::Percent(share) => draw_percent(pen, *share, inks.ink, y),
            What::Pill { act, text, opens } => {
                let ty = Type::new(14.0, 500).lead(20.0);
                let words = Words::new(text.clone(), ty, inks.ink);
                let (before, after) = if opens.is_some() { (18.0, 38.0) } else { (22.0, 22.0) };
                let room = WIDE - before - after;
                let long = pen.exact(&words).ceil();
                let wide = long.min(room) + before + after;
                let area = Rect::from_xywh(-wide / 2.0, y, wide, PILL);
                pen.plate(area, PILL / 2.0, plate_ink(pen, play, inks, *act));
                pen.fading(&words, area.left + before, area.center_y(), room);
                if let Some(open) = opens {
                    let turned = pen.ease("chevron", if *open { 1.0 } else { 0.0 }, 0.25);
                    let (x, y) = (area.right - 22.0, area.center_y());
                    let save = pen.canvas.save();
                    pen.canvas.rotate(180.0 * turned, Some((x, y).into()));
                    pen.icon("chevron-down", 16.0, x, y, inks.ink);
                    pen.canvas.restore_to_count(save);
                }
                let role = opens.map_or(Role::Button, Role::Opener);
                found.push(hit(*act, area, PILL / 2.0, text.clone(), role));
            }
            What::Tiles(plates) => {
                let wide = (WIDE - BETWEEN) / 2.0;
                for (index, plate) in plates.iter().enumerate() {
                    let left = -WIDE / 2.0 + (wide + BETWEEN) * index as f32;
                    let area = Rect::from_xywh(left, y, wide, TILES);
                    pen.plate(area, PLATE, plate_ink(pen, play, inks, plate.act));
                    plate.draw_icon(pen, inks, left + 34.0, y + 34.0);
                    plate.draw_words(pen, inks, left + 14.0, area.bottom - 14.0 - 38.0, wide - 28.0);
                    found.push(plate.hit(area));
                }
            }
            What::Row(plate) => {
                let area = Rect::from_xywh(-WIDE / 2.0, y, WIDE, ROW);
                pen.plate(area, PLATE, plate_ink(pen, play, inks, plate.act));
                plate.draw_icon(pen, inks, area.left + 34.0, area.center_y());
                let goes_on = plate.on.is_none();
                let room = WIDE - 66.0 - if goes_on { 44.0 } else { 16.0 };
                plate.draw_words(pen, inks, area.left + 66.0, area.center_y() - 19.0, room);
                if goes_on {
                    pen.icon("chevron-right", 16.0, area.right - 24.0, area.center_y(), inks.ink);
                }
                found.push(plate.hit(area));
            }
            What::Link { act, text } => {
                let words = Words::new(text.clone(), Type::new(13.0, 400).lead(20.0), inks.soft);
                let wide = pen.exact(&words);
                pen.write(&words, -wide / 2.0, y);
                let lit = pen.ease(
                    ("link", act),
                    if play.hovered() == Some(*act) { 1.0 } else { 0.0 },
                    0.12,
                );
                let line = blend(inks.soft, inks.ink, lit);
                pen.plate(Rect::from_xywh(-wide / 2.0, y + 17.0, wide, 1.0), 0.0, line);
                // Taller than it looks, to be easy to press.
                let area = Rect::from_xywh(-wide / 2.0 - 8.0, y - 7.0, wide + 16.0, 34.0);
                found.push(hit(*act, area, 10.0, text.clone(), Role::Link));
            }
        }
        if let Some(hits) = hits {
            hits.append(&mut found);
        }
    }
}

impl Plate {
    fn draw_icon(&self, pen: &Pen, inks: &Inks, x: f32, y: f32) {
        let on = match self.on {
            Some(on) => pen.ease(("on", self.act), if on { 1.0 } else { 0.0 }, 0.18),
            None => 0.0,
        };
        pen.circle(x, y, 20.0, blend(inks.deep, inks.on, on));
        pen.icon(self.icon, 20.0, x, y, if on > 0.5 { inks.on_ink } else { inks.ink });
    }

    fn draw_words(&self, pen: &Pen, inks: &Inks, x: f32, y: f32, room: f32) {
        let name = Words::new(self.name.clone(), Type::new(15.0, 600).lead(20.0), inks.ink);
        let said = Words::new(self.said.clone(), Type::new(13.0, 400).lead(18.0), inks.soft);
        pen.fading(&name, x, y + 10.0, room);
        pen.fading(&said, x, y + 29.0, room);
    }

    fn hit(&self, area: Rect) -> Hit {
        let role = self.on.map_or(Role::Button, Role::Toggle);
        hit(self.act, area, PLATE, format!("{}, {}", self.name, self.said), role)
    }
}

fn hit(act: Act, area: Rect, radius: f32, label: String, role: Role) -> Hit {
    Hit {
        act,
        left: area.left,
        top: area.top,
        width: area.width(),
        height: area.height(),
        radius,
        label,
        role,
    }
}

fn plate_ink(pen: &Pen, play: &Play, inks: &Inks, act: Act) -> Ink {
    let to = if play.pressed == Some(act) {
        1.0
    } else if play.hovered() == Some(act) {
        0.6
    } else {
        0.0
    };
    blend(inks.plate, inks.held, pen.ease(("plate", act), to, 0.12))
}

/// The digits stand still while they change: each has the room of a zero.
fn draw_percent(pen: &Pen, share: u32, ink: Ink, y: f32) {
    let ty = Type::new(44.0, 600).lead(48.0).spacing(-1.6);
    let words = |text: String| Words::new(text, ty, ink);
    let (each, sign) = (pen.exact(&words("0".into())), pen.exact(&words("%".into())));
    let digits = share.to_string();
    let mut x = -(each * digits.len() as f32 + sign) / 2.0;
    for digit in digits.chars() {
        let digit = words(digit.into());
        pen.write(&digit, x + (each - pen.exact(&digit)) / 2.0, y);
        x += each;
    }
    pen.write(&words("%".into()), x, y);
}
