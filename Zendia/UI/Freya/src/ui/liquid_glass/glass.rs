/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The material itself, as SwiftUI's `glassEffect` and glisse's `Glass`: a surface that bends, frosts and lights what's
//! behind it, in the shape its corner radius gives it.
//!
//! Over a [`GlassBackdrop`] with a picture the glass draws its whole face from the picture's pixels (optics.rs), as
//! glisse does in every browser. Over anything else it filters what was drawn behind it with the same lens, as
//! glisse does in Chromium: frosted, bent at the rim, brightened and saturated, then tinted. Either way its rim is
//! painted over it, lit from the top left.

use freya::prelude::*;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::{Canvas, ImageFilter, Paint, Rect as SkRect, image_filters};

use super::adapt::{Adaptation, SMALL_GLASS, use_adaptation};
use super::appearance::{GlassAppearance, use_glass_appearance};
use super::corners::{ContainerCorner, Corners, use_container_corner, use_provide_glass_corners};
use super::filters::{self, FitInput, LensOver, Placed};
use super::geometry::Shape;
use super::maps::{GLASS, along_rim_map, depth_of, rim_map};
use super::optics::{OpticLayer, Optics, draw_optics};
use super::picture::{GlassBackdrop, GlassPicture, try_use_glass_backdrop};
use super::press::{PressState, use_press};
use super::skia::{cached_image, draw_stretched, image_from_rgba};
use super::spring::{Transition, use_transition};
use super::tokens::{GlassTokens, Rgba, TRANSPARENT, rgb, use_glass_tokens, use_provide_glass_tokens};

/// How the light catches a rim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RimLit {
    /// iOS's: a line at the very edge, brightest along the sides facing the light, over the glass's edge line.
    Edge { edge: Rgba },
    /// macOS's field glass: lit along the top and bottom, with a soft glow inside.
    Along,
}

/// Everything glass reads off its CSS in glisse, resolved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassMaterial {
    /// The glass's background colour, which tints it.
    pub tint: Rgba,
    /// `--lg-blur`: how far it frosts, px.
    pub blur: f32,
    /// `--lg-gain` and `--lg-saturate` (or `--lg-filter`'s `brightness()` and `saturate()`).
    pub gain: f32,
    pub saturate: f32,
    /// `--lg-glass-depth`: the bevel's width as a share of half the shorter side; `None` is the glass's own.
    pub depth: Option<f32>,
    /// `--lg-glass-bend`: how far the rim reaches, as a share of the bevel's width.
    pub bend: Option<f32>,
    /// `--lg-glass-dispersion`.
    pub dispersion: Option<f32>,
    /// `--lg-glass-zoom`.
    pub zoom: f32,
    /// `--lg-rim-shine`.
    pub rim_shine: f32,
    pub rim_lit: RimLit,
    /// The page's `--lg-lens-shine`, which says whether the page is light (below 0) or dark.
    pub lens_shine: f32,
    /// Whether it bends at all (`data-glisse-refraction`).
    pub refraction: bool,
    /// How far it has materialized, 0 (not there) to 1: its bevel, bend, frost, tint and rim come in together, so it
    /// appears by bending light in rather than by fading.
    pub presence: f32,
}

/// Apple's two glasses, as SwiftUI names them, and the one every control is made of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassVariant {
    /// The glass the controls are made of.
    #[default]
    Default,
    /// Frosts what's behind it, so anything reads on it.
    Regular,
    /// Lets what's behind it through, bent at the rim but hardly softened.
    Clear,
}

impl GlassMaterial {
    /// `.lg-glass` with a variant and an optional tint, in a theme.
    pub fn of(tokens: &GlassTokens, variant: GlassVariant, tint: Option<Rgba>) -> Self {
        let blur = match variant {
            GlassVariant::Default => 3.0,
            GlassVariant::Regular => 16.0,
            GlassVariant::Clear => 0.5,
        };
        let colour = match (tint, variant) {
            // As SwiftUI's tinted glass: nearly the colour itself on regular glass, more of what's behind on clear.
            (Some(tint), GlassVariant::Clear) => tint.mix(0.70, TRANSPARENT),
            (Some(tint), _) => tint.mix(0.86, TRANSPARENT),
            (None, GlassVariant::Clear) => tokens.glass_clear,
            (None, _) => tokens.glass,
        };
        Self {
            tint: colour,
            blur,
            gain: 1.0,
            saturate: 1.5,
            depth: None,
            bend: None,
            dispersion: None,
            zoom: 1.0,
            rim_shine: tokens.rim_shine,
            rim_lit: RimLit::Edge { edge: tokens.edge },
            lens_shine: tokens.lens_shine,
            refraction: true,
            presence: 1.0,
        }
    }

    /// A field's glass (an input's, a tab bar's): its tint, saturation, gain, and a rim lit along the top and bottom.
    pub fn field(tokens: &GlassTokens) -> Self {
        Self {
            tint: tokens.field_glass,
            saturate: tokens.field_saturate,
            gain: tokens.field_gain,
            rim_shine: tokens.field_shine,
            rim_lit: RimLit::Along,
            ..Self::of(tokens, GlassVariant::Default, None)
        }
    }

    /// The person's settings (see [`GlassAppearance`]): more tint and frost along the transparency slider and with
    /// Reduce Transparency, Clear glass made Regular when transparency is reduced, a brighter rim for separation (as
    /// macOS 27), and a window out of focus receding: flatter, less lit. `optical` glass (a lens, a loupe) is for
    /// seeing through and keeps its clarity.
    pub fn with_appearance(
        mut self,
        appearance: &GlassAppearance,
        tokens: &GlassTokens,
        variant: GlassVariant,
        optical: bool,
    ) -> Self {
        if !appearance.window_focused {
            self.rim_shine *= 0.5;
            self.saturate = 1.0 + (self.saturate - 1.0) * 0.4;
        }
        if optical {
            return self;
        }
        let t = appearance.effective_tinting();
        let clear = variant == GlassVariant::Clear;
        if clear && appearance.reduces_transparency() {
            // Clear isn't offered when transparency is reduced: it becomes the frosted glass.
            self.tint = tokens.glass;
            self.blur = 16.0;
        }
        if clear && !appearance.reduces_transparency() {
            // Clear stays mostly clear: it's only used over media, under its dimming layer.
            self.tint.a += (0.4f32.max(self.tint.a) - self.tint.a) * t * 0.6;
            self.blur += (6.0 - self.blur).max(0.0) * t;
        } else {
            self.tint.a += (0.9f32.max(self.tint.a) - self.tint.a) * t;
            self.blur += (20.0 - self.blur).max(0.0) * t;
        }
        let blur_scale = appearance.blur_scale.clamp(0.0, 2.0);
        if (blur_scale - 1.0).abs() > f32::EPSILON {
            self.blur = (self.blur * blur_scale).clamp(0.0, 48.0);
        }
        if appearance.reduces_transparency() {
            self.tint.a = self.tint.a.max(0.92);
            self.blur = self.blur.max(24.0);
        }
        if appearance.increase_contrast {
            self.saturate = 1.0;
            self.gain = 1.0;
        } else if appearance.adaptive {
            // macOS 27's brighter specular highlights (with its darkened edge, part of adaptive glass; without
            // adaptivity the material is glisse's own).
            self.rim_shine = (self.rim_shine * 1.4).min(1.0);
        }
        if !appearance.window_focused {
            self.tint.a = (self.tint.a + 0.08).min(1.0);
        }
        self
    }

