/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The browser the drop turns into, laid out as the real one is: sidebar, tiles, rows, and the page in its glass
//! window. It's a picture of it; the real window takes over at the end.

use skia_safe::Rect;

use super::ads::Wiping;
use super::facts::{Facts, Site, Thing, WindowButton};
use super::look::Look;
use super::motion::{Curve, Fade, Feel, Goal, Piece};
use super::pages::{Leaf, Sheet, Story, Timetable, lay_leaf, paint_notes, paint_sheet};
use super::pen::{Align, Hit, Pen, Role, Type, Words, blend, colour, grey, hex, thin};
use super::play::{Act, NARROW, Play, Stage, Step};

/// The app's own sidebar width, and the gap round the window.
pub const SIDE: f32 = 206.0;
pub const GAP: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    /// The paper's article: as the web sends it, until the ads are wiped off.
    Article,
    /// The same article, that scrolls and opens.
    Reading,
    Trains,
}

/// An open page's row in the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Valley,
    Trains,
}

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Tab::Valley => "The slow valley",
            Tab::Trains => "Lisbon to Porto",
        }
    }
}

pub struct Folder {
    pub name: String,
    rise: Fade,
}

pub struct Tile {
    /// Which of the sites.
    pub site: usize,
    /// Its mark shows once its bubble has arrived.
    pub there: Fade,
}

/// Where everything in the sidebar stands, on the stage.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub bar: Rect,
    pub address: Rect,
    pub tiles: Vec<Rect>,
    pub space: Rect,
    pub folders: Vec<Rect>,
    folders_clip: Rect,
    line: f32,
    new: Rect,
    tabs: Vec<Rect>,
    pub feet: Rect,
}

pub struct Window {
    /// The glass, the sidebar on it, and the page.
    pub win: Piece,
    pub side: Piece,
    pub page: Piece,
    pub second: Option<Piece>,
    second_leaves: bool,
    /// 0 while the sidebar is a loose piece of glass, 1 once it's a window's.
    pub glass: Fade,
    /// How much of the sidebar's writing shows.
    pub side_life: Fade,
    pub life: Fade,
    pub on_left: bool,
    pub compact: bool,
    /// Ground left open below the window, for what's said about it.
    pub room: f32,
    pub name: String,
    pub address: String,
    pub tabs: Vec<Tab>,
    pub kind: Option<Page>,
    pub folders: Vec<Folder>,
    pub spaces: usize,
    pub tiles: Vec<Tile>,
    arrive: [Fade; 5],
    pub chat: bool,
    pub story: Story,
    pub trains: Timetable,
    /// How much the page shows that an agent is using it, and in which colour.
    pub at_work: Fade,
    pub accent: [f32; 3],
    /// How much of the page's width the agent's panel takes.
    pub panel: f32,
    /// How wide the sidebar is.
    wide: f32,
    /// The colours of the window's buttons.
    buttons: [[f32; 3]; 3],
}

/// How wide the sidebar's glass is on the stage: as wide as the browser's, unless that's folded up.
pub fn side_wide(facts: &Facts) -> f32 {
    facts.sidebar.wide.clamp(SIDE, SIDE * 1.5)
}

impl Window {
    pub fn new(from: Goal, w: f32, h: f32, name: String, facts: &Facts) -> Self {
        let wide = side_wide(facts);
        let on_left = !facts.sidebar.right;
        Self {
            win: Piece::new(from, Feel(0.75, 0.08)),
            side: Piece::new(Goal::new(from.x, h / 2.0, wide, h - 24.0, 0.0), Feel(0.6, 0.06)),
            page: Piece::new(Self::page_away(w, h, on_left), Feel(0.75, 0.1)),
            second: None,
            second_leaves: false,
            glass: Fade::at(0.0),
            side_life: Fade::at(0.0),
            life: Fade::at(1.0),
            on_left,
            compact: false,
            room: 0.0,
            name,
            address: "New Tab".into(),
            tabs: Vec::new(),
            kind: None,
            folders: Vec::new(),
            spaces: 0,
            tiles: Vec::new(),
            arrive: [Fade::at(1.0); 5],
            chat: false,
            story: Story::default(),
            trains: Timetable::default(),
            at_work: Fade::at(0.0),
            accent: [0.85, 0.47, 0.34],
            panel: 0.0,
            wide,
            buttons: facts.sidebar.buttons,
        }
    }

