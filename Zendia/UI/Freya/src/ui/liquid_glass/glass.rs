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

use super::filters::{self, FitInput, LensOver, Placed};
use super::geometry::Shape;
use super::maps::{GLASS, along_rim_map, depth_of, rim_map};
use super::optics::{OpticLayer, Optics, draw_optics};
use super::picture::{GlassBackdrop, GlassPicture, try_use_glass_backdrop};
use super::press::{PressState, use_press};
use super::skia::{cached_image, draw_stretched, image_from_rgba};
use super::tokens::{GlassTokens, Rgba, TRANSPARENT, use_glass_tokens};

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
    let depth = match material.depth {
        Some(share) => share.clamp(0.0, 1.0) * shape.shorter() / 2.0,
        None => own,
    };
    let strength = material.bend.unwrap_or(GLASS.strength as f32);
    let reach = strength * own;
    let bend = (reach / own.max(0.001)) * depth * 0.5;
    Optics {
        shape: *shape,
        drawn,
        depth,
        bend,
        dispersion: material.dispersion.unwrap_or(GLASS.dispersion as f32).max(0.0),
        blur: material.blur,
        zoom: material.zoom.clamp(0.25, 8.0),
        saturation: material.saturate,
        gain: material.gain,
        rim: 0.0,
        tint: material.tint.unit(),
        layers: Vec::new(),
        density,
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

// Glass above this area, in px, frosts what's behind it and keeps its painted rim, but doesn't bend (glisse's VAST).
const VAST: f32 = 80_000.0;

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
        tint.set_color(material.tint.sk());
        canvas.draw_rect(SkRect::from_wh(drawn.0, drawn.1), &tint);
    }
    if let Some(rim) = rim_image(shape, material.rim_shine, material.rim_lit, scale_factor) {
        draw_stretched(canvas, &rim, SkRect::from_wh(drawn.0, drawn.1), 1.0);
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
    let bends = material.refraction && shape.width * shape.height <= VAST;
    let input = FitInput {
        page_shine: material.lens_shine,
        strength: material.bend,
        dispersion: material.dispersion,
        bends,
        density,
    };
    let frost = if material.blur > 0.0 {
        image_filters::blur((material.blur, material.blur), skia_safe::TileMode::Clamp, None, None)
    } else {
        None
    };
    let scale = drawn.0.min(drawn.1) / shape.shorter().max(0.001);
    let lens = filters::fit(shape, &GLASS, &input).and_then(|fit| {
        if fit.reach <= 0.0 {
            return frost.clone();
        }
        // The bent backdrop: what the blur gives, displaced through the lens.
        let placed = Placed {
            x: 0.0,
            y: 0.0,
            width: drawn.0,
            height: drawn.1,
            reach: fit.reach * scale,
            dispersion: fit.dispersion,
            blur: 0.0,
            light: 1.0,
        };
        let graph = filters::build(&[LensOver { fit: &fit, placed }], drawn.0, drawn.1, false)?;
        Some(compose(graph, frost.clone()))
    });
    let filter = filters::finish(material.gain, material.saturate, lens.or(frost));
    let Some(filter) = filter else {
        return;
    };
    let bounds = SkRect::from_wh(drawn.0, drawn.1);
    let rec = SaveLayerRec::default().bounds(&bounds).backdrop(&filter);
    canvas.save_layer(&rec);
    canvas.restore();
}

/// `outer` reading what `inner` gives as its source.
fn compose(outer: ImageFilter, inner: Option<ImageFilter>) -> ImageFilter {
    match inner {
        Some(inner) => image_filters::compose(outer.clone(), inner).unwrap_or(outer),
        None => outer,
    }
}

/// glisse's `Glass`: a rect of glass over whatever is behind it.
///
/// Size it with [`Glass::size`]; its corners come from [`Glass::corner_radius`] (a capsule when left out) and
/// [`Glass::corner_shape`]. Children are drawn on it.
#[derive(Clone, PartialEq)]
pub struct Glass {
    width: Size,
    height: Size,
    radius: Option<f32>,
    corner_shape: f32,
    variant: GlassVariant,
    tint: Option<Rgba>,
    interactive: bool,
    material: Option<GlassMaterial>,
    tune: GlassTune,
    backdrop: Option<GlassBackdrop>,
    scale: (f32, f32),
    padding: Gaps,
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
            radius: None,
            corner_shape: 1.0,
            variant: GlassVariant::Default,
            tint: None,
            interactive: false,
            material: None,
            tune: GlassTune::default(),
            backdrop: None,
            scale: (1.0, 1.0),
            padding: Gaps::new_all(0.0),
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

    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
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

    pub fn tint(mut self, tint: Rgba) -> Self {
        self.tint = Some(tint);
        self
    }

    /// Answers a press as a control's glass does: lit under the pointer, grown, and pulled after a drag.
    pub fn interactive(mut self, interactive: bool) -> Self {
        self.interactive = interactive;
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
}

impl Component for Glass {
    fn render(&self) -> impl IntoElement {
        let tokens = use_glass_tokens();
        let provided = try_use_glass_backdrop();
        let press = use_press(self.interactive);
        let backdrop = self.backdrop.clone().or(provided);

        let mut material = self
            .material
            .unwrap_or_else(|| GlassMaterial::of(&tokens, self.variant, self.tint));
        material = self.tune.apply(material);
        // Pressed, interactive glass takes the active glass at once, and lets it go over 200ms.
        if self.interactive && self.tint.is_none() && self.material.is_none() {
            let active = match self.variant {
                GlassVariant::Clear => tokens.glass_clear_active,
                _ => tokens.glass_active,
            };
            material.tint = active.mix(press.active(), material.tint);
        }
        let highlight = press.highlight();
        let drop = tokens.drop;
        let (own_radius, corner_shape) = (self.radius, self.corner_shape);
        let shape_of = move |width: f32, height: f32| {
            let radius = own_radius.unwrap_or(width.min(height) / 2.0);
            Shape::with_corner_shape(width, height, radius, corner_shape)
        };
        let callback = {
            let backdrop = backdrop.clone();
            RenderCallback::new(move |ctx| {
                let scale_factor = ctx.scale_factor;
                let shape = shape_of(ctx.size.width, ctx.size.height);
                if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                    let visual = paint_glass(canvas, scale_factor, &shape, &material, backdrop.as_ref(), &[]);
                    paint_press_light(canvas, &visual, &highlight, 180.0, [0.2, 0.07, 0.55]);
                }
            })
        };

        let (sx, sy) = press.scale(self.scale);
        let (tx, ty) = press.translate();
        // Freya's clip is the corner radius; past half the shorter side it's a capsule.
        let radius = self.radius.unwrap_or(1.0e4);
        let mut glass = rect()
            .width(self.width.clone())
            .height(self.height.clone())
            .corner_radius(CornerRadius::new_all(radius))
            .background(Fill::Callback(callback))
            .padding(self.padding)
            .offset_x(tx)
            .offset_y(ty)
            .children(self.children.clone());
        if drop.a > 0.0 {
            glass = glass.shadow(Shadow::new().y(1.0).blur(3.0).color(drop.color()));
        }
        if (sx, sy) != (1.0, 1.0) {
            glass = glass.scale((sx, sy));
        }
        press.attach(glass)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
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
