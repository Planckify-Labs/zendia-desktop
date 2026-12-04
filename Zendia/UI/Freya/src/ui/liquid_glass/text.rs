/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Text set as a browser sets it in a CSS line box, so glass's labels stand where glisse's do.
//!
//! Chrome places a line's baseline at its top, rounded to a whole pixel, plus half the leading, rounded down, plus the
//! font's ascent, rounded (measured against Chrome with Geist at 10 to 15px, tops on and between pixels). Skia's
//! paragraphs keep the fractions and share the leading out by the ascent and descent, which sets text up to 2px lower.

use freya::prelude::*;
use skia_safe::textlayout::{FontCollection, ParagraphBuilder, ParagraphStyle, TextAlign, TextStyle};
use skia_safe::{Canvas, Font, FontStyle, font_style};

use super::tokens::{Rgba, TRANSPARENT};

/// How a run of text looks: its face, size, weight and colour, its line height (a multiple of its size, as CSS's
/// unitless `line-height`), and any OpenType features (`"tnum"`).
#[derive(Clone, Debug, PartialEq)]
pub struct TextLook {
    pub family: &'static str,
    pub size: f32,
    pub weight: i32,
    pub colour: Rgba,
    pub line_height: f32,
    pub features: Vec<&'static str>,
}

impl TextLook {
    pub fn new(size: f32, weight: i32, colour: Rgba) -> Self {
        Self {
            family: super::GEIST_FAMILY,
            size,
            weight,
            colour,
            line_height: 1.65,
            features: Vec::new(),
        }
    }

    /// The line box's height, in CSS's 1/64 px units, as a browser lays it.
    pub fn line_box(&self) -> f32 {
        (self.size * self.line_height * 64.0).floor() / 64.0
    }

    fn style(&self) -> TextStyle {
        let mut style = TextStyle::new();
        style.set_font_families(&[self.family]);
        style.set_font_size(self.size);
        style.set_font_style(self.font_style());
        style.set_color(self.colour.sk());
        for feature in &self.features {
            style.add_font_feature(*feature, 1);
        }
        style
    }

    fn font_style(&self) -> FontStyle {
        FontStyle::new(
            font_style::Weight::from(self.weight),
            font_style::Width::NORMAL,
            font_style::Slant::Upright,
        )
    }
}

#[allow(clippy::too_many_arguments)]
/// Paints `text` in a line box whose top is `top` px down the canvas, from `x` across, `width` wide and aligned in it.
pub fn paint_css_text(
    canvas: &Canvas,
    fonts: &FontCollection,
    text: &str,
    look: &TextLook,
    x: f32,
    top: f32,
    width: f32,
    align: TextAlign,
) {
    if look.colour.a <= 0.0 || text.is_empty() {
        return;
    }
    let style = look.style();
    let mut paragraph_style = ParagraphStyle::new();
    paragraph_style.set_text_align(align);
    paragraph_style.set_text_style(&style);
    let mut builder = ParagraphBuilder::new(&paragraph_style, fonts.clone());
    builder.push_style(&style);
    builder.add_text(text);
    let mut paragraph = builder.build();
    paragraph.layout(width);

    // The face's ascent and descent, as the font gives them at this size on screen.
    let matrix = canvas.local_to_device_as_3x3();
    let scale = matrix.scale_y().abs().max(1e-3);
    let typeface = {
        let mut fonts = fonts.clone();
        fonts
            .find_typefaces(&[look.family], look.font_style())
            .into_iter()
            .next()
    };
    let (ascent, descent) = match typeface {
        Some(typeface) => {
            let font = Font::from_typeface(typeface, look.size * scale);
            let (_, metrics) = font.metrics();
            (-metrics.ascent, metrics.descent)
        }
        None => (paragraph.alphabetic_baseline() * scale, 0.0),
    };
    let ascent = ascent.round();
    let descent = descent.round();
    let line = look.line_box() * scale;
    let device_top = matrix.map_point((0.0, top)).y;
    let baseline = device_top.round() + ((line - ascent - descent) / 2.0).floor() + ascent;
    let local_baseline = top + (baseline - device_top) / scale;
    paragraph.paint(canvas, (x, local_baseline - paragraph.alphabetic_baseline()));
}

#[allow(clippy::too_many_arguments)]
/// Paints `text` centred on `centre` by its capitals, as `text-box: trim-both cap alphabetic` centres a label: its box
/// runs from the top of its capitals to its baseline.
pub fn paint_cap_centred_text(
    canvas: &Canvas,
    fonts: &FontCollection,
    text: &str,
    look: &TextLook,
    x: f32,
    centre: f32,
    width: f32,
    align: TextAlign,
) {
    if look.colour.a <= 0.0 || text.is_empty() {
        return;
    }
    let style = look.style();
    let mut paragraph_style = ParagraphStyle::new();
    paragraph_style.set_text_align(align);
    paragraph_style.set_text_style(&style);
    let mut builder = ParagraphBuilder::new(&paragraph_style, fonts.clone());
    builder.push_style(&style);
    builder.add_text(text);
    let mut paragraph = builder.build();
    paragraph.layout(width);
    let matrix = canvas.local_to_device_as_3x3();
    let scale = matrix.scale_y().abs().max(1e-3);
    let cap = {
        let mut fonts = fonts.clone();
        fonts
            .find_typefaces(&[look.family], look.font_style())
            .into_iter()
            .next()
            .map(|typeface| Font::from_typeface(typeface, look.size).metrics().1.cap_height)
            .unwrap_or(look.size * 0.7)
    };
    let device = matrix.map_point((0.0, centre + cap / 2.0)).y.round();
    let baseline = centre + cap / 2.0 + (device - matrix.map_point((0.0, centre + cap / 2.0)).y) / scale;
    paragraph.paint(canvas, (x, baseline - paragraph.alphabetic_baseline()));
}

/// A line of text as CSS sets it: a box as tall as its line height, as wide as its text.
pub fn css_text(text: impl Into<String>, look: TextLook) -> freya::prelude::Rect {
    let text = text.into();
    let height = look.line_box();
    let drawn = text.clone();
    let shown = look.clone();
    let callback = RenderCallback::new(move |ctx| {
        if let RenderTarget::Background {
            canvas,
            font_collection,
        } = &mut ctx.target
        {
            // One line, left aligned: laid out without a limit, so a width measured a hair narrower than the text
            // (Freya lays its label out at the screen's scale, this at 1x and then scales it) can't wrap its last
            // word or digit out of the line.
            paint_css_text(
                canvas,
                font_collection,
                &drawn,
                &shown,
                0.0,
                0.0,
                1.0e6,
                TextAlign::Left,
            );
        }
    });
    // A clear label of the same text gives the box its width. Freya sizes text in whole px, so a fractional size is
    // measured at the next whole one: never narrower than the text as painted, which would wrap it out of its line.
    let mut sizer = label()
        .text(text)
        .font_family(look.family)
        .font_size(look.size.ceil())
        .font_weight(FontWeight::from(look.weight))
        .color(TRANSPARENT.color())
        .max_lines(1);
    for feature in &look.features {
        sizer = sizer.font_feature(*feature);
    }
    rect()
        .height(Size::px(height))
        .overflow(Overflow::None)
        .background(Fill::Callback(callback))
        .child(sizer)
}