    /// Where the page waits: past the edge the sidebar isn't at.
    fn page_away(w: f32, h: f32, on_left: bool) -> Goal {
        Goal::new(if on_left { w * 1.6 } else { w * -0.6 }, h / 2.0, 300.0, h * 0.7, 8.0)
    }

    pub fn shown(&mut self, shown: bool) {
        let to = if shown { 1.0 } else { 0.0 };
        self.life.go(to, if shown { 0.9 } else { 0.3 }, 0.0);
        self.side_life.go(to, 0.3, 0.0);
    }

    /// Its parts come up one after the other.
    pub fn arrives(&mut self) {
        self.arrive = std::array::from_fn(|at| Fade::between(0.0, 1.0, 0.5, 0.05 * at as f32, Curve::Out));
        self.side_life.go(1.0, 0.3, 0.0);
    }

    pub fn add_folders(&mut self, names: &[String]) {
        for (at, name) in names.iter().enumerate() {
            if self.folders.iter().any(|folder| &folder.name == name) {
                continue;
            }
            self.folders.push(Folder {
                name: name.clone(),
                rise: Fade::between(0.0, 1.0, 0.5, 0.07 * at as f32, Curve::Out),
            });
        }
    }

    pub fn add_tile(&mut self, site: usize, there: bool) {
        self.tiles.push(Tile {
            site,
            there: Fade::at(if there { 1.0 } else { 0.0 }),
        });
    }

    pub fn show(&mut self, kind: Page) {
        self.kind = Some(kind);
        let (address, tabs) = match kind {
            Page::Article => (Leaf::Article.address(), vec![Tab::Valley]),
            Page::Reading => (self.story.leaf.address(), vec![Tab::Valley]),
            Page::Trains => ("trains.example", vec![Tab::Trains, Tab::Valley]),
        };
        self.address = address.into();
        self.tabs = tabs;
    }

    pub fn split(&mut self, w: f32, h: f32) {
        if self.second.is_some() && !self.second_leaves {
            self.second_leaves = true;
        } else {
            self.second_leaves = false;
            self.second = Some(Piece::new(
                Goal::new(w * 1.5, h / 2.0, 300.0, h - 40.0, 8.0),
                Feel(0.6, 0.1),
            ));
        }
    }

    pub fn is_split(&self) -> bool {
        self.second.is_some() && !self.second_leaves
    }

    pub fn step(&mut self, dt: f32, still: bool) -> bool {
        let mut moving = false;
        for piece in [&mut self.win, &mut self.side, &mut self.page]
            .into_iter()
            .chain(&mut self.second)
        {
            moving |= piece.step(dt, still);
        }
        if self.second_leaves
            && let Some(second) = &self.second
            && second.now().left() >= second.aim().left() - 40.0
        {
            self.second = None;
            self.second_leaves = false;
        }
        let fades = [&mut self.glass, &mut self.side_life, &mut self.life, &mut self.at_work]
            .into_iter()
            .chain(&mut self.arrive)
            .chain(self.folders.iter_mut().map(|folder| &mut folder.rise))
            .chain(self.tiles.iter_mut().map(|tile| &mut tile.there));
        for fade in fades {
            if still {
                fade.finish();
            }
            moving |= fade.step(dt);
        }
        moving | self.trains.step(dt, still) | self.story.step(dt)
    }

    /// Where the window, the sidebar and the pages belong.
    pub fn boxes(&self, w: f32, all: f32) -> [Goal; 4] {
        let h = all - self.room;
        let side = if self.compact || w < NARROW { 0.0 } else { self.wide };
        let edge = GAP + 8.0;
        let (left, right) = if self.on_left {
            (edge + side, edge)
        } else {
            (edge, edge + side)
        };
        let wide = w - left - right;
        let half = if self.is_split() { (wide - 8.0) / 2.0 } else { wide };
        let side_x = match (self.on_left, side > 0.0) {
            (true, true) => GAP + 6.0 + self.wide / 2.0,
            (true, false) => -self.wide,
            (false, true) => w - GAP - 6.0 - self.wide / 2.0,
            (false, false) => w + self.wide,
        };
        let second = if self.second_leaves {
            w * 1.5
        } else {
            left + half + 8.0 + half / 2.0
        };
        [
            Goal::new(w / 2.0, h / 2.0, w - GAP * 2.0, h - GAP * 2.0, 16.0),
            Goal::new(side_x, h / 2.0, self.wide, h - GAP * 2.0 - 12.0, 0.0),
            Goal::new(left + half / 2.0, h / 2.0, half, h - edge * 2.0, 8.0),
            Goal::new(second, h / 2.0, half, h - edge * 2.0, 8.0),
        ]
    }

