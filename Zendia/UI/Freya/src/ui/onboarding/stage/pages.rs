/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The two example sites: a village paper whose article scrolls and opens, and a train timetable that can be sorted.

use skia_safe::{Data, Image, Rect};

use super::look::Look;
use super::motion::{Curve, Fade};
use super::pen::{Align, Ink, Kept, Pen, Role, Run, Type, Words, grey, hex, thin};
use super::play::Act;

/* The paper */

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Leaf {
    #[default]
    Article,
    Steps,
    Bakery,
    Names,
    Clock,
}

impl Leaf {
    pub fn address(self) -> &'static str {
        match self {
            Leaf::Article => "slowvalley.example",
            Leaf::Steps => "slowvalley.example/steps",
            Leaf::Bakery => "slowvalley.example/bakery",
            Leaf::Names => "slowvalley.example/names",
            Leaf::Clock => "slowvalley.example/clock",
        }
    }
}

enum Block {
    Title(&'static str),
    First(&'static [Span]),
    Text(&'static [Span]),
    Head(&'static str),
    List(&'static [(&'static str, &'static str)]),
}

enum Span {
    Plain(&'static str),
    Link(Leaf, &'static str),
}

use Block::{First, Head, List, Text, Title};
use Span::{Link, Plain};

const BACK: &[Span] = &[Link(Leaf::Article, "Back to the village")];

fn blocks(leaf: Leaf) -> &'static [Block] {
    match leaf {
        Leaf::Article => &[
            Title("The village that moved its clocks by hand"),
            First(&[
                Plain("Every evening at dusk, someone climbs "),
                Link(Leaf::Steps, "ninety-one steps"),
                Plain(" to push the hour forward."),
            ]),
            Text(&[
                Plain("The clock lost its motor in a storm and nobody ordered a new one. A list went up at "),
                Link(Leaf::Bakery, "the bakery"),
                Plain(" instead, and it has been full since the first week."),
            ]),
            Text(&[Plain(
                "You get a key, a lamp and a thermos. Children bring their homework up. The baker says the bread has never been on time so often.",
            )]),
            Text(&[Plain(
                "On clear nights the view reaches the coast, and the climb takes twice as long.",
            )]),
            Head("Whose turn it is"),
            Text(&[
                Plain("The list is kept in pencil, so people can swap. Look at "),
                Link(Leaf::Names, "this week’s names"),
                Plain(", or read "),
                Link(Leaf::Clock, "how the clock works"),
                Plain(" before you add yours."),
            ]),
            Text(&[Plain(
                "The old motor is still up there, in a box by the stairs. Nobody has asked for it back.",
            )]),
        ],
        Leaf::Steps => &[
            Title("Ninety-one steps"),
            First(&[Plain("They’re stone, and worn in the middle.")]),
            Text(&[Plain(
                "There’s a rope on the left and a window at step forty. Most people stop there and say it’s for the view.",
            )]),
            Text(BACK),
        ],
        Leaf::Bakery => &[
            Title("The bakery"),
            First(&[Plain("It opens at six, and the list hangs by the door.")]),
            Text(&[Plain(
                "The pencil is on a string. Ask before four and you can climb the same evening.",
            )]),
            Text(BACK),
        ],
        Leaf::Names => &[
            Title("This week’s names"),
            First(&[Plain("In pencil, so you can swap.")]),
            List(&[
                ("Monday", "Inês"),
                ("Tuesday", "Rui and his sister"),
                ("Wednesday", "The school choir"),
                ("Thursday", "The baker"),
                ("Friday", "Nobody yet"),
            ]),
            Text(BACK),
        ],
        Leaf::Clock => &[
            Title("How the clock works"),
            First(&[Plain("The hands turn if you push them. That’s all there is to it.")]),
            Text(&[Plain(
                "The bells don’t need you. They run on a weight, and somebody winds it on Sundays.",
            )]),
            Text(BACK),
        ],
    }
}

/// A link on the page: where it goes, and where its letters are, from the top of the page.
pub struct Linked {
    pub to: Leaf,
    pub places: Vec<Rect>,
}

struct Laid {
    words: Words,
    x: f32,
    y: f32,
    rule: bool,
}

pub struct Sheet {
    laid: Vec<Laid>,
    pub links: Vec<Linked>,
    pub tall: f32,
    hero: f32,
    scale: f32,
}

/// Lays a leaf out for a page this size. Everything it's made of is kept, so doing it again costs little.
pub fn lay_leaf(leaf: Leaf, w: f32, h: f32, look: &Look, kept: &mut Kept) -> Sheet {
    let s = (w / 980.0).clamp(0.62, 1.15);
    let wide = (620.0 * s).min(w - 48.0);
    let left = (w - wide) / 2.0;
    let front = leaf == Leaf::Article;
    let hero = if front { (h * 0.4).round() } else { 0.0 };
    let mut y = if front { hero } else { 44.0 * s };
    let (mut laid, mut links) = (Vec::new(), Vec::new());
    let mut spans = |spans: &[Span], ty: Type, ink: Ink, y: f32, laid: &mut Vec<Laid>, kept: &mut Kept| {
        let mut words = Words::new("", ty, ink).wide(wide);
        words.runs.clear();
        let mut found = Vec::new();
        let mut at = 0;
        for span in spans {
            let (text, to) = match span {
                Plain(text) => (*text, None),
                Link(to, text) => (*text, Some(*to)),
            };
            if let Some(to) = to {
                found.push((to, at, at + text.len()));
            }
            at += text.len();
            words.runs.push(Run {
                text: text.to_string(),
                ink: if to.is_some() { look.text } else { ink },
                weight: ty.weight,
            });
        }
        let tall = kept.measure(&words).1;
        for (to, from, until) in found {
            let places = kept
                .places(&words, from, until)
                .into_iter()
                .map(|place| place.with_offset((left, y)))
                .collect();
            links.push(Linked { to, places });
        }
        laid.push(Laid {
            words,
            x: left,
            y,
            rule: false,
        });
        tall
    };
    for block in blocks(leaf) {
        match block {
            Title(text) => {
                y += 20.3 * s;
                let ty = Type::new(40.0 * s, 600).spacing(-1.2 * s).lead(43.0 * s);
                y += spans(&[Plain(text)], ty, look.text, y, &mut laid, kept);
            }
            First(text) => {
                y += 17.5 * s;
                y += spans(
                    text,
                    Type::new(19.0 * s, 400).lead(27.0 * s),
                    look.text,
                    y,
                    &mut laid,
                    kept,
                );
            }
            Text(text) => {
                y += 10.0 * s;
                y += spans(
                    text,
                    Type::new(16.5 * s, 400).lead(26.0 * s),
                    look.text2,
                    y,
                    &mut laid,
                    kept,
                );
            }
            Head(text) => {
                y += 34.0 * s;
                let ty = Type::new(24.0 * s, 600).spacing(-0.48 * s).lead(30.0 * s);
                y += spans(&[Plain(text)], ty, look.text, y, &mut laid, kept);
            }
            List(rows) => {
                y += 14.0 * s;
                let ty = Type::new(16.5 * s, 400).lead(26.0 * s);
                for (day, who) in *rows {
                    let strong = Type { weight: 600, ..ty };
                    for (text, ty, ink, x) in [
                        (day, strong, look.text, left),
                        (who, ty, look.text2, left + wide * 0.34),
                    ] {
                        laid.push(Laid {
                            words: Words::new(*text, ty, ink),
                            x,
                            y: y + 7.0 * s,
                            rule: x == left,
                        });
                    }
                    y += 40.0 * s;
                }
            }
        }
    }
    Sheet {
        laid,
        links,
        tall: y + 90.0 * s,
        hero,
        scale: s,
    }
}

static HERO: std::sync::Mutex<Option<Image>> = std::sync::Mutex::new(None);

/// The picture over the article: dusk, the clock from close by, and tonight's turn to push the hand forward.
pub fn hero() -> Option<Image> {
    if let Some(cached) = HERO.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(cached);
    }
    let bytes = include_bytes!("../assets/clock.jpg");
    let loaded = Image::from_encoded(Data::new_copy(bytes))?.make_raster_image(None, None)?;
    let mut guard = HERO.lock().unwrap_or_else(|e| e.into_inner());
    Some(guard.get_or_insert(loaded).clone())
}

/// Drops the cached onboarding article hero picture when onboarding closes.
pub fn release_hero() {
    *HERO.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Draws a page of the paper, scrolled `up` px.
pub fn paint_sheet(pen: &Pen, sheet: &Sheet, w: f32, h: f32, up: f32, look: &Look) {
    pen.plate(Rect::from_wh(w, h), 0.0, look.paper);
    if sheet.hero > up
        && let Some(picture) = hero()
    {
        let (pw, ph) = (picture.width() as f32, picture.height() as f32);
        let share = (w / pw).max(sheet.hero / ph);
        let (sw, sh) = (w / share, sheet.hero / share);
        let from = Rect::from_xywh((pw - sw) / 2.0, (ph - sh) * 0.55, sw, sh);
        pen.part(&picture, from, Rect::from_xywh(0.0, -up, w, sheet.hero));
    }
    for each in &sheet.laid {
        let y = each.y - up;
        if y > h {
            break;
        }
        if each.rule {
            let wide = (620.0 * sheet.scale).min(w - 48.0);
            pen.plate(
                Rect::from_xywh(each.x, y - 7.0 * sheet.scale, wide, 1.0),
                0.0,
                look.soft,
            );
        }
        pen.write(&each.words, each.x, y);
    }
    for place in sheet.links.iter().flat_map(|link| &link.places) {
        pen.plate(under(&place.with_offset((0.0, -up)), 1.0), 0.0, look.text);
    }
}

/// The app's own letters for links. J and K aren't among them.
pub const LINK_LETTERS: &str = "asdfghlqweruiopzxcvbnmty";

/// The paper, as it's read: which leaf, how far down, and whether its links have letters on them.
#[derive(Default)]
pub struct Story {
    pub leaf: Leaf,
    pub y: f32,
    pub goal: f32,
    /// Links by their place on the page, with the letter each has.
    pub tags: Vec<(usize, char)>,
    pub end: f32,
}

/// The line under a link.
fn under(place: &Rect, wide: f32) -> Rect {
    Rect::from_xywh(place.left, place.bottom - place.height() * 0.09, place.width(), wide)
}

impl Story {
    pub fn open(&mut self, leaf: Leaf) {
        *self = Self {
            leaf,
            ..Self::default()
        };
    }

    pub fn by(&mut self, px: f32, still: bool) {
        self.goal = (self.goal + px).clamp(0.0, self.end);
        if still {
            self.y = self.goal;
        }
    }

    pub fn step(&mut self, dt: f32) -> bool {
        let far = self.goal - self.y;
        if far.abs() < 0.3 {
            self.y = self.goal;
            return far != 0.0;
        }
        self.y += far * (1.0 - (-dt * 15.0).exp());
        true
    }

    /// The links in view, in reading order.
    pub fn in_view(&self, sheet: &Sheet, h: f32) -> Vec<usize> {
        let seen = |place: &Rect| place.top - self.y > -2.0 && place.bottom - self.y < h + 2.0;
        let links = sheet.links.iter().enumerate();
        links
            .filter(|(_, link)| link.places.first().is_some_and(seen))
            .map(|(index, _)| index)
            .collect()
    }

    /// Draws the page and its links, which can be pressed; and their letters, if they have them.
    pub fn paint(&self, pen: &Pen, sheet: &Sheet, w: f32, h: f32, look: &Look, hot: impl Fn(&Act) -> bool) {
        paint_sheet(pen, sheet, w, h, self.y, look);
        for (index, link) in sheet.links.iter().enumerate() {
            let tag = self.tags.iter().find(|(link, _)| *link == index);
            for (line, place) in link.places.iter().enumerate() {
                let place = place.with_offset((0.0, -self.y));
                if place.bottom < 0.0 || place.top > h {
                    continue;
                }
                if hot(&Act::Link(index)) {
                    pen.plate(under(&place, 2.0), 0.0, look.text);
                }
                if tag.is_some() {
                    pen.edge(place.with_outset((1.0, 1.0)), 3.0, 1.0, thin(hex(0x3d7a1f), 0.55));
                }
                if line == 0 {
                    pen.hit(Act::Link(index), place.with_outset((2.0, 4.0)), 3.0, "Link", Role::Link);
                }
            }
        }
        for (index, letter) in &self.tags {
            let Some(place) = sheet.links.get(*index).and_then(|link| link.places.first()) else {
                continue;
            };
            let words = Words::new(letter.to_string(), Type::mono(11.0, 700).lead(16.0), hex(0xeef5ff));
            let wide = pen.measure(&words).0 + 8.0;
            let area = Rect::from_xywh(place.left + 2.0, place.top - self.y + 2.0, wide, 16.0);
            pen.shadow(area, 4.0, 1.0, 3.0, grey(0.0, 0.4));
            pen.plate(area, 4.0, hex(0x3d7a1f));
            pen.write(&words, area.left + 4.0, area.top);
        }
    }
}

/* The timetable */

pub struct Trip {
    pub from: &'static str,
    pub to: &'static str,
    minutes: u32,
    direct: bool,
    price: u32,
}

pub const TRIPS: [Trip; 5] = [
    Trip {
        from: "08:09",
        to: "11:24",
        minutes: 195,
        direct: true,
        price: 32,
    },
    Trip {
        from: "09:39",
        to: "12:36",
        minutes: 177,
        direct: true,
        price: 27,
    },
    Trip {
        from: "10:22",
        to: "14:31",
        minutes: 249,
        direct: false,
        price: 19,
    },
    Trip {
        from: "13:39",
        to: "16:44",
        minutes: 185,
        direct: true,
        price: 34,
    },
    Trip {
        from: "15:30",
        to: "18:52",
        minutes: 202,
        direct: true,
        price: 29,
    },
];

fn spell(minutes: u32) -> String {
    format!("{} h {:02}", minutes / 60, minutes % 60)
}

/// What the example agent can be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Errand {
    Price,
    Time,
    Direct,
}

impl Errand {
    pub const ALL: [Errand; 3] = [Errand::Price, Errand::Time, Errand::Direct];

    pub fn button(self) -> &'static str {
        match self {
            Errand::Price => "Price",
            Errand::Time => "Travel time",
            Errand::Direct => "Direct",
        }
    }

    pub fn of(text: &str) -> Self {
        let text = text.to_lowercase();
        let any = |words: &[&str]| words.iter().any(|word| text.contains(word));
        if any(&["direct", "change"]) {
            Errand::Direct
        } else if any(&["quick", "fast", "short", "time"]) {
            Errand::Time
        } else {
            Errand::Price
        }
    }

    /// The trips that fit, best first.
    pub fn order(self) -> Vec<usize> {
        let mut fits: Vec<usize> = (0..TRIPS.len())
            .filter(|at| self != Errand::Direct || TRIPS[*at].direct)
            .collect();
        fits.sort_by_key(|at| match self {
            Errand::Time => TRIPS[*at].minutes,
            _ => TRIPS[*at].price,
        });
        fits
    }

    pub fn reply(self) -> String {
        let order = self.order();
        let best = &TRIPS[order[0]];
        match self {
            Errand::Price => {
                let how = if best.direct { "direct" } else { "one change" };
                format!("The {} is the cheapest. €{}, {how}.", best.from, best.price)
            }
            Errand::Time => format!(
                "The {} is the quickest: {}, for €{}.",
                best.from,
                spell(best.minutes),
                best.price
            ),
            Errand::Direct => format!(
                "{} are direct. The {} is the best price, €{}.",
                order.len(),
                best.from,
                best.price
            ),
        }
    }
}

pub struct Timetable {
    /// Each trip's place in the list, on its way there, and how much of it shows.
    places: [Fade; TRIPS.len()],
    lives: [Fade; TRIPS.len()],
    best: Option<usize>,
    pub sorted: Option<Errand>,
    pub pressed: Option<Errand>,
}

impl Default for Timetable {
    fn default() -> Self {
        Self {
            places: std::array::from_fn(|at| Fade::at(at as f32)),
            lives: [Fade::at(1.0); TRIPS.len()],
            best: None,
            sorted: None,
            pressed: None,
        }
    }
}

impl Timetable {
    pub fn sort(&mut self, errand: Errand) {
        let order = errand.order();
        self.best = order.first().copied();
        self.sorted = Some(errand);
        self.pressed = None;
        for at in 0..TRIPS.len() {
            let place = order.iter().position(|each| *each == at);
            if let Some(place) = place {
                let now = self.places[at].v();
                self.places[at] = Fade::between(now, place as f32, 0.6, 0.0, Curve::Out);
            }
            self.lives[at].go(if place.is_some() { 1.0 } else { 0.0 }, 0.3, 0.0);
        }
    }

    pub fn step(&mut self, dt: f32, still: bool) -> bool {
        let mut moving = false;
        for fade in self.places.iter_mut().chain(&mut self.lives) {
            if still {
                fade.finish();
            }
            moving |= fade.step(dt);
        }
        moving
    }

    /// `free` is how much of the page's width isn't under the agent's panel.
    pub fn paint(&self, pen: &Pen, w: f32, h: f32, free: f32, window: (f32, f32), look: &Look) {
        pen.plate(Rect::from_wh(w, h), 0.0, look.paper);
        let (narrow, tall) = (window.0 < 700.0, window.1);
        let edge = if narrow {
            14.0
        } else {
            (window.0 * 0.04).clamp(20.0, 56.0)
        };
        let (top, title, row, high, corner, size) = if tall <= 710.0 {
            (16.0, 24.0, 42.0, 37.0, 11.0, 14.0)
        } else if narrow {
            (22.0, 27.0, 60.0, 52.0, 14.0, 13.5)
        } else if tall <= 800.0 {
            (26.0, 36.0, 56.0, 49.0, 14.0, 15.0)
        } else {
            (34.0, 36.0, 72.0, 64.0, 14.0, 16.0)
        };
        let short = tall <= 710.0;
        let wide = free.min(940.0) - 2.0 * edge;
        let heading = Words::new(
            "Lisbon to Porto",
            Type::new(title, 600).spacing(-0.035 * title).lead(title * 1.1),
            look.text,
        );
        pen.write(&heading, edge, top);
        let mut y = top + title * 1.1 + if short { 2.0 } else { 6.0 };
        let about = Words::new(
            "Friday, one adult. An example timetable.",
            Type::new(15.0, 400).lead(21.75),
            look.text2,
        );
        pen.write(&about, edge, y);
        y += 21.75 + if short { 9.0 } else { 20.0 };
        let high_button = if short { 30.0 } else { 36.0 };
        let mut x = edge;
        for errand in Errand::ALL {
            let on = pen.ease(
                ("filter", errand),
                if self.sorted == Some(errand) { 1.0 } else { 0.0 },
                0.2,
            );
            let down = pen.ease(
                ("filter down", errand),
                if self.pressed == Some(errand) { 1.0 } else { 0.0 },
                0.16,
            );
            let ink = super::pen::blend(look.text, look.paper, on);
            let words = Words::new(errand.button(), Type::new(15.0, 500), ink);
            let area = Rect::from_xywh(x, y, pen.measure(&words).0 + 30.0, high_button);
            pen.scaled(area.center_x(), area.center_y(), 1.0 - 0.07 * down, || {
                pen.plate(area, 10.0, super::pen::blend(look.soft, look.text, on));
                pen.line(&words, area.left + 15.0, area.center_y());
            });
            x = area.right + 8.0;
        }
        y += high_button + if short { 9.0 } else { 14.0 };
        let pad = if narrow { 11.0 } else { 20.0 };
        let last = if narrow { 40.0 } else { 60.0 };
        let shares = if narrow { [1.6, 0.9, 0.9] } else { [1.5, 1.0, 1.0] };
        let part = (wide - 2.0 * pad - last) / shares.iter().sum::<f32>();
        for (at, trip) in TRIPS.iter().enumerate() {
            let life = self.lives[at].v();
            let area = Rect::from_xywh(edge, y + self.places[at].v() * row, wide, high);
            pen.faded(life, area.with_outset((4.0, 4.0)), || {
                pen.scaled(area.center_x(), area.center_y(), 0.96 + 0.04 * life, || {
                    pen.plate(area, corner, look.soft);
                    if self.best == Some(at) {
                        pen.edge(area, corner, 2.5, look.line);
                    }
                    let middle = area.center_y();
                    let mut x = area.left + pad;
                    let cells = [
                        (format!("{} to {}", trip.from, trip.to), 600, look.text),
                        (spell(trip.minutes), 400, look.text2),
                        (
                            if trip.direct { "Direct" } else { "1 change" }.to_string(),
                            400,
                            look.text2,
                        ),
                    ];
                    for ((text, weight, ink), share) in cells.into_iter().zip(shares) {
                        pen.fading(
                            &Words::new(text, Type::new(size, weight), ink),
                            x,
                            middle,
                            part * share - 6.0,
                        );
                        x += part * share;
                    }
                    let price = Words::new(format!("€{}", trip.price), Type::new(size + 2.0, 600), look.text)
                        .align(Align::Right);
                    pen.line(&price, area.right - pad, middle);
                });
            });
        }
    }
}

/// The page that comes beside another when the window is split.
pub fn paint_notes(pen: &Pen, w: f32, h: f32, look: &Look) {
    pen.plate(Rect::from_wh(w, h), 0.0, look.paper);
    pen.write(
        &Words::new("Notes", Type::new(34.0, 600).spacing(-1.0), look.text),
        40.0,
        40.0,
    );
    let mut y = 100.0;
    for text in [
        "Ninety-one steps, one lamp.",
        "Ask the baker about the list.",
        "Which nights can you see the coast?",
    ] {
        let words = Words::new(text, Type::new(17.0, 400).lead(26.0), look.text2).wide(w - 80.0);
        y += pen.write(&words, 40.0, y).1 + 10.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agent_finds_what_was_asked_for() {
        assert_eq!(Errand::of("Find me the cheapest train"), Errand::Price);
        assert_eq!(Errand::of("which one is quickest?"), Errand::Time);
        assert_eq!(Errand::of("no changes please"), Errand::Direct);
        assert_eq!(Errand::Price.reply(), "The 10:22 is the cheapest. €19, one change.");
        assert_eq!(Errand::Time.reply(), "The 09:39 is the quickest: 2 h 57, for €27.");
        assert_eq!(
            Errand::Direct.reply(),
            "4 are direct. The 09:39 is the best price, €27."
        );
    }

    #[test]
    fn every_trip_takes_as_long_as_it_says() {
        let minutes = |clock: &str| {
            let (h, m) = clock.split_once(':').expect("a clock");
            h.parse::<u32>().expect("hours") * 60 + m.parse::<u32>().expect("minutes")
        };
        for trip in &TRIPS {
            assert_eq!(minutes(trip.to) - minutes(trip.from), trip.minutes);
        }
    }

    #[test]
    fn a_page_has_a_letter_for_every_link_and_never_j_or_k() {
        let mut kept = Kept::default();
        let sheet = lay_leaf(Leaf::Article, 900.0, 700.0, &Look::at(1.0), &mut kept);
        assert_eq!(sheet.links.len(), 4);
        assert!(sheet.links.iter().all(|link| !link.places.is_empty()));
        assert!(LINK_LETTERS.chars().count() >= sheet.links.len());
        assert!(!LINK_LETTERS.contains(['j', 'k']));
        assert!(sheet.tall > 700.0, "it's long enough to scroll");
    }
}
