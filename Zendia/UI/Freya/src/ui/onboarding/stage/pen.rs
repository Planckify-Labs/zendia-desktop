/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Draws what's written on the glass: words, icons and plates, in logical px. While it draws, it notes what can be
//! pressed and where, so what's on screen and what answers the pointer can never disagree.
//!
//! Paragraphs, icons and marks are kept between frames, so a moving frame lays out no text it has already laid out.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use freya_core::style::default_fonts::{default_fonts, default_monospace_fonts};
use skia_safe::textlayout::{
    FontCollection, Paragraph, ParagraphBuilder, ParagraphStyle, RectHeightStyle, RectWidthStyle, TextAlign, TextStyle,
    TypefaceFontProvider,
};
use skia_safe::{
    Canvas, ClipOp, Color, Color4f, Data, FilterMode, FontMgr, FontStyle, Image, MipmapMode, Paint, PaintStyle,
    PathBuilder, Point, RRect, Rect, SamplingOptions, font_arguments, font_style, image_filters, svg,
};

use super::glass::surface_like;
use super::marks;
use super::motion::Fade;
use super::play::{Act, Id};
use crate::ui::kit::icon_set::{IconSize, IconStyle, drawing, icon_entry, paint_icon};

pub type Ink = [f32; 4];

pub const fn grey(v: f32, a: f32) -> Ink {
    [v, v, v, a]
}

pub const fn hex(value: u32) -> Ink {
    [
        ((value >> 16) & 0xff) as f32 / 255.0,
        ((value >> 8) & 0xff) as f32 / 255.0,
        (value & 0xff) as f32 / 255.0,
        1.0,
    ]
}

pub fn thin(ink: Ink, share: f32) -> Ink {
    [ink[0], ink[1], ink[2], ink[3] * share]
}

pub fn blend(from: Ink, to: Ink, share: f32) -> Ink {
    std::array::from_fn(|k| from[k] + (to[k] - from[k]) * share)
}

pub fn gradient(points: (Point, Point), inks: &[Ink]) -> Option<skia_safe::Shader> {
    let colours: Vec<Color4f> = inks.iter().copied().map(colour).collect();
    let colours = skia_safe::gradient::Colors::new_evenly_spaced(&colours, skia_safe::TileMode::Clamp, None);
    let gradient = skia_safe::gradient::Gradient::new(colours, skia_safe::gradient::Interpolation::default());
    skia_safe::gradient::shaders::linear_gradient(points, &gradient, None)
}

pub fn colour(ink: Ink) -> Color4f {
    Color4f::new(ink[0], ink[1], ink[2], ink[3])
}

/// Whose voice words are in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// Onboarding's own words, and the example pages.
    Own,
    /// The browser's: what its own windows are set in.
    App,
    /// Keys and commands.
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub face: Face,
    pub size: f32,
    pub weight: i32,
    /// Between letters, px.
    pub spacing: f32,
    /// From one line to the next, px.
    pub lead: f32,
}

impl Type {
    pub fn new(size: f32, weight: i32) -> Self {
        Self {
            face: Face::Own,
            size,
            weight,
            spacing: 0.0,
            lead: size * 1.4,
        }
    }

    pub fn app(size: f32, weight: i32) -> Self {
        Self {
            face: Face::App,
            ..Self::new(size, weight)
        }
    }

    pub fn mono(size: f32, weight: i32) -> Self {
        Self {
            face: Face::Mono,
            ..Self::new(size, weight)
        }
    }

    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }

    pub fn lead(mut self, lead: f32) -> Self {
        self.lead = lead;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Middle,
    Right,
}

/// Part of a line of text, in one ink and weight.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub ink: Ink,
    pub weight: i32,
}

/// What a screen reader calls something that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Button,
    Toggle(bool),
    Choice(bool),
    Field,
    Slider,
    Link,
}

/// Somewhere that answers the pointer and the keyboard.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub act: Act,
    pub area: Rect,
    pub radius: f32,
    pub label: String,
    pub role: Role,
    /// Whether it can be carried: a move of the pointer drags it and is never a press.
    pub carried: bool,
    /// The piece of glass it stands on, which answers the press.
    pub piece: Option<Id>,
    /// Whether Tab stops at it.
    pub stop: bool,
}