    /// Where the page will be, once everything has arrived.
    pub fn page_box(&self, w: f32, h: f32) -> Goal {
        self.boxes(w, h)[2]
    }

    pub fn sheet(&self, pen: &Pen, w: f32, h: f32, look: &Look) -> Sheet {
        pen.with_kept(|kept| lay_leaf(self.story.leaf, w, h, look, kept))
    }

    /// Where everything in the sidebar stands. A narrow window has it as a strip along the bottom.
    pub fn places(&self, low: bool) -> Places {
        let mut places = Places::default();
        if low {
            let strip = self.win.now();
            let (left, top) = (strip.left() + 8.0, strip.top() + (strip.h - 70.0) / 2.0);
            let wide = strip.w - 16.0;
            places.space = Rect::from_xywh(left, top, wide * 0.4, 30.0);
            let mut x = left + wide * 0.4 + 10.0;
            for _ in &self.folders {
                places.folders.push(Rect::from_xywh(x, top + 1.0, 96.0, 28.0));
                x += 101.0;
            }
            places.folders_clip = Rect::from_xywh(left + wide * 0.4 + 10.0, top, wide * 0.6 - 10.0, 30.0);
            let each = (wide - 8.0 * 5.0) / 9.0;
            for at in 0..self.tiles.len() {
                places
                    .tiles
                    .push(Rect::from_xywh(left + at as f32 * (each + 5.0), top + 34.0, each, 34.0));
            }
            places.address = places.space;
            places.feet = places.space;
            return places;
        }
        let side = self.side.now();
        let short = side.h <= 672.0;
        let gap = if short { 6.0 } else { 9.0 };
        let (left, wide) = (side.left() + 6.0, side.w - 14.0);
        let (top, bottom) = (side.top() + 4.0, side.bottom() - 2.0);
        places.feet = Rect::from_xywh(left, bottom - 34.0, wide, 34.0);
        let mut y = top;
        let mut take = |tall: f32| {
            let area = Rect::from_xywh(left, y, wide, tall);
            y += tall + gap;
            area
        };
        places.bar = take(26.0);
        places.address = take(if short { 34.0 } else { 38.0 });
        if !self.tiles.is_empty() {
            let each = if short { 36.0 } else { 46.0 };
            // As many in a row as the app has: one or two take all of it.
            let in_row = self.tiles.len().min(3);
            let rows = self.tiles.len().div_ceil(in_row) as f32;
            let area = take(rows * each + (rows - 1.0) * 5.0);
            let across = (wide - 5.0 * (in_row as f32 - 1.0)) / in_row as f32;
            for at in 0..self.tiles.len() {
                let (column, row) = ((at % in_row) as f32, (at / in_row) as f32);
                places.tiles.push(Rect::from_xywh(
                    left + column * (across + 5.0),
                    area.top + row * (each + 5.0),
                    across,
                    each,
                ));
            }
        }
        places.space = take(25.0);
        let row = if short { 31.0 } else { 36.0 };
        if !self.folders.is_empty() {
            let count = self.folders.len() as f32;
            let whole = count * 38.0 + (count - 1.0) * 5.0;
            let below = 1.0 + 4.0 + 2.0 * gap + (row + gap) * (1 + self.tabs.len()) as f32;
            let free = (places.feet.top - gap - below - places.space.bottom - gap).max(0.0);
            places.folders_clip = take(whole.min(free));
            for at in 0..self.folders.len() {
                let y = places.folders_clip.top + at as f32 * 43.0;
                places.folders.push(Rect::from_xywh(left, y, wide, 38.0));
            }
        }
        places.line = take(5.0).center_y();
        places.new = take(row);
        for _ in &self.tabs {
            places.tabs.push(take(row));
        }
        places
    }

    /// Where a thing from another browser lands.
    pub fn spot(&self, thing: Thing, low: bool) -> (f32, f32) {
        let places = self.places(low);
        if low {
            return (places.space.left + 40.0, places.space.center_y());
        }
        match thing {
            Thing::Bookmarks => (places.space.left + 70.0, places.space.center_y() + 34.0),
            Thing::Spaces => (self.foot(places.feet, 155.5), places.feet.center_y()),
            Thing::Passwords => (places.address.left + 19.0, places.address.center_y()),
            _ => (places.address.left + 76.0, places.address.center_y()),
        }
    }

