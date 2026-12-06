/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Single-line text with a true alpha right-edge fade mask when overflowing its container.
//!
//! Used by the location bar (`TB-05`) and vertical tab rows (`TAB-02`) so long text fades cleanly over any
//! translucent or gradient chrome surface without showing ellipsis or a mismatched overlay rectangle.
//!
//! The text is laid out as every label is: in Freya's default font families, shaped, with the system's fallback for
//! characters they lack (Korean, Japanese, Chinese, emoji, Arabic...), through the window's font collection.

use freya::engine::prelude as sk;
use freya::prelude::*;
use freya_core::style::default_fonts::default_fonts;

fn to_sk_color(color: Color, alpha_scale: f32) -> sk::Color {
    let a = ((color.a() as f32) * alpha_scale.clamp(0.0, 1.0)).round() as u8;
    sk::Color::from_argb(a, color.r(), color.g(), color.b())
}

/// Renders single-line left-aligned text that applies a smooth right-edge alpha fade whenever the string is wider
/// than the available box.
#[derive(Clone, PartialEq)]
pub struct FadeText {
    pub text: String,
    pub font_size: f32,
    pub font_weight: FontWeight,
    pub color: Color,
    pub fade_px: f32,
    pub y_offset: f32,
}

impl FadeText {
    pub fn new(text: impl Into<String>, font_size: f32, font_weight: FontWeight, color: Color) -> Self {
        Self {
            text: text.into(),
            font_size,
            font_weight,
            color,
            fade_px: 20.0,
            y_offset: 0.0,
        }
    }

    pub fn fade_px(mut self, px: f32) -> Self {
        self.fade_px = px;
        self
    }

    pub fn y_offset(mut self, offset: f32) -> Self {
        self.y_offset = offset;
        self
    }
}

impl Component for FadeText {
    fn render(&self) -> impl IntoElement {
        let text = self.text.clone();
        let font_size = self.font_size;
        let font_weight = self.font_weight;
        let color = self.color;
        let fade_px = self.fade_px;
        let y_offset = self.y_offset;

        rect()
            .width(Size::flex(1.0))
            .height(Size::fill())
            .overflow(Overflow::Clip)
            .background(Fill::Callback(RenderCallback::new(move |ctx| {
                let RenderTarget::Background {
                    canvas,
                    font_collection,
                } = &mut ctx.target
                else {
                    return;
                };
                let w = ctx.size.width;
                let h = ctx.size.height;
                if w <= 1.0 || h <= 1.0 || text.is_empty() {
                    return;
                }

                let base_color = to_sk_color(color, 1.0);
                let mut paint = sk::Paint::default();
                paint.set_anti_alias(true);
                paint.set_color(base_color);

                let mut text_style = sk::TextStyle::new();
                let families: Vec<String> = default_fonts().iter().map(|family| family.to_string()).collect();
                text_style.set_font_families(&families);
                text_style.set_font_size(font_size);
                text_style.set_font_style(sk::FontStyle::new(
                    sk::Weight::from(i32::from(font_weight)),
                    sk::Width::NORMAL,
                    sk::Slant::Upright,
                ));
                let layout = |text_style: &sk::TextStyle| {
                    let mut paragraph_style = sk::ParagraphStyle::new();
                    paragraph_style.set_max_lines(1);
                    paragraph_style.set_text_style(text_style);
                    let mut builder = sk::ParagraphBuilder::new(&paragraph_style, &**font_collection);
                    builder.push_style(text_style);
                    builder.add_text(&text);
                    let mut paragraph = builder.build();
                    // One line, laid out unlimited: the box clips and fades it.
                    paragraph.layout(1.0e6);
                    paragraph
                };
                let measured = layout(&text_style);
                let text_w = measured.max_intrinsic_width();
                let top = (h - measured.height()) * 0.5 + y_offset;

                // Wider than the box: fade the right edge out.
                let paragraph = if text_w > w - 1.0 {
                    let fade_width = fade_px.min(w * 0.45).max(6.0);
                    let solid_stop = ((w - fade_width) / w).clamp(0.0, 0.96);
                    let colors = [
                        sk::Color4f::from(base_color),
                        sk::Color4f::from(base_color),
                        sk::Color4f::from(to_sk_color(color, 0.0)),
                    ];
                    let positions = [0.0_f32, solid_stop, 1.0_f32];
                    let grad = sk::gradient::Gradient::new(
                        sk::gradient::Colors::new(&colors, Some(&positions), sk::TileMode::Clamp, None),
                        sk::gradient::Interpolation::default(),
                    );
                    if let Some(shader) = sk::gradient::shaders::linear_gradient(
                        (sk::Point::new(0.0, 0.0), sk::Point::new(w, 0.0)),
                        &grad,
                        None,
                    ) {
                        paint.set_shader(shader);
                    }
                    let mut faded = text_style.clone();
                    faded.set_foreground_paint(&paint);
                    layout(&faded)
                } else {
                    let mut solid = text_style.clone();
                    solid.set_foreground_paint(&paint);
                    layout(&solid)
                };

                canvas.save();
                canvas.clip_rect(sk::Rect::from_xywh(0.0, 0.0, w, h), None, false);
                paragraph.paint(canvas, sk::Point::new(0.0, top));
                canvas.restore();
            })))
    }
}