    /// What's behind it: over busy content (text, detailed pictures) it frosts and tints a little more, so what's on it
    /// stays legible while as much of the content as possible still shows.
    pub fn adapted(mut self, adaptation: &Adaptation) -> Self {
        if !adaptation.active {
            return self;
        }
        let busy = adaptation.busy.clamp(0.0, 1.0);
        self.tint.a += (1.0 - self.tint.a) * 0.22 * busy;
        self.blur += 4.0 * busy;
        if !adaptation.flips {
            // Glass that keeps its light or dark over content of the other (a light menu over a dark page): its
            // tint thickens so what's on it keeps its contrast, Apple's "tint and dynamic range shift" for large glass.
            let glass_light = self.lens_shine < 0.0;
            let against = if glass_light {
                1.0 - adaptation.light
            } else {
                adaptation.light
            };
            let t = ((against - 0.45) / 0.4).clamp(0.0, 1.0);
            let t = t * t * (3.0 - 2.0 * t);
            // Enough to keep text legible, not so much that the glass turns into a solid card.
            self.tint.a += (0.66f32.max(self.tint.a) - self.tint.a) * t;
        }
        self
    }
}

/// Clear glass's dimming layer over bright content: Apple's 35% black.
pub const CLEAR_DIMMING: f32 = 0.35;