    pub fn paint_side(
        &self,
        pen: &Pen,
        sites: &[Site],
        picking: bool,
        low: bool,
        look: &Look,
        hot: impl Fn(&Act) -> bool,
    ) {
        let life = self.side_life.v();
        if life <= 0.0 {
            return;
        }
        let places = self.places(low);
        let side = if low { self.win.now() } else { self.side.now() };
        let area = Rect::from_xywh(side.left(), side.top(), side.w, side.h);
        pen.faded(life, area, || {
            if !low {
                self.arrive(pen, 0, places.bar, || self.paint_bar(pen, places.bar, look));
                self.arrive(pen, 1, places.address, || self.paint_address(pen, places.address, look));
            }
            for ((at, tile), area) in self.tiles.iter().enumerate().zip(&places.tiles) {
                self.paint_tile(pen, at, tile, *area, sites, picking, low, look, &hot);
            }
            let row = Type::app(13.5, 500);
            self.arrive(pen, 2, places.space, || {
                let words = Words::new(self.name.clone(), Type::app(14.0, 600), look.ink);
                pen.fading(
                    &words,
                    places.space.left + 7.0,
                    places.space.top + 15.0,
                    places.space.width() - 12.0,
                );
            });
            pen.clipped(places.folders_clip, 0.0, || {
                for (folder, area) in self.folders.iter().zip(&places.folders) {
                    let rise = folder.rise.v();
                    let area = area.with_offset((0.0, 14.0 * (1.0 - rise)));
                    pen.faded(rise, area, || {
                        pen.plate(area, if low { 9.0 } else { 12.0 }, look.well);
                        pen.icon("folder", 16.0, area.left + 18.0, area.center_y(), look.ink);
                        let words = Words::new(
                            folder.name.clone(),
                            if low { Type::app(12.5, 500) } else { row },
                            look.ink,
                        );
                        pen.fading(&words, area.left + 34.0, area.center_y(), area.width() - 42.0);
                    });
                }
            });
            if low {
                return;
            }
            self.arrive(pen, 3, places.new, || {
                let line = Rect::from_xywh(places.new.left + 4.0, places.line, places.new.width() - 8.0, 1.0);
                pen.plate(line, 0.0, thin(look.ink, 0.16));
                pen.icon("add", 16.0, places.new.left + 17.0, places.new.center_y(), look.ink);
                pen.line(
                    &Words::new("New Tab", row, look.ink),
                    places.new.left + 35.0,
                    places.new.center_y(),
                );
            });
            for (at, (tab, area)) in self.tabs.iter().zip(&places.tabs).enumerate() {
                if at == 0 {
                    pen.shadow(area.with_inset((4.0, 4.0)), 8.0, 2.0, 8.0, grey(0.0, 0.16));
                    pen.plate(*area, 8.0, look.well2);
                    pen.lit_top(*area, 8.0, 0.35);
                }
                paint_tab_mark(
                    pen,
                    *tab,
                    Rect::from_xywh(area.left + 9.0, area.center_y() - 9.0, 18.0, 18.0),
                );
                pen.line(
                    &Words::new(tab.name(), row, look.ink),
                    area.left + 37.0,
                    area.center_y(),
                );
            }
            self.arrive(pen, 4, places.feet, || self.paint_feet(pen, places.feet, look));
        });
    }

    fn arrive(&self, pen: &Pen, at: usize, area: Rect, what: impl FnOnce()) {
        let rise = self.arrive[at].v();
        if rise >= 1.0 {
            return what();
        }
        let save = pen.canvas.save();
        pen.canvas.translate((0.0, 14.0 * (1.0 - rise)));
        pen.faded(rise, area.with_outset((4.0, 4.0)), what);
        pen.canvas.restore_to_count(save);
    }