/// What's kept from one frame to the next.
#[derive(Default)]
pub struct Kept {
    fonts: Option<FontCollection>,
    words: HashMap<u64, (u64, Rc<Paragraph>)>,
    images: HashMap<u64, (u64, Image)>,
    pub eases: HashMap<u64, Fade>,
    pub hits: Vec<Hit>,
    pub frame: u64,
    /// How many frames longer what's drawn now is kept, for it's drawn before it's needed.
    pub ahead: u64,
    /// Whether something eased this frame, so another one is due.
    pub easing: bool,
    pub still: bool,
}

impl Kept {
    pub fn begin(&mut self) {
        self.frame += 1;
        self.hits.clear();
        self.easing = false;
        if self.frame % 240 == 0 {
            let old = self.frame - 200;
            self.words.retain(|_, (seen, _)| *seen > old);
            self.images.retain(|_, (seen, _)| *seen > old);
        }
    }

    /// Moves every ease on; true while one still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        let mut moving = false;
        for ease in self.eases.values_mut() {
            moving |= ease.step(dt);
        }
        moving
    }

    fn fonts(&mut self) -> FontCollection {
        self.fonts
            .get_or_insert_with(|| {
                let system = FontMgr::default();
                let mut fonts = FontCollection::new();
                let mut own = TypefaceFontProvider::new();
                if let Some(face) = system.new_from_data(Data::new_copy(crate::ui::liquid_glass::GEIST), None) {
                    own.register_typeface(face, Some(crate::ui::liquid_glass::GEIST_FAMILY));
                }
                fonts.set_asset_font_manager(Some(own.into()));
                fonts.set_default_font_manager(system, None);
                fonts.paragraph_cache_mut().turn_on(false);
                fonts
            })
            .clone()
    }

    fn lay(&mut self, words: &Words) -> Rc<Paragraph> {
        let mut hasher = DefaultHasher::new();
        words.hash(&mut hasher);
        let key = hasher.finish();
        let needed = self.frame + self.ahead;
        if let Some((seen, laid)) = self.words.get_mut(&key) {
            *seen = needed.max(*seen);
            return laid.clone();
        }
        let laid = Rc::new(words.build(&self.fonts()));
        self.words.insert(key, (needed, laid.clone()));
        laid
    }

    pub fn measure(&mut self, words: &Words) -> (f32, f32) {
        let laid = self.lay(words);
        (laid.longest_line().ceil(), laid.height())
    }

    /// How wide one line is, to the fraction of a px.
    pub fn exact(&mut self, words: &Words) -> f32 {
        self.lay(words).longest_line()
    }

    /// Where the letters from `from` to `to` (bytes) stand, for words written at (0, 0).
    pub fn places(&mut self, words: &Words, from: usize, to: usize) -> Vec<Rect> {
        let text: String = words.runs.iter().map(|run| run.text.as_str()).collect();
        let units = |at: usize| text[..at.min(text.len())].encode_utf16().count();
        self.lay(words)
            .get_rects_for_range(units(from)..units(to), RectHeightStyle::Tight, RectWidthStyle::Tight)
            .into_iter()
            .map(|found| found.rect)
            .collect()
    }
}

/// Words as they're to be laid out.
#[derive(Clone, Debug, PartialEq)]
pub struct Words {
    pub runs: Vec<Run>,
    pub ty: Type,
    /// How wide a line may be; none for one line.
    pub width: Option<f32>,
    pub align: Align,
    /// Whether lines are evened out, so no word is left alone on the last.
    pub even: bool,
    pub most_lines: Option<usize>,
}

impl Words {
    pub fn new(text: impl Into<String>, ty: Type, ink: Ink) -> Self {
        Self {
            runs: vec![Run {
                text: text.into(),
                ink,
                weight: ty.weight,
            }],
            ty,
            width: None,
            align: Align::Left,
            even: false,
            most_lines: None,
        }
    }