/// How much of its dimming layer Clear glass needs over content this light: none over dark content, all of it over
/// bright content.
pub fn clear_dimming(light: f32) -> f32 {
    // White glyphs lose contrast quickly: the dimming is all there by middle grey.
    let t = ((light - 0.25) / (0.5 - 0.25)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Drawing pixels to the logical px for glass's maps and shader: glisse's `min(devicePixelRatio, 2)`.
pub fn density(scale_factor: f64) -> f32 {
    (scale_factor as f32).clamp(1.0, 2.0)
}

/// The rim's picture for a shape, drawn once and kept (glisse's `rimPicture`).
pub fn rim_image(shape: &Shape, shine: f32, lit: RimLit, scale_factor: f64) -> Option<skia_safe::Image> {
    // Rims are drawn at up to 3x, as glisse draws them.
    let density = scale_factor.clamp(1.0, 3.0);
    let shine = shine.clamp(0.0, 1.0) as f64;
    match lit {
        RimLit::Edge { edge } => {
            let key = format!("rim|{}|{}|{:?}|{}", shape.key(), shine, edge, density);
            cached_image(&key, || {
                image_from_rgba(&rim_map(
                    shape,
                    shine,
                    density,
                    [edge.r as f64, edge.g as f64, edge.b as f64, edge.a as f64],
                ))
            })
        }
        RimLit::Along => {
            let key = format!("rim-along|{}|{}|{}", shape.key(), shine, density);
            cached_image(&key, || image_from_rgba(&along_rim_map(shape, shine, density)))
        }
    }
}

/// Where a drawing is on screen: its box in device pixels, past every scale on it, and the window's scale factor.
#[derive(Clone, Copy, Debug)]
pub struct Visual {
    pub device: SkRect,
    pub scale_factor: f32,
}

impl Visual {
    /// The box the canvas's local `width` by `height` px cover on screen.
    pub fn of(canvas: &Canvas, width: f32, height: f32, scale_factor: f64) -> Self {
        let matrix = canvas.local_to_device_as_3x3();
        let (device, _) = matrix.map_rect(SkRect::from_wh(width, height));
        Self {
            device,
            scale_factor: scale_factor as f32,
        }
    }

    /// Its size as drawn, in logical px.
    pub fn size(&self) -> (f32, f32) {
        (
            self.device.width() / self.scale_factor,
            self.device.height() / self.scale_factor,
        )
    }

    /// Sets the canvas to draw in logical px from the drawing's top left as it stands on screen, unscaled by any
    /// effect: as glisse's canvas, sized to the glass's bounding box. Restore with the returned count.
    pub fn enter(&self, canvas: &Canvas) -> usize {
        let count = canvas.save();
        canvas.reset_matrix();
        canvas.translate((self.device.left, self.device.top));
        canvas.scale((self.scale_factor, self.scale_factor));
        count
    }

    /// A device-pixel rect, in logical px from the drawing's top left.
    pub fn local(&self, device: SkRect) -> SkRect {
        SkRect::from_xywh(
            (device.left - self.device.left) / self.scale_factor,
            (device.top - self.device.top) / self.scale_factor,
            device.width() / self.scale_factor,
            device.height() / self.scale_factor,
        )
    }
}

/// Glass's optics read off its material (glisse's optics `read()`, with no `tune`).
pub fn optics_for(shape: &Shape, drawn: (f32, f32), material: &GlassMaterial, density: f32) -> Optics {
    let own = depth_of(shape, &GLASS) as f32;
    let presence = material.presence.clamp(0.0, 1.0);
    let depth = match material.depth {
        Some(share) => share.clamp(0.0, 1.0) * shape.shorter() / 2.0,
        None => own,
    } * presence;
    let strength = material.bend.unwrap_or(GLASS.strength as f32);
    let reach = strength * own;
    let bend = (reach / own.max(0.001)) * depth * 0.5 * bending_in(presence);
    Optics {
        shape: *shape,
        drawn,
        depth,
        bend,
        dispersion: material.dispersion.unwrap_or(GLASS.dispersion as f32).max(0.0),
        blur: material.blur * presence,
        zoom: 1.0 + (material.zoom.clamp(0.25, 8.0) - 1.0) * presence,
        saturation: 1.0 + (material.saturate - 1.0) * presence,
        gain: 1.0 + (material.gain - 1.0) * presence,
        rim: 0.0,
        tint: material.tint.fade(presence).unit(),
        layers: Vec::new(),
        density,
        field: None,
    }
}

/// While glass materializes its rim bends a little harder than at rest, then settles: light is bent in.
fn bending_in(presence: f32) -> f32 {
    if presence >= 1.0 {
        1.0
    } else {
        1.0 + 0.8 * (1.0 - presence)
    }
}

/// What glass needs drawn under it: the picture it stands over, and where (logical px from its top left as drawn).
pub fn backdrop_under(
    backdrop: Option<&GlassBackdrop>,
    visual: &Visual,
) -> Option<(std::rc::Rc<GlassPicture>, SkRect)> {
    let (picture, placed) = backdrop?.placed()?;
    Some((picture, visual.local(placed)))
}

// Glass above this area, in px, frosts what's behind it and keeps its painted rim, but doesn't bend. glisse stops at
// 80,000 px² to spare browsers; on Skia the bend is one displacement over a map drawn once per shape, and its bevel is
// capped at 36px, so a menu, a panel or the URL bar bends at its rim as small glass does. Only a whole window doesn't.
const VAST: f32 = 2_500_000.0;

/// Draws glass of `shape` (its own size) on the canvas, which is set at its top left and clipped to it, as it stands
/// on screen. Returns the box it was drawn in.
pub fn paint_glass(
    canvas: &Canvas,
    scale_factor: f64,
    shape: &Shape,
    material: &GlassMaterial,
    backdrop: Option<&GlassBackdrop>,
    layers: &[OpticLayer],
) -> Visual {
    let visual = Visual::of(canvas, shape.width, shape.height, scale_factor);
    if material.presence <= 0.0 {
        return visual;
    }
    let restore = visual.enter(canvas);
    let drawn = visual.size();
    let density = density(scale_factor);
    let mut whole = false;
    if let Some((picture, placed)) = backdrop_under(backdrop, &visual) {
        let mut optics = optics_for(shape, drawn, material, density);
        optics.layers = layers.to_vec();
        whole = draw_optics(canvas, &optics, Some((&picture, placed)));
    }
    if !whole {
        paint_backdrop_filtered(canvas, shape, drawn, material, density);
        // The glass's own background over its filtered backdrop.
        let mut tint = Paint::default();
        tint.set_anti_alias(true);
        tint.set_color(material.tint.fade(material.presence).sk());
        canvas.draw_rect(SkRect::from_wh(drawn.0, drawn.1), &tint);
    }
    if let Some(rim) = rim_image(shape, material.rim_shine, material.rim_lit, scale_factor) {
        draw_stretched(
            canvas,
            &rim,
            SkRect::from_wh(drawn.0, drawn.1),
            material.presence.min(1.0),
        );
    }
    canvas.restore_to_count(restore);
    visual
}

/// Draws glass in any shape: what `draw` paints (in any colour, on a canvas set to the shape's own `size`, logical
/// px), at the canvas's origin, as it stands on screen. `key` names the shape and its size, to keep its field.
///
/// Over a picture the bevel follows the shape's outline, as a rounded box's follows its corners: it's `depth` (a
/// share of half the shape's thickest stroke, 0.6 by default as for a box) wide, and the rim catches the light at
/// `rim`. Over anything else the shape is only tinted: bending through an outline needs the picture's pixels.
#[allow(clippy::too_many_arguments)]
pub fn paint_shaped_glass(
    canvas: &Canvas,
    scale_factor: f64,
    key: &str,
    size: (f32, f32),
    draw: &dyn Fn(&Canvas),
    material: &GlassMaterial,
    backdrop: Option<&GlassBackdrop>,
    rim: f32,
) -> Visual {
    let visual = Visual::of(canvas, size.0, size.1, scale_factor);
    if material.presence <= 0.0 || size.0 <= 0.0 || size.1 <= 0.0 {
        return visual;
    }
    let restore = visual.enter(canvas);
    let drawn = visual.size();
    let density = density(scale_factor);
    let face = (
        (drawn.0 * density).round().max(1.0) as u32,
        (drawn.1 * density).round().max(1.0) as u32,
    );
    let mut whole = false;
    if let Some((picture, placed)) = backdrop_under(backdrop, &visual)
        && let Some(field) = super::field::shape_field(key, size, face, |canvas| draw(canvas))
    {
        let shape = Shape::new(size.0, size.1, 0.0);
        let mut optics = optics_for(&shape, drawn, material, density);
        // Face pixels to the shape's own px.
        let scale = (drawn.0.min(drawn.1) / size.0.min(size.1)) * density;
        let deepest = field.deepest / scale.max(1e-3);
        let presence = material.presence.clamp(0.0, 1.0);
        let share = material.depth.unwrap_or(2.0 * GLASS.depth as f32).clamp(0.0, 1.0);
        let depth = share * deepest * presence;
        let strength = material.bend.unwrap_or(GLASS.strength as f32);
        optics.depth = depth;
        optics.bend = strength * 0.5 * depth * bending_in(presence);
        optics.rim = rim * presence;
        optics.field = Some(field);
        whole = draw_optics(canvas, &optics, Some((&picture, placed)));
    }
    if !whole {
        // The shape, filled with the glass's tint.
        canvas.save_layer(&SaveLayerRec::default());
        canvas.scale((drawn.0 / size.0, drawn.1 / size.1));
        draw(canvas);
        let mut tint = Paint::default();
        tint.set_color(material.tint.fade(material.presence).sk());
        tint.set_blend_mode(skia_safe::BlendMode::SrcIn);
        canvas.draw_rect(SkRect::from_wh(size.0, size.1), &tint);
        canvas.restore();
    }
    canvas.restore_to_count(restore);
    visual
}

/// Frosts, bends, brightens and saturates what was drawn behind the glass (Chromium's `backdrop-filter`), in the
/// glass's drawn box.
pub fn paint_backdrop_filtered(
    canvas: &Canvas,
    shape: &Shape,
    drawn: (f32, f32),
    material: &GlassMaterial,
    density: f32,
) {
    let presence = material.presence.clamp(0.0, 1.0);
    let bends = material.refraction && shape.width * shape.height <= VAST && presence > 0.0;
    let input = FitInput {
        page_shine: material.lens_shine,
        strength: material.bend,
        dispersion: material.dispersion,
        bends,
        density,
    };
    let blur = material.blur * presence;
    let frost = if blur > 0.0 {
        image_filters::blur((blur, blur), skia_safe::TileMode::Clamp, None, None)
    } else {
        None
    };
    let scale = drawn.0.min(drawn.1) / shape.shorter().max(0.001);
    let fit = filters::fit(shape, &GLASS, &input);
    // The backdrop `source` gives, displaced through the lens at the rim.
    let bend = |source: Option<ImageFilter>| -> Option<ImageFilter> {
        let fit = fit.as_ref()?;
        if fit.reach <= 0.0 {
            return None;
        }
        let placed = Placed {
            x: 0.0,
            y: 0.0,
            width: drawn.0,
            height: drawn.1,
            reach: fit.reach * scale * presence * bending_in(presence),
            dispersion: fit.dispersion,
            blur: 0.0,
            light: 1.0,
        };
        let graph = filters::build(&[LensOver { fit, placed }], drawn.0, drawn.1, false)?;
        Some(compose(graph, source))
    };
    let large = shape.shorter() > super::adapt::SMALL_GLASS && blur > 4.0;
    let lens = if large && bends {
        // Large frosted glass, as Apple's: frosted through its body, while along the rim, within its bevel, the lens
        // bends a barely softened backdrop, so what's behind is refracted and sharp at the edge rather than lost in
        // the frost. The two meet through a soft band.
        let band = (depth_of(shape, &GLASS) as f32).max(8.0);
        let rim = bend(image_filters::blur(
            (1.2 * presence, 1.2 * presence),
            skia_safe::TileMode::Clamp,
            None,
            None,
        ));
        match (rim, rim_band_mask(shape, band, density)) {
            (Some(rim), Some(mask)) => {
                let region = SkRect::from_wh(drawn.0, drawn.1);
                let mut matrix =
                    skia_safe::Matrix::scale((drawn.0 / mask.width() as f32, drawn.1 / mask.height() as f32));
                matrix.pre_translate((0.0, 0.0));
                let mask_filter = mask
                    .to_shader(
                        (skia_safe::TileMode::Clamp, skia_safe::TileMode::Clamp),
                        skia_safe::SamplingOptions::new(skia_safe::FilterMode::Linear, skia_safe::MipmapMode::None),
                        &matrix,
                    )
                    .and_then(|shader| image_filters::shader(shader, region));
                let ring = image_filters::blend(skia_safe::BlendMode::SrcIn, mask_filter, Some(rim), region);
                image_filters::blend(skia_safe::BlendMode::SrcOver, frost.clone(), ring, region)
            }
            _ => frost.clone(),
        }
    } else {
        bend(frost.clone()).or_else(|| frost.clone())
    };
    let filter = filters::finish(
        1.0 + (material.gain - 1.0) * presence,
        1.0 + (material.saturate - 1.0) * presence,
        lens,
    );
    let Some(filter) = filter else {
        return;
    };
    let bounds = SkRect::from_wh(drawn.0, drawn.1);
    let rec = SaveLayerRec::default().bounds(&bounds).backdrop(&filter);
    canvas.save_layer(&rec);
    canvas.restore();
}

/// The rim band of large glass as an alpha image at the shape's own size (times `density`): opaque at the edge,
/// fading out `band` px in, where the frosted body takes over.
fn rim_band_mask(shape: &Shape, band: f32, density: f32) -> Option<skia_safe::Image> {
    let (width, height) = (shape.width, shape.height);
    if width < 2.0 || height < 2.0 {
        return None;
    }
    let key = format!("rimband|{}|{band:.1}|{density}", shape.key());
    cached_image(&key, || {
        let size = ((width * density).ceil() as i32, (height * density).ceil() as i32);
        let info = skia_safe::ImageInfo::new_a8(size);
        let mut surface = skia_safe::surfaces::raster(&info, None, None)?;
        let canvas = surface.canvas();
        canvas.scale((density, density));
        let most = width.min(height) / 2.0;
        let outer_radii = shape.radii.map(|r| {
            let v = r.min(most);
            skia_safe::Vector::new(v, v)
        });
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        canvas.draw_rrect(
            skia_safe::RRect::new_rect_radii(SkRect::from_wh(width, height), &outer_radii),
            &paint,
        );
        // The body, cut out with a soft edge so the bent rim fades into the frost.
        let inset = band * 0.75;
        let inner = SkRect::from_xywh(
            inset,
            inset,
            (width - 2.0 * inset).max(0.0),
            (height - 2.0 * inset).max(0.0),
        );
        let inner_radii = shape.radii.map(|r| {
            let v = (r.min(most) - inset).max(2.0);
            skia_safe::Vector::new(v, v)
        });
        let mut cut = Paint::default();
        cut.set_anti_alias(true);
        cut.set_blend_mode(skia_safe::BlendMode::DstOut);
        cut.set_mask_filter(skia_safe::MaskFilter::blur(
            skia_safe::BlurStyle::Normal,
            band * 0.3,
            false,
        ));
        canvas.draw_rrect(skia_safe::RRect::new_rect_radii(inner, &inner_radii), &cut);
        Some(surface.image_snapshot())
    })
}

/// `outer` reading what `inner` gives as its source.
fn compose(outer: ImageFilter, inner: Option<ImageFilter>) -> ImageFilter {
    match inner {
        Some(inner) => image_filters::compose(outer.clone(), inner).unwrap_or(outer),
        None => outer,
    }
}

/// glisse's `Glass`, made practical: a rect of glass over whatever is behind it, that adapts to it.
///
/// Size it with [`Glass::size`]; its corners come from [`Glass::corners`] (a capsule when left out; see
/// [`Corners`]) and [`Glass::corner_shape`]. Children are drawn on it, and read the glass's own colours: small glass
/// flips light and dark with what's behind it, and [`super::GlassText`] and [`super::GlassIcon`] flip with it.
#[derive(Clone, PartialEq)]
pub struct Glass {
    width: Size,
    height: Size,
    corners: Corners,
    corner_shape: f32,
    variant: GlassVariant,
    tint: Option<Rgba>,
    interactive: bool,
    adaptive: bool,
    optical: bool,
    shown: bool,
    material: Option<GlassMaterial>,
    tune: GlassTune,
    backdrop: Option<GlassBackdrop>,
    /// Frost what the window drew under it, not the picture behind the window: for glass laid over other glass (a
    /// submenu opened back over its menu), whose rows the picture does not hold and would show through sharp.
    frosts_ui: bool,
    scale: (f32, f32),
    padding: Gaps,
    press: Option<super::press::Press>,
    presence: f32,
    flips: bool,
    elevated: bool,
    clarity: f32,
    pops_in: bool,
    children: Vec<Element>,
    key: DiffKey,
}

/// Overrides of the glass's own settings, as glisse's custom properties set on it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlassTune {
    pub depth: Option<f32>,
    pub bend: Option<f32>,
    pub dispersion: Option<f32>,
    pub zoom: Option<f32>,
    pub blur: Option<f32>,
    pub gain: Option<f32>,
    pub saturate: Option<f32>,
    pub tint: Option<Rgba>,
    pub rim_shine: Option<f32>,
}

impl GlassTune {
    pub fn apply(&self, mut material: GlassMaterial) -> GlassMaterial {
        if self.depth.is_some() {
            material.depth = self.depth;
        }
        if self.bend.is_some() {
            material.bend = self.bend;
        }
        if self.dispersion.is_some() {
            material.dispersion = self.dispersion;
        }
        if let Some(zoom) = self.zoom {
            material.zoom = zoom;
        }
        if let Some(blur) = self.blur {
            material.blur = blur;
        }
        if let Some(gain) = self.gain {
            material.gain = gain;
        }
        if let Some(saturate) = self.saturate {
            material.saturate = saturate;
        }
        if let Some(tint) = self.tint {
            material.tint = tint;
        }
        if let Some(shine) = self.rim_shine {
            material.rim_shine = shine;
        }
        material
    }
}

impl ChildrenExt for Glass {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for Glass {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Default for Glass {
    fn default() -> Self {
        Self::new()
    }
}

impl Glass {
    pub fn new() -> Self {
        Self {
            width: Size::auto(),
            height: Size::auto(),
            corners: Corners::Capsule,
            corner_shape: 1.0,
            variant: GlassVariant::Default,
            tint: None,
            interactive: false,
            adaptive: true,
            optical: false,
            shown: true,
            material: None,
            tune: GlassTune::default(),
            backdrop: None,
            frosts_ui: false,
            scale: (1.0, 1.0),
            padding: Gaps::new_all(0.0),
            press: None,
            presence: 1.0,
            flips: true,
            elevated: false,
            clarity: 1.0,
            pops_in: false,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// A fixed size, px.
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Size::px(width);
        self.height = Size::px(height);
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn height(mut self, height: Size) -> Self {
        self.height = height;
        self
    }

    /// A fixed corner radius, px.
    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.corners = Corners::Fixed(radius);
        self
    }

    /// Its corners: fixed, a capsule (the default), or concentric with its container.
    pub fn corners(mut self, corners: Corners) -> Self {
        self.corners = corners;
        self
    }

    /// CSS's `corner-shape: superellipse(k)`: 1 round, 2 a squircle.
    pub fn corner_shape(mut self, k: f32) -> Self {
        self.corner_shape = k;
        self
    }

    pub fn variant(mut self, variant: GlassVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Tinted glass. Tint only a primary action: when every element is tinted, nothing stands out.
    pub fn tint(mut self, tint: Rgba) -> Self {
        self.tint = Some(tint);
        self
    }

    /// Answers a press as a control's glass does: lit under the pointer, grown, and pulled after a drag.
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
        self
    }

    /// Whether it adapts to what's behind it (on by default; see [`super::adapt`]).
    pub fn adaptive(mut self, adaptive: bool) -> Self {
        self.adaptive = adaptive;
        self
    }

    /// Glass for seeing through (a lens, a loupe): it doesn't adapt, and the transparency settings leave it clear.
    pub fn optical(mut self, optical: bool) -> Self {
        self.optical = optical;
        self
    }

    /// Whether it's there. Glass that comes and goes materializes, bending light in and out, rather than fading (or
    /// fades, with Reduce Motion).
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Sets the whole material, in place of the variant's.
    pub fn material(mut self, material: GlassMaterial) -> Self {
        self.material = Some(material);
        self
    }

    pub fn tune(mut self, tune: GlassTune) -> Self {
        self.tune = tune;
        self
    }

    /// Frosts what the window drew under it (its backdrop filter) instead of the picture behind the window.
    pub fn frosts_ui(mut self, frosts_ui: bool) -> Self {
        self.frosts_ui = frosts_ui;
        self
    }

    /// The backdrop it stands over, in place of the nearest provided one.
    pub fn backdrop(mut self, backdrop: GlassBackdrop) -> Self {
        self.backdrop = Some(backdrop);
        self
    }

    /// Scales it about its middle, children and all, as a CSS `scale`.
    pub fn scale(mut self, x: f32, y: f32) -> Self {
        self.scale = (x, y);
        self
    }

    pub fn padding(mut self, padding: impl Into<Gaps>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Whether small glass flips light and dark with what's behind it (the default). Turn it off for glass whose
    /// content is drawn in the theme's own colours rather than the glass's ([`super::GlassText`], [`super::GlassIcon`]):
    /// it keeps the theme's material, still adapting its frost and shadow.
    pub fn flips(mut self, flips: bool) -> Self {
        self.flips = flips;
        self
    }

    /// How much clearer than its variant's the glass is: its tint's opacity is scaled by this before the person's
    /// transparency setting applies, so a large surface can let more of what's behind it through, frosted.
    pub fn clarity(mut self, clarity: f32) -> Self {
        self.clarity = clarity.clamp(0.2, 1.0);
        self
    }

    /// Whether it pops in when it's mounted: it materializes as it grows from 90% on glass's opening spring, a little
    /// past full size and back (`MORPH_OPEN`), as a menu growing out of its button does; with Reduce Motion it only
    /// fades in. For floating glass that appears by being mounted.
    pub fn pops_in(mut self, pops_in: bool) -> Self {
        self.pops_in = pops_in;
        self
    }

    /// Glass that floats above everything else (a menu, a popover, a panel, a dialog): its shadow never falls below
    /// a floating surface's, so its edge still reads over a plain white page, where adaptive glass would otherwise
    /// let its shadow fade.
    pub fn elevated(mut self, elevated: bool) -> Self {
        self.elevated = elevated;
        self
    }

    /// Answers a press its control owns (see [`super::press::use_press`]): the control takes the pointer and the
    /// glass flexes, grows and lights with it. For a control that lifts into glass only while it's pressed.
    pub fn pressed_by(mut self, press: super::press::Press) -> Self {
        self.press = Some(press);
        self.interactive = true;
        self
    }

    /// How far it's there, 0 to 1, on top of [`Glass::shown`] and the container's: for glass that comes and goes
    /// with something it follows, as a control's lifted glass follows its press.
    pub fn presence(mut self, presence: f32) -> Self {
        self.presence = presence.clamp(0.0, 1.0);
        self
    }
}

/// How far the container glass stands in has materialized, 0 to 1: a popup, a menu or a sheet that comes and goes
/// provides it, so every piece of glass in it bends light in and out with it instead of fading (Freya draws an
/// element that fades into a layer of its own, where a backdrop filter would find nothing to frost).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassPresence(pub f32);

/// Provides how far the glass inside has materialized (see [`GlassPresence`]).
pub fn use_provide_glass_presence(presence: f32) {
    let presence = GlassPresence(presence.clamp(0.0, 1.0));
    let mut state = use_provide_context(|| State::create(presence));
    if *state.peek() != presence {
        state.set(presence);
    }
}

/// How far the nearest container that comes and goes has materialized; 1 when there's none.
pub fn use_inherited_presence() -> f32 {
    try_consume_context::<State<GlassPresence>>()
        .map(|state| state.read().0)
        .unwrap_or(1.0)
}

/// How far glass has materialized, 0 to 1: in over 0.38s, out over 0.26s.
fn use_presence(shown: bool) -> f32 {
    let mut presence: Transition = use_transition(if shown { 1.0 } else { 0.0 });
    let target = if shown { 1.0 } else { 0.0 };
    if presence.target() != target {
        if shown {
            presence.set(1.0, 0.38, [0.2, 0.8, 0.2, 1.0]);
        } else {
            presence.set(0.0, 0.26, [0.4, 0.0, 1.0, 1.0]);
        }
    }
    presence.value()
}

fn px_of(size: &Size) -> Option<f32> {
    match size {
        Size::Pixels(length) => Some(length.get()),
        _ => None,
    }
}

/// What glass draws around its edge.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Halo {
    /// Clear glass's local dimming, 0 to [`CLEAR_DIMMING`].
    dim: f32,
    /// The darkened edge's opacity (iOS and macOS 26.1 and later), separating glass from what's behind it.
    edge: f32,
}

/// The glass's shadow: iOS's, deeper for larger glass, rising over text and falling over a plain light page; fainter
/// in a window out of focus.
fn glass_shadow(
    tokens: &GlassTokens,
    adaptation: &Adaptation,
    shorter: f32,
    appearance: &GlassAppearance,
    presence: f32,
    elevated: bool,
) -> Option<Shadow> {
    let (alpha, y, blur) = if adaptation.active {
        let depth = ((shorter - 40.0) / 160.0).clamp(0.0, 1.0);
        let plain = ((adaptation.light - 0.7) / 0.2).clamp(0.0, 1.0) * (1.0 - adaptation.busy);
        let alpha = 0.07 * (1.0 + 1.6 * adaptation.busy) * (1.0 - 0.4 * plain) * (1.0 + 0.6 * depth);
        (alpha, 1.0 + 5.0 * depth, 3.0 + 21.0 * depth)
    } else {
        (tokens.drop.a, 1.0, 3.0)
    };
    // A floating surface keeps a floating surface's shadow: deeper in a dark theme, where shadows read less.
    let (alpha, y, blur) = if elevated {
        let least = if tokens.is_light() { 0.14 } else { 0.38 };
        (alpha.max(least), y.max(8.0), blur.max(28.0))
    } else {
        (alpha, y, blur)
    };
    let alpha = alpha * presence * if appearance.window_focused { 1.0 } else { 0.45 };
    (alpha > 0.002).then(|| {
        Shadow::new()
            .y(y)
            .blur(blur)
            .color(rgb(0.0, 0.0, 0.0).with_alpha(alpha.min(1.0)).color())
    })
}

/// The ink context of glass with this resting tint: its coat over anything at all, dark ink on light glass.
fn glass_ink(tint: Rgba, tokens: &GlassTokens, increase_contrast: bool) -> super::content::InkContext {
    let [r, g, b, a] = tint.unit();
    let backdrop = super::ink::Backdrop::coat(&[super::ink::Rgb::new(r, g, b)], a);
    let preferred = if tokens.is_light() {
        super::ink::Polarity::Dark
    } else {
        super::ink::Polarity::Light
    };
    super::content::InkContext::new(backdrop, preferred, increase_contrast)
}

impl Component for Glass {
    fn render(&self) -> impl IntoElement {
        let given = use_glass_tokens();
        let appearance = use_glass_appearance();
        let container = use_container_corner();
        let provided = try_use_glass_backdrop();
        let backdrop = if self.frosts_ui {
            None
        } else {
            self.backdrop.clone().or(provided)
        };
        let motion = !appearance.reduce_motion;
        let own_press = use_press(self.interactive && self.press.is_none(), motion);
        let owned = self.press.is_some();
        let press = self.press.unwrap_or(own_press);
        // Popping in: a spring from 0 to 1 started on mount, overshooting a little. Glass in a popup that comes and
        // goes already moves with it.
        let pops_in = self.pops_in && try_consume_context::<State<GlassPresence>>().is_none();
        let mut pop = super::spring::use_spring_spec(
            if pops_in { 0.0 } else { 1.0 },
            super::motion::tokens::MORPH_OPEN.motion(!motion),
        );
        if pops_in && pop.peek().target != 1.0 {
            pop.set(1.0, false, None);
        }
        let popped = pop.value();
        let presence = use_presence(self.shown) * use_inherited_presence() * self.presence * popped.clamp(0.0, 1.0);
        let mut measured = use_state(|| (0.0f32, 0.0f32));

        let width = px_of(&self.width).unwrap_or(measured.read().0);
        let height = px_of(&self.height).unwrap_or(measured.read().1);
        let shorter = width.min(height);
        // Not yet measured, it's taken as small.
        let small = shorter <= SMALL_GLASS;
        let clear = self.variant == GlassVariant::Clear && !appearance.reduces_transparency();
        // Clear glass doesn't flip: what's on it is always bold and bright, over its dimming layer.
        let (probe, adaptation) = use_adaptation(
            self.adaptive && !self.optical,
            small && !clear && self.flips,
            given.scheme,
            &appearance,
        );
        let mut tokens = adaptation.tokens(&given);
        // What's on Clear glass is always bold and bright, over its dimming layer.
        if clear && adaptation.active {
            tokens = GlassTokens::DARK;
        }
        if appearance.increase_contrast {
            tokens = tokens.contrasted();
        }

        let mut material = self
            .material
            .unwrap_or_else(|| GlassMaterial::of(&tokens, self.variant, self.tint));
        material.tint.a *= self.clarity;
        material = self.tune.apply(material);
        // What's on the glass reads ink solved against its resting coat (InkSystem.md section 6), over anything at all
        // behind it; the press's tint is left out so a press doesn't re-solve every frame.
        let resting = material
            .with_appearance(&appearance, &tokens, self.variant, self.optical)
            .adapted(&Adaptation {
                flips: adaptation.flips || clear,
                ..adaptation
            })
            .tint;
        super::content::use_provide_ink(
            super::ink::ink_enabled().then(|| glass_ink(resting, &tokens, appearance.increase_contrast)),
        );
        // Glass frosting the window's own UI only frosts it: bent along the rim, that UI's text would read sharp there.
        if self.frosts_ui {
            material.refraction = false;
        }
        // Pressed, interactive glass takes the active glass at once, and lets it go over 200ms.
        if self.interactive && self.tint.is_none() && self.material.is_none() {
            let active = match self.variant {
                GlassVariant::Clear => tokens.glass_clear_active,
                _ => tokens.glass_active,
            };
            material.tint = active.mix(press.active(), material.tint);
        }
        material = material
            .with_appearance(&appearance, &tokens, self.variant, self.optical)
            // Clear glass dims instead of thickening (its content is always light).
            .adapted(&Adaptation {
                flips: adaptation.flips || clear,
                ..adaptation
            });
        let dim = if clear && adaptation.active {
            clear_dimming(adaptation.light)
        } else {
            0.0
        };
        if dim > 0.0 {
            material.tint = material.tint.over(rgb(0.0, 0.0, 0.0).with_alpha(CLEAR_DIMMING * dim));
        }
        // With Reduce Motion it fades instead of materializing.
        material.presence = if motion { presence } else { 1.0 };
        let faded = if motion { 1.0 } else { presence };

        let edge = if appearance.increase_contrast || self.optical || !adaptation.active {
            0.0
        } else {
            (0.05 + 0.15 * adaptation.light) * if appearance.window_focused { 1.0 } else { 0.6 }
        };
        let halo = Halo {
            dim: CLEAR_DIMMING * dim * 0.6,
            edge,
        };

        let corners = self.corners;
        let corner_shape = self.corner_shape;
        let radii_of = move |width: f32, height: f32| corners.radii(width, height, container);
        let shape_of = move |width: f32, height: f32| {
            Shape::with_corner_radii(width, height, radii_of(width, height), corner_shape)
        };
        let highlight = press.highlight();
        let face = {
            let backdrop = backdrop.clone();
            let probe = probe.clone();
            let adapts = adaptation.active;
            RenderCallback::new(move |ctx| {
                let scale_factor = ctx.scale_factor;
                let shape = shape_of(ctx.size.width, ctx.size.height);
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    if adapts {
                        let visual = Visual::of(canvas, shape.width, shape.height, scale_factor);
                        probe.measure(canvas, visual.device);
                    }
                    let visual = paint_glass(canvas, scale_factor, &shape, &material, backdrop.as_ref(), &[]);
                    paint_press_light(canvas, &visual, &highlight, 180.0, [0.2, 0.07, 0.55]);
                }
            })
        };
        // What glass shows around its edge (the darkened edge, Clear glass's local dimming), as shadows of its face:
        // drawn outside it without taking any room. An element sized from the glass's measurement would, and an
        // auto-sized glass then grows a little more each frame (a right-anchored popover drifted left).
        let presence_drawn = material.presence;
        let mut around: Vec<Shadow> = Vec::new();
        if presence_drawn > 0.0 && halo.edge > 0.0 {
            around.push(
                Shadow::new()
                    .spread(1.0)
                    .color(rgb(0.0, 0.0, 0.0).with_alpha(halo.edge * presence_drawn).color()),
            );
            around.push(
                Shadow::new()
                    .spread(1.5)
                    .blur(3.0)
                    .color(rgb(0.0, 0.0, 0.0).with_alpha(halo.edge * 0.35 * presence_drawn).color()),
            );
        }
        if presence_drawn > 0.0 && halo.dim > 0.0 {
            around.push(
                Shadow::new()
                    .spread(6.0)
                    .blur(14.0)
                    .color(rgb(0.0, 0.0, 0.0).with_alpha(halo.dim * presence_drawn).color()),
            );
        }

        // A control that owns the press moves itself, glass and all.
        let (sx, sy) = if owned { self.scale } else { press.scale(self.scale) };
        // Materializing, it grows the last few percent into place; popping in, from 90% with the spring's overshoot.
        let grow = if motion { 0.94 + 0.06 * presence } else { 1.0 };
        let grow = if motion && pops_in {
            grow * (0.9 + 0.1 * popped)
        } else {
            grow
        };
        let (sx, sy) = (sx * grow, sy * grow);
        let (tx, ty) = if owned { (0.0, 0.0) } else { press.translate() };
        // Freya's clip is the corner radius; past half the shorter side it's a capsule. For split corners, resolve
        // exact per-corner radii so Skia never scales down the tight inner corners against an oversized outer radius.
        let (clip_radii, clip_max) = match self.corners {
            Corners::Capsule => (CornerRadius::new_all(1.0e4), shorter / 2.0),
            Corners::Split { .. } | Corners::SplitVertical { .. } => {
                let clip_h = if height > 0.0 { height } else { width.max(1.0) };
                let clip_w = if width > 0.0 { width } else { clip_h };
                let [tl, tr, br, bl] = radii_of(clip_w, clip_h);
                (CornerRadius::new(tl, tr, br, bl), tl.max(tr).max(br).max(bl))
            }
            _ => {
                let r = corners.radius(width.max(1.0), height.max(1.0), container);
                (CornerRadius::new_all(r), r)
            }
        };
        let gone = presence <= 0.0 && !self.shown;
        let shadow = glass_shadow(
            &tokens,
            &adaptation,
            shorter,
            &appearance,
            material.presence,
            self.elevated,
        );
        let fill_width = px_of(&self.width).is_some() || !matches!(self.width, Size::Inner);
        let fill_height = px_of(&self.height).is_some() || !matches!(self.height, Size::Inner);

        let surface = GlassSurface {
            around,
            width: if fill_width { Size::fill() } else { Size::auto() },
            height: if fill_height { Size::fill() } else { Size::auto() },
            radii: clip_radii,
            padding: self.padding,
            face: Fill::Callback(face),
            shadow,
            border: appearance.increase_contrast.then_some(tokens.edge),
            tokens,
            corner: ContainerCorner {
                radius: clip_max,
                inset: self.padding.top(),
            },
            content: if motion {
                ((presence - 0.35) / 0.65).clamp(0.0, 1.0)
            } else {
                1.0
            },
            children: if gone { Vec::new() } else { self.children.clone() },
        };

        let mut glass = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            .offset_x(tx)
            .offset_y(ty)
            .opacity(faded)
            .on_sized(move |event: Event<SizedEventData>| {
                let next = (event.area.width(), event.area.height());
                press.note_size(next);
                if *measured.peek() != next {
                    measured.set(next);
                }
            })
            .child(surface);
        if (sx, sy) != (1.0, 1.0) {
            glass = glass.scale((sx, sy));
        }
        if gone {
            return glass.interactive(false);
        }
        if owned {
            // Its control takes the pointer.
            return glass.interactive(false);
        }
        press.attach(glass)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The glass's face, and what it provides to what's on it: its colours (so glyphs flip with it) and its corners (so
/// glass inside can be concentric).
#[derive(Clone, PartialEq)]
struct GlassSurface {
    around: Vec<Shadow>,
    width: Size,
    height: Size,
    radii: CornerRadius,
    padding: Gaps,
    face: Fill,
    shadow: Option<Shadow>,
    border: Option<Rgba>,
    tokens: GlassTokens,
    corner: ContainerCorner,
    content: f32,
    children: Vec<Element>,
}

/// Says that what's inside stands on glass: controls there use fills and vibrancy rather than glass of their own
/// (never glass on glass).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InsideGlass(pub bool);

/// Whether this stands on a piece of glass ([`Glass`]'s face), rather than on the window.
pub fn use_inside_glass() -> bool {
    try_consume_context::<InsideGlass>().is_some_and(|inside| inside.0)
}

impl Component for GlassSurface {
    fn render(&self) -> impl IntoElement {
        use_provide_context(|| InsideGlass(true));
        use_provide_glass_tokens(self.tokens);
        use_provide_glass_corners(self.corner);
        let mut face = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            // Over its halo.
            .layer(Layer::Relative(2))
            .corner_radius(self.radii)
            .background(self.face.clone())
            .padding(self.padding)
            .color(self.tokens.foreground.color())
            .child(
                // Sized as the face is: filling a face of a set size, wrapping its content otherwise.
                rect()
                    .width(if self.width == Size::Inner {
                        Size::auto()
                    } else {
                        Size::fill()
                    })
                    .height(if self.height == Size::Inner {
                        Size::auto()
                    } else {
                        Size::fill()
                    })
                    .opacity(self.content)
                    .children(self.children.clone()),
            );
        if let Some(shadow) = &self.shadow {
            face = face.shadow(shadow.clone());
        }
        for shadow in &self.around {
            face = face.shadow(shadow.clone());
        }
        if let Some(border) = self.border {
            face = face.border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border.color()),
            );
        }
        face
    }
}

/// The light under a pressed control (`.lg-glass::after`): a radial glow about the pointer, faded in and out.
pub fn paint_press_light(canvas: &Canvas, visual: &Visual, light: &PressState, radius: f32, stops: [f32; 3]) {
    if light.opacity <= 0.0 {
        return;
    }
    let (width, height) = visual.size();
    let restore = visual.enter(canvas);
    let centre = (light.x * width, light.y * height);
    let colours = [
        skia_safe::Color4f::new(1.0, 1.0, 1.0, stops[0]),
        skia_safe::Color4f::new(1.0, 1.0, 1.0, stops[1]),
        skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.0),
    ];
    let Some(shader) = super::skia::radial(centre, radius, &colours, &[0.0, stops[2], 1.0]) else {
        canvas.restore_to_count(restore);
        return;
    };
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_shader(shader);
    paint.set_alpha_f(light.opacity);
    canvas.draw_rect(SkRect::from_wh(width, height), &paint);
    canvas.restore_to_count(restore);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::liquid_glass::appearance::GlassAppearance;

    #[test]
    fn clear_dims_only_bright_content() {
        assert_eq!(clear_dimming(0.1), 0.0);
        assert_eq!(clear_dimming(0.9), 1.0);
        assert!(clear_dimming(0.375) > 0.3 && clear_dimming(0.375) < 0.7);
    }

    #[test]
    fn tinting_and_reduced_transparency_frost() {
        let tokens = GlassTokens::LIGHT;
        let base = GlassMaterial::of(&tokens, GlassVariant::Regular, None);
        let clearest = GlassAppearance {
            tinting: 0.0,
            ..GlassAppearance::default()
        };
        let same = base.with_appearance(&clearest, &tokens, GlassVariant::Regular, false);
        assert_eq!(same.tint, base.tint);
        assert_eq!(same.blur, base.blur);
        let reduced = GlassAppearance {
            reduce_transparency: true,
            ..GlassAppearance::default()
        };
        let frosted = base.with_appearance(&reduced, &tokens, GlassVariant::Regular, false);
        assert!(frosted.tint.a >= 0.92 && frosted.blur >= 24.0);
        // Clear becomes the frosted glass when transparency is reduced.
        let clear = GlassMaterial::of(&tokens, GlassVariant::Clear, None).with_appearance(
            &reduced,
            &tokens,
            GlassVariant::Clear,
            false,
        );
        assert!(clear.tint.a >= 0.92);
        // A lens keeps its clarity.
        let lens = base.with_appearance(&reduced, &tokens, GlassVariant::Default, true);
        assert_eq!(lens.tint, base.tint);
        // Blur scale adjusts frost blur while default 1.0 preserves native blur identically.
        let zero_blur = GlassAppearance {
            blur_scale: 0.0,
            ..GlassAppearance::default()
        };
        assert_eq!(
            base.with_appearance(&zero_blur, &tokens, GlassVariant::Regular, false)
                .blur,
            0.0
        );
        let double_blur = GlassAppearance {
            blur_scale: 2.0,
            ..GlassAppearance::default()
        };
        let default_blur = base
            .with_appearance(&GlassAppearance::default(), &tokens, GlassVariant::Regular, false)
            .blur;
        assert!(
            base.with_appearance(&double_blur, &tokens, GlassVariant::Regular, false)
                .blur
                > default_blur
        );
    }
}