    /// The buttons at the top, as the app has them for a sidebar on this side. There's nowhere to go back to yet.
    fn paint_bar(&self, pen: &Pen, area: Rect, look: &Look) {
        let y = area.center_y();
        let off = thin(look.ink, 0.4);
        if self.on_left {
            for (name, x, ink) in [
                ("menu", area.left + 13.5, look.ink),
                ("sidebar", area.left + 45.5, look.ink),
                ("back", area.right - 77.5, off),
                ("forward", area.right - 45.5, off),
                ("reload", area.right - 13.5, look.ink),
            ] {
                pen.icon(name, 16.0, x, y, ink);
            }
            return;
        }
        for (name, x, ink) in [
            ("menu", area.left + 11.0, look.ink),
            ("back", area.right - 134.0, off),
            ("forward", area.right - 106.0, off),
        ] {
            pen.icon(name, 16.0, x, y, ink);
        }
        let more = Words::new("»", Type::app(18.0, 400), thin(look.ink, 0.8)).align(Align::Middle);
        let (wide, _) = pen.measure(&more);
        pen.line(&more, area.right - 78.0 - wide / 2.0, y);
        for (at, button) in WindowButton::ALL.into_iter().enumerate() {
            let x = area.right - 48.5 + 20.0 * at as f32;
            let [r, g, b] = self.buttons[at];
            pen.circle(x, y, 6.0, [r * 0.7, g * 0.7, b * 0.7, 1.0]);
            pen.circle(x, y, 5.4, [r, g, b, 1.0]);
            pen.note(Hit {
                act: Act::Window(button),
                area: Rect::from_xywh(x - 10.0, y - 12.0, 20.0, 24.0),
                radius: 10.0,
                label: button.name().into(),
                role: Role::Button,
                carried: false,
                piece: None,
                // The keyboard is for what's on the stage.
                stop: false,
            });
        }
    }

    /// Where something in the sidebar's foot stands, `from` px from the end the plus is at.
    fn foot(&self, area: Rect, from: f32) -> f32 {
        if self.on_left {
            area.right - from
        } else {
            area.left + from
        }
    }