    pub fn wide(mut self, width: f32) -> Self {
        self.width = Some(width.max(1.0));
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub fn even(mut self) -> Self {
        self.even = true;
        self
    }

    pub fn lines(mut self, most: usize) -> Self {
        self.most_lines = Some(most);
        self
    }

    fn style(&self, run: &Run) -> TextStyle {
        let ty = &self.ty;
        let mut style = TextStyle::new();
        let families: Vec<String> = match ty.face {
            Face::Own => vec![crate::ui::liquid_glass::GEIST_FAMILY.to_string()],
            Face::App => Vec::new(),
            Face::Mono => default_monospace_fonts()
                .iter()
                .map(|family| family.to_string())
                .collect(),
        }
        .into_iter()
        .chain(default_fonts().iter().map(|family| family.to_string()))
        .collect();
        style.set_font_families(&families);
        style.set_font_size(ty.size);
        style.set_letter_spacing(ty.spacing);
        style.set_height_override(true);
        style.set_height(ty.lead / ty.size);
        style.set_half_leading(true);
        style.set_font_style(FontStyle::new(
            font_style::Weight::from(run.weight),
            font_style::Width::NORMAL,
            font_style::Slant::Upright,
        ));
        if ty.face == Face::Own {
            let weight = font_arguments::variation_position::Coordinate {
                axis: ('w', 'g', 'h', 't').into(),
                value: run.weight as f32,
            };
            let place = font_arguments::VariationPosition { coordinates: &[weight] };
            let arguments = skia_safe::FontArguments::new().set_variation_design_position(place);
            style.set_font_arguments(&arguments);
        }
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_color4f(colour(run.ink), None);
        style.set_foreground_paint(&paint);
        style
    }

    fn lay(&self, fonts: &FontCollection, width: f32) -> Paragraph {
        let mut style = ParagraphStyle::new();
        style.set_text_align(match self.align {
            Align::Left => TextAlign::Left,
            Align::Middle => TextAlign::Center,
            Align::Right => TextAlign::Right,
        });
        if let Some(most) = self.most_lines {
            style.set_max_lines(most);
            style.set_ellipsis("…");
        }
        let mut builder = ParagraphBuilder::new(&style, fonts);
        for run in &self.runs {
            builder.push_style(&self.style(run));
            builder.add_text(&run.text);
            builder.pop();
        }
        let mut laid = builder.build();
        laid.layout(width);
        laid
    }

    fn build(&self, fonts: &FontCollection) -> Paragraph {
        let Some(width) = self.width else {
            let mut laid = self.lay(fonts, 1.0e5);
            let width = laid.longest_line().ceil() + 1.0;
            laid.layout(width);
            return laid;
        };
        let mut laid = self.lay(fonts, width);
        let lines = laid.line_number();
        if self.even && lines > 1 && lines < 6 {
            // The narrowest the words go without another line.
            let (mut low, mut high) = (width / lines as f32 * 0.6, width);
            for _ in 0..9 {
                let middle = (low + high) / 2.0;
                laid.layout(middle);
                if laid.line_number() > lines || laid.longest_line() > middle + 0.5 {
                    low = middle;
                } else {
                    high = middle;
                }
            }
            laid.layout(high.ceil());
        }
        laid
    }
}

impl Hash for Words {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for run in &self.runs {
            run.text.hash(state);
            run.ink.map(f32::to_bits).hash(state);
            run.weight.hash(state);
        }
        let ty = &self.ty;
        (ty.face, ty.weight, self.align, self.even, self.most_lines).hash(state);
        [ty.size, ty.spacing, ty.lead, self.width.unwrap_or(-1.0)]
            .map(f32::to_bits)
            .hash(state);
    }
}

pub struct Pen<'a> {
    pub canvas: &'a Canvas,
    pub dpr: f32,
    kept: &'a RefCell<Kept>,
    /// What the glass this is drawn on is called, for what's pressed on it.
    pub piece: Option<Id>,
    /// Whether what's drawn now can be pressed: not while it's leaving.
    pub live: bool,
}

impl<'a> Pen<'a> {
    pub fn new(canvas: &'a Canvas, dpr: f32, kept: &'a RefCell<Kept>) -> Self {
        Self {
            canvas,
            dpr,
            kept,
            piece: None,
            live: true,
        }
    }