    fn paint_address(&self, pen: &Pen, area: Rect, look: &Look) {
        let round = area.height() / 2.0;
        pen.shadow(area, round, 1.0, 3.0, grey(0.0, 0.08));
        pen.plate(area, round, look.well2);
        pen.lit_top(area, round, 0.4);
        pen.icon("lock", 16.0, area.left + 19.5, area.center_y(), look.ink);
        pen.icon("sliders", 16.0, area.right - 19.5, area.center_y(), look.ink);
        let words = Words::new(self.address.clone(), Type::app(13.5, 500), look.ink);
        pen.fading(&words, area.left + 36.0, area.center_y(), area.width() - 72.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_tile(
        &self,
        pen: &Pen,
        at: usize,
        tile: &Tile,
        area: Rect,
        sites: &[Site],
        picking: bool,
        low: bool,
        look: &Look,
        hot: &impl Fn(&Act) -> bool,
    ) {
        let Some(site) = sites.get(tile.site) else {
            return;
        };
        let act = Act::LetGo(tile.site);
        let over = pen.ease(("tile", tile.site), if picking && hot(&act) { 1.0 } else { 0.0 }, 0.25);
        if !low {
            pen.plate(
                area,
                (area.height() * 0.32).min(14.0),
                blend(look.well, look.well2, over),
            );
        }
        let there = tile.there.v();
        pen.faded(there, area, || {
            let plate = Rect::from_xywh(area.center_x() - 13.0, area.center_y() - 13.0, 26.0, 26.0);
            pen.plate(plate, 8.0, grey(1.0, 1.0));
            pen.mark(&site.mark, plate.with_inset((4.0, 4.0)));
        });
        if picking && there > 0.9 {
            pen.hit(act, area, 14.0, format!("Let {} go", site.name), Role::Button);
        }
        let _ = at;
    }

    fn paint_feet(&self, pen: &Pen, area: Rect, look: &Look) {
        let y = area.center_y();
        // The plus, Chat, the agents, the spaces and the library: away from the page's side in a sidebar on the right.
        pen.icon("library", 16.0, self.foot(area, area.width() - 12.0), y, look.ink);
        let space = self.foot(area, 155.5);
        let plate = Rect::from_xywh(space - 12.0, y - 12.0, 24.0, 24.0);
        pen.plate(plate, 7.0, look.well);
        pen.circle(space, y, 3.6, look.ink);
        for at in 1..=self.spaces.min(3) {
            let x = self.foot(area, 155.5 + 10.0 + 8.0 * at as f32);
            pen.circle(x, y, 2.4, thin(look.ink, 0.4));
        }
        pen.icon("add", 16.0, self.foot(area, 11.5), y, look.ink);
        let on = pen.ease("chat", if self.chat { 1.0 } else { 0.0 }, 0.25);
        let ink = blend(look.ink, look.on_solid, on);
        let words = Words::new("Chat", Type::app(12.5, 600), ink);
        let wide = pen.measure(&words).0 + 41.0;
        let edge = self.foot(area, 29.5);
        let left = if self.on_left { edge - wide } else { edge };
        let pill = Rect::from_xywh(left, y - 14.0, wide, 28.0);
        pen.plate(pill, 14.0, blend(look.well, look.solid, on));
        pen.icon("agent", 16.0, pill.left + 16.5, y, ink);
        pen.line(&words, pill.left + 30.0, y);
        let agents = self.foot(area, 29.5 + wide + 20.0);
        pen.circle(agents, y, 14.0, look.well);
        pen.icon("agents", 16.0, agents, y, look.ink);
    }

    /// Draws what's on the page, its top left at the canvas's origin.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_page(
        &self,
        pen: &Pen,
        w: f32,
        h: f32,
        window: (f32, f32),
        look: &Look,
        wiping: &Wiping,
        live: bool,
        hot: impl Fn(&Act) -> bool,
    ) {
        match self.kind {
            None => {}
            Some(Page::Article) => {
                let sheet = pen.with_kept(|kept| lay_leaf(Leaf::Article, w, h, look, kept));
                paint_sheet(pen, &sheet, w, h, 0.0, look);
                wiping.paint(pen, w, h);
            }
            Some(Page::Reading) => {
                let sheet = self.sheet(pen, w, h, look);
                let mut inner = pen.again();
                inner.live = live;
                self.story.paint(&inner, &sheet, w, h, look, hot);
            }
            Some(Page::Trains) => self.trains.paint(pen, w, h, w - self.panel, window, look),
        }
        let glow = self.at_work.v();
        if glow > 0.0 {
            let [r, g, b] = self.accent;
            let area = Rect::from_wh(w, h);
            pen.edge(area, 8.0, 2.0, [r, g, b, 0.55 * glow]);
            pen.inner_glow(area, 8.0, 46.0, [r, g, b, 0.55 * glow]);
        }
    }

    pub fn paint_second(&self, pen: &Pen, w: f32, h: f32, look: &Look) {
        paint_notes(pen, w, h, look);
    }
}

/// The two sites' own little marks: the clock with its hands, and a train coming your way.
fn paint_tab_mark(pen: &Pen, tab: Tab, area: Rect) {
    let save = pen.canvas.save();
    pen.canvas.translate((area.left, area.top));
    pen.canvas.scale((area.width() / 18.0, area.height() / 18.0));
    let whole = Rect::from_wh(18.0, 18.0);
    let line = |ink, wide: f32| {
        let mut paint = Pen::paint(ink);
        paint.set_style(skia_safe::PaintStyle::Stroke);
        paint.set_stroke_width(wide);
        paint.set_stroke_cap(skia_safe::PaintCap::Round);
        paint.set_color4f(colour(ink), None);
        paint
    };
    match tab {
        Tab::Valley => {
            pen.plate(whole, 5.0, hex(0x7a2f45));
            pen.circle(9.0, 9.0, 5.9, hex(0xfff1dc));
            let hands = line(hex(0x4a1a2c), 1.5);
            pen.canvas.draw_line((9.0, 5.4), (9.0, 9.0), &hands);
            pen.canvas.draw_line((9.0, 9.0), (6.5, 10.7), &hands);
        }
        Tab::Trains => {
            let green = hex(0x14795a);
            pen.plate(whole, 5.0, green);
            pen.plate(Rect::new(5.0, 3.2, 13.0, 12.7), 3.0, grey(1.0, 1.0));
            pen.plate(Rect::new(6.5, 6.1, 11.5, 8.6), 0.4, green);
            pen.circle(6.9, 10.6, 0.8, hex(0xf0a53a));
            pen.circle(11.1, 10.6, 0.8, hex(0xf0a53a));
            let rails = line(grey(1.0, 1.0), 1.2);
            pen.canvas.draw_line((6.7, 13.2), (5.6, 15.0), &rails);
            pen.canvas.draw_line((11.3, 13.2), (12.4, 15.0), &rails);
        }
    }
    pen.canvas.restore_to_count(save);
}

/* The window on the stage */

impl Play {
    fn build(&mut self, from: Goal) {
        let mut window = Window::new(from, self.w, self.h, self.place_name(), &self.facts);
        window.add_folders(&self.moving.folders);
        window.folders.iter_mut().for_each(|folder| folder.rise.finish());
        window.spaces = self.moving.spaces;
        for site in &self.me.sites {
            window.add_tile(*site, true);
        }
        self.window = Some(window);
    }

    /// The drop runs down into the sidebar, and only then does the moment begin.
    pub(super) fn pour(&mut self) {
        self.behind(1.3);
        self.hush();
        let from = self.drop.now();
        self.build(Goal { r: 40.0, ..from });
        let narrow = self.narrow();
        let x = if narrow { self.w / 2.0 } else { self.across(120.0) };
        self.drop.feel(Feel(0.5, 0.1));
        let to = Goal {
            x,
            w: 30.0,
            h: 30.0,
            r: 15.0,
            ..self.drop.aim()
        };
        self.drop.to(to);
        if let Some(window) = &mut self.window {
            window.win.feel(Feel(0.8, 0.16));
        }
        let arrives = self.beat(0.42);
        self.later(arrives, |play| {
            if let Some(window) = &mut play.window {
                window.arrives();
            }
        });
        let begins = self.beat(0.38);
        self.after(begins, |play| {
            play.drop_there = false;
            play.begin();
        });
    }

    /// Everything runs back together into the drop.
    pub(super) fn gather(&mut self) {
        self.sky.to.gone = 0.0;
        self.sky.to.show = 0.0;
        let Some(window) = self.window.take() else {
            return;
        };
        let from = window.win.now();
        let size = from.w.min(from.h).min(150.0);
        self.drop_there = true;
        self.drop.jump(Goal::new(from.x, from.y, from.w, from.h, from.r));
        self.drop.feel(Feel(0.5, 0.12));
        self.drop.to(Goal::round(from.x, from.y, size).clear(1.0));
    }

    /// Back into the sidebar, out of sight, until it's wanted.
    pub(super) fn tuck(&mut self) {
        if !self.drop_there {
            return;
        }
        let nook = self.nook();
        self.drop.feel(Feel(0.4, 0.0)).to(nook);
        let when = self.beat(0.34);
        self.later(when, |play| {
            if play.stage == Stage::Slot && play.step != Step::Ready {
                play.drop_there = false;
            }
        });
    }

    /// The window goes back to being only its sidebar.
    pub(super) fn fold(&mut self) {
        let nook = self.nook();
        let still = self.still();
        self.sky.pace = 4.0;
        (self.sky.to.gone, self.sky.to.lift, self.sky.to.show) = (0.0, 0.0, 0.0);
        self.drop_there = false;
        self.drop.jump(nook);
        let (w, h, on_left) = (self.w, self.h, !self.is_flipped());
        if self.window.is_none() {
            self.build(nook);
        }
        if let Some(window) = &mut self.window {
            window.on_left = on_left;
            window.compact = false;
            window.room = 0.0;
            window.second = None;
            window.kind = None;
            window.chat = false;
            window.tabs.clear();
            window.address = "New Tab".into();
            window.glass.go(0.0, if still { 0.0 } else { 0.35 }, 0.0);
            window.side_life.go(1.0, 0.3, 0.0);
            window.life = Fade::at(1.0);
            window.win.feel(Feel(0.8, 0.16));
            window.page.feel(Feel(0.5, 0.0)).to(Window::page_away(w, h, on_left));
        }
    }

    /// The sidebar pours out into the whole window.
    pub(super) fn unfold(&mut self) {
        let end = self.step == Step::End;
        if self.window.is_none() {
            self.build(self.drop.now());
        }
        self.ground();
        let narrow = self.narrow();
        let name = self.place_name();
        let on_left = !self.is_flipped();
        if let Some(window) = &mut self.window {
            window.glass.go(1.0, 0.35, 0.0);
            window.compact = false;
            window.on_left = on_left;
            window.second = None;
            window.chat = false;
            window.name = name;
            window.panel = 0.0;
            window.at_work.go(0.0, 0.35, 0.0);
            window.win.feel(Feel(0.75, 0.08));
            window.side.feel(Feel(0.6, 0.06));
            window.page.feel(Feel(0.75, 0.1));
            window.side_life.go(if narrow { 0.0 } else { 1.0 }, 0.3, 0.0);
            window.life.go(1.0, 0.3, 0.0);
        }
        self.hush();
        if !end {
            self.sky.pace = 3.0;
            let to = &mut self.sky.to;
            (to.x, to.y, to.pan, to.r) = (0.3, 0.06, 2.0, 0.13);
            (to.gone, to.lift, to.gem, to.show) = (0.0, 0.0, 0.0, 0.0);
            self.wake_town(true);
        }
        if !self.drop_there {
            self.drop_there = true;
            self.drop.jump(Goal::round(self.w * 0.55, self.h * 0.56, 60.0));
        }
    }