    /// The same pen, to hold otherwise for a while.
    pub fn again(&self) -> Pen<'a> {
        Pen {
            canvas: self.canvas,
            dpr: self.dpr,
            kept: self.kept,
            piece: self.piece,
            live: self.live,
        }
    }

    /// The same pen on another canvas, where nothing can be pressed.
    pub fn on<'b>(&self, canvas: &'b Canvas) -> Pen<'b>
    where
        'a: 'b,
    {
        Pen {
            canvas,
            dpr: self.dpr,
            kept: self.kept,
            piece: None,
            live: false,
        }
    }

    pub fn with_kept<T>(&self, what: impl FnOnce(&mut Kept) -> T) -> T {
        what(&mut self.kept.borrow_mut())
    }

    pub fn measure(&self, words: &Words) -> (f32, f32) {
        self.kept.borrow_mut().measure(words)
    }

    /// How far the thing `key` has come towards `to`, which it takes `time` seconds to reach.
    pub fn ease(&self, key: impl Hash, to: f32, time: f32) -> f32 {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let mut kept = self.kept.borrow_mut();
        let still = kept.still;
        let ease = kept.eases.entry(hasher.finish()).or_insert_with(|| Fade::at(to));
        ease.go(to, if still { 0.0 } else { time }, 0.0);
        let (v, moving) = (ease.v(), ease.moving());
        kept.easing |= moving;
        v
    }

    /// Writes `words` with their top left at (`x`, `y`): their middle or right edge is at `x` when aligned so and one
    /// line; wrapped words are laid in their own width from `x`. Returns how much room they took.
    pub fn write(&self, words: &Words, x: f32, y: f32) -> (f32, f32) {
        let laid = self.kept.borrow_mut().lay(words);
        let (wide, tall) = (laid.longest_line().ceil(), laid.height());
        let left = match (words.width, words.align) {
            (None, Align::Middle) => x - laid.max_width() / 2.0,
            (None, Align::Right) => x - laid.max_width(),
            _ => x,
        };
        laid.paint(self.canvas, Point::new(left, y));
        (wide, tall)
    }

    /// Writes one line, its middle at `y`.
    pub fn line(&self, words: &Words, x: f32, y: f32) -> f32 {
        let (_, tall) = self.measure(words);
        self.write(words, x, y - tall / 2.0).0
    }

    /// Writes wrapped, evened words with their middle at `x` and their top at `y`; returns how tall they are.
    pub fn centred(&self, words: &Words, x: f32, y: f32) -> f32 {
        let laid = self.kept.borrow_mut().lay(words);
        laid.paint(self.canvas, Point::new(x - laid.max_width() / 2.0, y));
        laid.height()
    }

    /// Writes one line with its letters standing on `y`.
    pub fn standing(&self, words: &Words, x: f32, y: f32) -> f32 {
        let laid = self.kept.borrow_mut().lay(words);
        let up = laid.alphabetic_baseline();
        drop(laid);
        self.write(words, x, y - up).0
    }

    /// Writes one line that fades out at the end if it's longer than `wide`. Its middle is at `y`.
    pub fn fading(&self, words: &Words, x: f32, y: f32, wide: f32) {
        let (long, tall) = self.measure(words);
        if long <= wide {
            self.write(words, x, y - tall / 2.0);
            return;
        }
        let area = Rect::from_xywh(x, y - tall / 2.0, wide.max(1.0), tall);
        let save = self.canvas.save_layer_alpha_f(area, 1.0);
        self.canvas.clip_rect(area, ClipOp::Intersect, true);
        self.write(words, x, area.top);
        let mut paint = Paint::default();
        paint.set_blend_mode(skia_safe::BlendMode::DstIn);
        paint.set_shader(gradient(
            (
                Point::new(area.right - (wide * 0.2).min(22.0), 0.0),
                Point::new(area.right, 0.0),
            ),
            &[grey(1.0, 1.0), grey(1.0, 0.0)],
        ));
        self.canvas.draw_rect(area, &paint);
        self.canvas.restore_to_count(save);
    }

    pub fn exact(&self, words: &Words) -> f32 {
        self.kept.borrow_mut().exact(words)
    }

    pub fn places(&self, words: &Words, from: usize, to: usize) -> Vec<Rect> {
        self.kept.borrow_mut().places(words, from, to)
    }

    /// Something that's costly to draw, drawn once for as long as `key` and its size stay the same.
    pub fn picture(&self, key: impl Hash, wide: f32, tall: f32, draw: impl FnOnce(&Pen)) -> Option<Image> {
        let mut hasher = DefaultHasher::new();
        ("picture", wide.to_bits(), tall.to_bits(), self.dpr.to_bits()).hash(&mut hasher);
        key.hash(&mut hasher);
        let key = hasher.finish();
        {
            let mut kept = self.kept.borrow_mut();
            let needed = kept.frame + kept.ahead;
            if let Some((seen, image)) = kept.images.get_mut(&key) {
                *seen = needed.max(*seen);
                return Some(image.clone());
            }
        }
        let size = |v: f32| (v * self.dpr).round().max(1.0) as i32;
        let mut surface = surface_like(self.canvas, size(wide), size(tall))?;
        let canvas = surface.canvas();
        canvas.clear(Color::TRANSPARENT);
        canvas.scale((self.dpr, self.dpr));
        let mut inner = Pen::new(canvas, self.dpr, self.kept);
        inner.live = false;
        draw(&inner);
        let image = surface.image_snapshot();
        let mut kept = self.kept.borrow_mut();
        let seen = kept.frame + kept.ahead;
        kept.images.insert(key, (seen, image.clone()));
        Some(image)
    }

    /// A shape through `points`.
    pub fn poly(&self, ink: Ink, points: &[(f32, f32)]) {
        let mut path = PathBuilder::new();
        for (index, point) in points.iter().enumerate() {
            if index == 0 {
                path.move_to(*point);
            } else {
                path.line_to(*point);
            }
        }
        path.close();
        self.canvas.draw_path(&path.detach(), &Self::paint(ink));
    }

    /// A plate that runs from one colour into others along a line.
    pub fn washed(&self, area: Rect, radius: f32, from: (f32, f32), to: (f32, f32), inks: &[Ink]) {
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_shader(gradient((from.into(), to.into()), inks));
        self.canvas.draw_rrect(RRect::new_rect_xy(area, radius, radius), &paint);
    }

    /// One of the app's icons, at one of its own sizes, its middle at (`x`, `y`).
    pub fn icon(&self, name: &str, size: f32, x: f32, y: f32, ink: Ink) {
        let Some(entry) = icon_entry(name) else {
            debug_assert!(false, "no icon called {name}");
            return;
        };
        let fit = IconSize::fit(size);
        let shown = if size > 17.5 && size < 32.0 {
            size
        } else {
            fit.px().min(size.max(fit.px()))
        };
        let mut hasher = DefaultHasher::new();
        ("icon", name, ink.map(f32::to_bits), shown.to_bits(), self.dpr.to_bits()).hash(&mut hasher);
        let side = (shown * self.dpr).ceil();
        let image = self.kept_image(hasher.finish(), side, |canvas| {
            if let Some(found) = drawing(entry, fit) {
                paint_icon(canvas, &found, side, &IconStyle::mono(colour(ink)), None);
            }
        });
        if let Some(image) = image {
            // On whole px, so an icon at rest is as sharp as the app's.
            let snap = |v: f32| (v * self.dpr).round() / self.dpr;
            let wide = side / self.dpr;
            let place = Rect::from_xywh(snap(x - wide / 2.0), snap(y - wide / 2.0), wide, wide);
            self.stamp(&image, place, 1.0);
        }
    }

    /// A company's own mark, filling a square.
    pub fn mark(&self, id: &str, area: Rect) {
        let want = (area.width() * self.dpr).ceil();
        // Kept at a few sizes, so a mark that grows isn't drawn anew every frame.
        let side = [24.0, 32.0, 48.0, 64.0, 96.0, 128.0, 192.0, 256.0]
            .into_iter()
            .find(|size| *size >= want)
            .unwrap_or(384.0);
        let mut hasher = DefaultHasher::new();
        ("mark", id, (side as u32)).hash(&mut hasher);
        let image = self.kept_image(hasher.finish(), side, |canvas| {
            if let Some(bytes) = marks::picture(id)
                && let Some(picture) = Image::from_encoded(Data::new_copy(bytes))
            {
                let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear);
                let square = Rect::from_wh(side, side);
                canvas.draw_image_rect_with_sampling_options(&picture, None, square, sampling, &Paint::default());
            } else if let Some(bytes) = marks::svg(id)
                && let Ok(mut dom) = svg::Dom::from_bytes(bytes, FontMgr::empty())
            {
                dom.set_container_size((side, side));
                dom.render(canvas);
            }
        });
        if let Some(image) = image {
            self.stamp(&image, area, 1.0);
        }
    }

    fn kept_image(&self, key: u64, side: f32, draw: impl FnOnce(&Canvas)) -> Option<Image> {
        let mut kept = self.kept.borrow_mut();
        let needed = kept.frame + kept.ahead;
        if let Some((seen, image)) = kept.images.get_mut(&key) {
            *seen = needed.max(*seen);
            return Some(image.clone());
        }
        let mut surface = surface_like(self.canvas, side as i32, side as i32)?;
        surface.canvas().clear(Color::TRANSPARENT);
        draw(surface.canvas());
        let image = surface.image_snapshot();
        kept.images.insert(key, (needed, image.clone()));
        Some(image)
    }

    /// Draws the part of a picture in `from` over `area`.
    pub fn part(&self, image: &Image, from: Rect, area: Rect) {
        let smaller = from.width() > area.width() * self.dpr * 1.05;
        let mipmaps = if smaller { MipmapMode::Linear } else { MipmapMode::None };
        self.canvas.draw_image_rect_with_sampling_options(
            image,
            Some((&from, skia_safe::canvas::SrcRectConstraint::Fast)),
            area,
            SamplingOptions::new(FilterMode::Linear, mipmaps),
            &Paint::default(),
        );
    }

    pub fn stamp(&self, image: &Image, area: Rect, life: f32) {
        let mut paint = Paint::default();
        paint.set_alpha_f(life);
        let smaller = image.width() as f32 > area.width() * self.dpr * 1.05;
        let mipmaps = if smaller { MipmapMode::Linear } else { MipmapMode::None };
        self.canvas.draw_image_rect_with_sampling_options(
            image,
            None,
            area,
            SamplingOptions::new(FilterMode::Linear, mipmaps),
            &paint,
        );
    }

    pub fn paint(ink: Ink) -> Paint {
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        paint.set_color4f(colour(ink), None);
        paint
    }

    /// A rounded plate.
    pub fn plate(&self, area: Rect, radius: f32, ink: Ink) {
        if ink[3] > 0.002 && area.width() > 0.0 && area.height() > 0.0 {
            self.canvas
                .draw_rrect(RRect::new_rect_xy(area, radius, radius), &Self::paint(ink));
        }
    }

    /// A line just inside a rounded box.
    pub fn edge(&self, area: Rect, radius: f32, wide: f32, ink: Ink) {
        if ink[3] <= 0.002 {
            return;
        }
        let mut paint = Self::paint(ink);
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(wide);
        let inner = area.with_inset((wide / 2.0, wide / 2.0));
        let radius = (radius - wide / 2.0).max(0.0);
        self.canvas
            .draw_rrect(RRect::new_rect_xy(inner, radius, radius), &paint);
    }

    /// The light along a plate's top edge.
    pub fn lit_top(&self, area: Rect, radius: f32, strength: f32) {
        let save = self.canvas.save();
        self.canvas
            .clip_rrect(RRect::new_rect_xy(area, radius, radius), ClipOp::Intersect, true);
        let mut path = PathBuilder::new();
        path.add_rrect(
            RRect::new_rect_xy(area.with_outset((1.0, 1.0)), radius, radius),
            None,
            None,
        );
        path.add_rrect(
            RRect::new_rect_xy(area.with_offset((0.0, 0.7)), radius, radius),
            None,
            None,
        );
        path.set_fill_type(skia_safe::PathFillType::EvenOdd);
        self.canvas.draw_path(&path.detach(), &Self::paint(grey(1.0, strength)));
        self.canvas.restore_to_count(save);
    }

    /// Light that comes in from a box's edges, `blur` px far.
    pub fn inner_glow(&self, area: Rect, radius: f32, blur: f32, ink: Ink) {
        if ink[3] <= 0.002 {
            return;
        }
        let save = self.canvas.save();
        self.canvas
            .clip_rrect(RRect::new_rect_xy(area, radius, radius), ClipOp::Intersect, true);
        let mut frame = PathBuilder::new();
        frame.add_rect(area.with_outset((blur, blur)), None, None);
        frame.add_rrect(RRect::new_rect_xy(area, radius, radius), None, None);
        frame.set_fill_type(skia_safe::PathFillType::EvenOdd);
        let mut paint = Self::paint(ink);
        paint.set_mask_filter(skia_safe::MaskFilter::blur(
            skia_safe::BlurStyle::Normal,
            blur / 2.0,
            None,
        ));
        self.canvas.draw_path(&frame.detach(), &paint);
        self.canvas.restore_to_count(save);
    }

    pub fn circle(&self, x: f32, y: f32, radius: f32, ink: Ink) {
        self.canvas.draw_circle((x, y), radius, &Self::paint(ink));
    }

    /// A soft shadow under a plate.
    pub fn shadow(&self, area: Rect, radius: f32, down: f32, blur: f32, ink: Ink) {
        if ink[3] <= 0.002 {
            return;
        }
        let mut paint = Self::paint(ink);
        paint.set_mask_filter(skia_safe::MaskFilter::blur(
            skia_safe::BlurStyle::Normal,
            blur / 2.0,
            None,
        ));
        let area = area.with_offset((0.0, down));
        self.canvas.draw_rrect(RRect::new_rect_xy(area, radius, radius), &paint);
    }

    /// Draws `what` at `life` of its strength, all as one.
    pub fn faded(&self, life: f32, area: Rect, what: impl FnOnce()) {
        if life <= 0.004 {
            // It still says what can be pressed, so a moment's buttons are there before they show.
            let save = self.canvas.save();
            self.canvas.clip_rect(Rect::from_wh(0.0, 0.0), ClipOp::Intersect, false);
            what();
            self.canvas.restore_to_count(save);
            return;
        }
        if life >= 0.996 {
            return what();
        }
        let save = self.canvas.save_layer_alpha_f(area, life);
        what();
        self.canvas.restore_to_count(save);
    }

    pub fn clipped(&self, area: Rect, radius: f32, what: impl FnOnce()) {
        let save = self.canvas.save();
        if radius > 0.0 {
            self.canvas
                .clip_rrect(RRect::new_rect_xy(area, radius, radius), ClipOp::Intersect, true);
        } else {
            self.canvas.clip_rect(area, ClipOp::Intersect, true);
        }
        what();
        self.canvas.restore_to_count(save);
    }

    /// Draws `what` with everything `by` as large and moved, about (`x`, `y`).
    pub fn scaled(&self, x: f32, y: f32, by: f32, what: impl FnOnce()) {
        let save = self.canvas.save();
        self.canvas.translate((x, y));
        self.canvas.scale((by, by));
        self.canvas.translate((-x, -y));
        what();
        self.canvas.restore_to_count(save);
    }

    pub fn blur_filter(blur: f32) -> Option<skia_safe::ImageFilter> {
        image_filters::blur((blur, blur), None, None, None)
    }

    /// Notes something that can be pressed. Later ones lie over earlier ones.
    pub fn hit(&self, act: Act, area: Rect, radius: f32, label: impl Into<String>, role: Role) {
        self.note(Hit {
            act,
            area,
            radius,
            label: label.into(),
            role,
            carried: false,
            piece: self.piece,
            stop: true,
        });
    }

    pub fn note(&self, hit: Hit) {
        if self.live {
            // What it's drawn on may be moved: what's pressed is where it's seen.
            let matrix = self.canvas.local_to_device_as_3x3();
            let (seen, _) = matrix.map_rect(hit.area);
            let shrink = 1.0 / self.dpr;
            let area = Rect::new(
                seen.left * shrink,
                seen.top * shrink,
                seen.right * shrink,
                seen.bottom * shrink,
            );
            self.kept.borrow_mut().hits.push(Hit { area, ..hit });
        }
    }
}