    /// Ground below the window, for what the drop has to say.
    fn ground(&mut self) {
        let (w, h) = (self.w, self.h);
        let room = if self.step == Step::End {
            0.0
        } else if w < NARROW {
            180.0
        } else if w < 1000.0 {
            172.0
        } else if h < 620.0 {
            112.0
        } else {
            128.0
        };
        if let Some(window) = &mut self.window {
            window.room = room;
        }
    }

    pub(super) fn arrange_window(&mut self) {
        let (w, h, stage, step, narrow) = (self.w, self.h, self.stage, self.step, self.narrow());
        let side = side_wide(&self.facts);
        let side_x = self.across(12.0 + side / 2.0 + 3.0);
        let Some(window) = &mut self.window else {
            return;
        };
        if stage == Stage::Slot {
            // The sidebar on its own, frosted as the app's is: only the drop is clear.
            window.win.to(if narrow {
                Goal::new(w / 2.0, h - 54.0, w - 28.0, 84.0, 24.0)
            } else {
                Goal::new(side_x, h / 2.0, side + 6.0, h - 24.0, 18.0)
            });
            window.side.jump(Goal::new(side_x, h / 2.0, side, h - 38.0, 0.0));
        } else if step != Step::End {
            let [win, side, page, second] = window.boxes(w, h);
            window.win.to(win);
            window.side.to(side);
            window.page.to(page);
            if let Some(piece) = &mut window.second {
                piece.to(second);
            }
        }
    }

    /// The sun goes down behind the village.
    pub(super) fn behind(&mut self, pan: f32) {
        let narrow = self.narrow();
        self.sky.pace = 3.0;
        let to = &mut self.sky.to;
        to.x = super::scene::village_at(self.w, self.h) - pan * 0.05 + 0.012;
        (to.y, to.r) = if narrow { (-0.055, 0.075) } else { (0.022, 0.12) };
        to.pan = pan;
        (to.lift, to.gem, to.show) = (0.0, 0.0, 0.0);
        self.wake_town(self.step == Step::Ready);
    }

    pub(super) fn page_box(&self) -> Goal {
        self.window
            .as_ref()
            .map(|window| window.page_box(self.w, self.h))
            .unwrap_or_default()
    }

    /// How much ground there is for what's said, and how much of it the ways out take in a narrower window.
    pub(super) fn ground_box(&self) -> (f32, f32) {
        let foot = if self.w < 1000.0 { 50.0 } else { 0.0 };
        (self.window.as_ref().map_or(128.0, |window| window.room), foot)
    }

    /// The drop, with a bar's words in it, on the ground below the window. More words than ground, and the window gives
    /// way.
    pub(super) fn arrange_bar(&mut self) {
        let (w, h) = (self.w, self.h);
        let (room, foot) = self.ground_box();
        let most = if foot > 0.0 {
            w - 28.0
        } else {
            w - 2.0 * (self.ways_wide() + 40.0)
        };
        let Some(bar) = self.bar() else {
            return;
        };
        let laid = self.lay_bar(bar, most.min(bar.widest));
        let needs = laid.h + 26.0 + foot;
        let room = room.max(needs);
        if let Some(window) = &mut self.window {
            window.room = room;
        }
        let y = h - foot - (room - foot) / 2.0;
        self.drop_to(Goal::new(w / 2.0, y, laid.w, laid.h, (laid.h / 2.0).min(32.0)));
    }

    pub(super) fn step_story(&mut self, _dt: f32) -> bool {
        // How far the page scrolls follows from how it's laid out, so it's found where it's shown.
        let (w, h) = (self.page_box().w, self.page_box().h);
        let look = self.look();
        let still = self.still();
        let kept = self.kept.clone();
        if let Some(window) = &mut self.window
            && window.kind == Some(Page::Reading)
            && w > 0.0
        {
            let sheet = lay_leaf(window.story.leaf, w, h, &look, &mut kept.borrow_mut());
            window.story.end = (sheet.tall - h).max(0.0);
            window.story.by(0.0, still);
        }
        false
    }
}
