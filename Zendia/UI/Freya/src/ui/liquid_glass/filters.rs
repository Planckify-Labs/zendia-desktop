/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A lens as a filter: glisse's SVG filter graph (`lens.ts` `graph`, `spread`, `inked`, `place`), node for node, as
//! Skia image filters, which is what a browser builds from the SVG.
//!
//! The content is left as it is but for each lens's rim, where it's displaced by the lens's map, once for each of
//! red, green and blue as the glass disperses, then lit, and put back together with the rest by the map's own alpha.
//! It filters content of its own (a tab bar's labels under its lifted lens) or, as a backdrop filter, whatever was
//! drawn behind the glass (Chromium's path for glass over the page).

use std::collections::HashMap;

use skia_safe::{
    BlendMode, Color, ColorChannel, FilterMode, Image, ImageFilter, Matrix, MipmapMode, Rect, SamplingOptions,
    TileMode, color_filters, image_filters, shaders,
};

use super::geometry::Shape;
use super::maps::{DARK_LIGHT, LIGHT_LIGHT, LensOptions, depth_of, lens_map};
use super::skia::{cached_image, image_from_rgba};

/// A lens's map images.
#[derive(Clone)]
pub struct Maps {
    pub across: Image,
    pub down: Image,
    pub light: Image,
    pub shape: Image,
}

/// The page a lens lies on, which ink's fringes are made up for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Light,
    Dark,
}

/// glisse's `fit`: the lens's maps for its shape, with the reach, shine and ink read for its page.
#[derive(Clone)]
pub struct Fit {
    pub maps: Maps,
    pub shine: f32,
    pub ink: Option<Ink>,
    pub blur: f32,
    /// How far the rim reaches, px, at the glass's own size.
    pub reach: f32,
    pub dispersion: f32,
    pub width: f32,
    pub height: f32,
}

/// What `fit` reads off the glass.
#[derive(Clone, Copy, Debug)]
pub struct FitInput {
    /// The page's `--lg-lens-shine`: positive on a dark page.
    pub page_shine: f32,
    /// `strengthProperty`'s value, when set.
    pub strength: Option<f32>,
    /// `dispersionProperty`'s value, when set.
    pub dispersion: Option<f32>,
    /// Whether the glass bends at all (not `data-glisse-refraction="off"`).
    pub bends: bool,
    /// Pixels to the px of the maps: `min(devicePixelRatio, 2)`.
    pub density: f32,
}

/// What a lens reads off its glass: how far it reaches, px, and how far its colours split (glisse's `tuning`).
pub fn tuning(shape: &Shape, options: &LensOptions, input: &FitInput) -> (f32, f32) {
    let own = if input.page_shine > 0.0 {
        options.dark_strength.unwrap_or(options.strength)
    } else {
        options.strength
    };
    let strength = input.strength.map(|value| value as f64).unwrap_or(own);
    let dispersion = input
        .dispersion
        .map(|value| value.max(0.0) as f64)
        .unwrap_or(options.dispersion);
    let reach = strength
        * if options.bezel {
            depth_of(shape, options)
        } else {
            (shape.width as f64).min(shape.height as f64)
        };
    (reach as f32, dispersion as f32)
}

/// glisse's `fit`: draws the lens's maps for its size, shape and light, or takes them from the cache.
pub fn fit(shape: &Shape, options: &LensOptions, input: &FitInput) -> Option<Fit> {
    if shape.width <= 0.0 || shape.height <= 0.0 {
        return None;
    }
    let (bent, dispersion) = tuning(shape, options, input);
    let reach = if input.bends { bent } else { 0.0 };
    let page = input.page_shine;
    let shine = if options.paints_light {
        0.0
    } else {
        match options.shine {
            None => page,
            Some(shine) => page.signum() * shine as f32,
        }
    };
    let theme = if page < 0.0 && !options.paints_light {
        LIGHT_LIGHT
    } else {
        DARK_LIGHT
    };
    let light = match options.edge_width {
        Some(width) => super::maps::Light {
            edge_width: width,
            ..theme
        },
        None => theme,
    };
    let density = input.density as f64;
    let key = format!("lens|{}|{}|{:?}|{}", shape.key(), density, light, options.key());
    let drawn = std::cell::OnceCell::new();
    let part = |name: &str, pick: fn(&super::maps::LensMap) -> &super::maps::Rgba| {
        cached_image(&format!("{key}|{name}"), || {
            image_from_rgba(pick(drawn.get_or_init(|| lens_map(shape, options, &light, density))))
        })
    };
    let maps = Maps {
        across: part("across", |map| &map.across)?,
        down: part("down", |map| &map.down)?,
        light: part("light", |map| &map.light)?,
        shape: part("shape", |map| &map.shape)?,
    };
    let blur = if input.bends {
        options.blur.unwrap_or(0.0) as f32
    } else {
        0.0
    };
    let ink = if options.ink {
        Some(if page < 0.0 { Ink::Light } else { Ink::Dark })
    } else {
        None
    };
    Some(Fit {
        maps,
        shine,
        ink,
        blur,
        reach,
        dispersion,
        width: shape.width,
        height: shape.height,
    })
}

/// Where a lens stands over its content, in the content's own px, and how it bends now.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub reach: f32,
    pub dispersion: f32,
    pub blur: f32,
    /// The share of its rim's light it has now.
    pub light: f32,
}

const CHANNELS: [[f32; 5]; 3] = [
    [1.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0, 0.0],
];

/// A 4x5 colour matrix, row major, translations in 0–1.
type Matrix20 = [f32; 20];

/// Named results, as an SVG filter keeps them; `None` stands for SourceGraphic.
struct Graph {
    results: HashMap<String, Option<ImageFilter>>,
    /// The filter region, which crops what isn't kept to a box.
    region: Rect,
}

impl Graph {
    fn get(&self, name: &str) -> Option<ImageFilter> {
        if name == "SourceGraphic" {
            return None;
        }
        self.results.get(name).cloned().flatten()
    }

    fn set(&mut self, name: &str, filter: Option<ImageFilter>) {
        self.results.insert(name.to_string(), filter);
    }

    fn matrix(&mut self, input: &str, values: Matrix20, result: &str, crop: Option<Rect>) {
        let filter = image_filters::color_filter(
            color_filters::matrix_row_major(&values, None),
            self.get(input),
            crop.unwrap_or(self.region),
        );
        self.set(result, filter);
    }

    fn arithmetic(&mut self, a: &str, b: &str, k: [f32; 4], result: &str, crop: Option<Rect>) {
        let filter = image_filters::arithmetic(
            k[0],
            k[1],
            k[2],
            k[3],
            true,
            self.get(b),
            self.get(a),
            crop.unwrap_or(self.region),
        );
        self.set(result, filter);
    }

    fn composite(&mut self, a: &str, b: &str, mode: BlendMode, result: &str, crop: Option<Rect>) {
        let filter = image_filters::blend(mode, self.get(b), self.get(a), crop.unwrap_or(self.region));
        self.set(result, filter);
    }

    fn image(&mut self, image: &Image, rect: Rect, result: &str) {
        let mut matrix = Matrix::translate((rect.left, rect.top));
        matrix.pre_scale(
            (
                rect.width() / image.width() as f32,
                rect.height() / image.height() as f32,
            ),
            None,
        );
        let shader = image.to_shader(
            (TileMode::Clamp, TileMode::Clamp),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::None),
            &matrix,
        );
        let filter = shader.and_then(|shader| image_filters::shader(shader, rect));
        self.set(result, filter);
    }
}

fn row(values: [f32; 5]) -> [f32; 5] {
    values
}

fn rows(r: [f32; 5], g: [f32; 5], b: [f32; 5], a: [f32; 5]) -> Matrix20 {
    let mut out = [0.0; 20];
    out[0..5].copy_from_slice(&r);
    out[5..10].copy_from_slice(&g);
    out[10..15].copy_from_slice(&b);
    out[15..20].copy_from_slice(&a);
    out
}

const ZERO: [f32; 5] = [0.0; 5];

// Lens k's rays added up as content of its own colour: each colour keeps a third of its alpha, so content that's
// partly transparent adds back up to what it was, and its colour is tripled after.
fn spread(graph: &mut Graph, k: usize, crop: Rect) {
    for (i, channel) in CHANNELS.iter().enumerate() {
        let mut values = [0.0; 20];
        values[i * 5..i * 5 + 5].copy_from_slice(channel);
        values[15..20].copy_from_slice(&[0.0, 0.0, 0.0, 0.3333, 0.0]);
        graph.matrix(&format!("ray-{k}-{i}"), values, &format!("light-{k}-{i}"), Some(crop));
    }
    graph.arithmetic(
        &format!("light-{k}-0"),
        &format!("light-{k}-1"),
        [0.0, 1.0, 1.0, 0.0],
        &format!("light-{k}-01"),
        Some(crop),
    );
    graph.arithmetic(
        &format!("light-{k}-01"),
        &format!("light-{k}-2"),
        [0.0, 1.0, 1.0, 0.0],
        &format!("spread-{k}"),
        Some(crop),
    );
    graph.matrix(
        &format!("spread-{k}"),
        rows(
            [3.0, 0.0, 0.0, 0.0, 0.0],
            [0.0, 3.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 3.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0, 0.0],
        ),
        &format!("bent-{k}"),
        Some(crop),
    );
}

// Lens k's rays added up as ink: with alpha M, the most any colour covers, and each colour i, covering a_i in ink of
// colour c_i, as a_i c_i + P (M - a_i), with P the page's white or black. Put together at half strength, a colour at a
// time, so no step runs past full, and doubled.
fn inked(graph: &mut Graph, k: usize, page: Ink, crop: Rect) {
    let white = if page == Ink::Light { 1.0 } else { 0.0 };
    let own = |i: usize| -> Matrix20 {
        let mut values = [0.0; 20];
        for r in 0..3 {
            if r == i {
                let mut line = [0.0; 5];
                line[i] = if white == 1.0 { -1.0 } else { 1.0 };
                line[4] = white;
                values[r * 5..r * 5 + 5].copy_from_slice(&line);
            }
        }
        values[15..20].copy_from_slice(&[0.0, 0.0, 0.0, 1.0, 0.0]);
        values
    };
    for i in 0..3 {
        let ray = format!("ray-{k}-{i}");
        graph.matrix(
            &ray,
            rows(
                [0.0, 0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 0.0, 1.0],
            ),
            &format!("cover-{k}-{i}"),
            Some(crop),
        );
        graph.matrix(
            &ray,
            rows(ZERO, ZERO, ZERO, [0.0, 0.0, 0.0, 1.0, 0.0]),
            &format!("covers-{k}-{i}"),
            Some(crop),
        );
        graph.matrix(&ray, own(i), &format!("inks-{k}-{i}"), Some(crop));
    }
    graph.composite(
        &format!("cover-{k}-0"),
        &format!("cover-{k}-1"),
        BlendMode::Lighten,
        &format!("most-{k}-01"),
        Some(crop),
    );
    graph.composite(
        &format!("most-{k}-01"),
        &format!("cover-{k}-2"),
        BlendMode::Lighten,
        &format!("most-{k}"),
        Some(crop),
    );
    graph.matrix(
        &format!("most-{k}"),
        rows(
            row([0.0, 0.0, 0.0, 0.0, white]),
            row([0.0, 0.0, 0.0, 0.0, white]),
            row([0.0, 0.0, 0.0, 0.0, white]),
            row([1.0, 0.0, 0.0, 0.0, 0.0]),
        ),
        &format!("inked-{k}"),
        Some(crop),
    );
    let mut at = format!("inked-{k}");
    for i in 0..3 {
        let (gain, loss) = if white == 1.0 {
            (format!("covers-{k}-{i}"), format!("inks-{k}-{i}"))
        } else {
            (format!("inks-{k}-{i}"), format!("covers-{k}-{i}"))
        };
        graph.arithmetic(
            &at,
            &gain,
            [0.0, if i == 0 { 0.5 } else { 1.0 }, 0.5, 0.0],
            &format!("inked-{k}-{i}a"),
            Some(crop),
        );
        graph.arithmetic(
            &format!("inked-{k}-{i}a"),
            &loss,
            [0.0, 1.0, -0.5, 0.0],
            &format!("inked-{k}-{i}b"),
            Some(crop),
        );
        at = format!("inked-{k}-{i}b");
    }
    // feComponentTransfer: alpha doubled.
    graph.matrix(
        &at,
        rows(
            [1.0, 0.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 0.0, 2.0, 0.0],
        ),
        &format!("bent-{k}"),
        Some(crop),
    );
}

/// One lens over the content, fitted and placed.
pub struct LensOver<'a> {
    pub fit: &'a Fit,
    pub placed: Placed,
}

/// Builds the filter for `lenses` over content `across` by `down` px, placed where they stand (glisse's `graph` then
/// `place`). With `stand_in`, the result is cut to the lenses' shapes.
pub fn build(lenses: &[LensOver], across: f32, down: f32, stand_in: bool) -> Option<ImageFilter> {
    let region = Rect::from_wh(across, down);
    let mut graph = Graph {
        results: HashMap::new(),
        region,
    };
    let single = lenses.len() == 1;
    for (k, lens) in lenses.iter().enumerate() {
        let merged = |name: &str| {
            if single {
                name.to_string()
            } else {
                format!("{name}-{k}")
            }
        };
        let fit = lens.fit;
        let placed = lens.placed;
        let rect = Rect::from_xywh(placed.x, placed.y, placed.width, placed.height);

        graph.image(&fit.maps.across, rect, &format!("across-{k}"));
        graph.image(&fit.maps.down, rect, &format!("down-{k}"));
        graph.image(&fit.maps.light, rect, &merged("raw"));
        let flood = image_filters::shader(shaders::color(Color::from_rgb(128, 128, 128)), rect);
        graph.set(&format!("neutral-{k}"), flood);
        if stand_in {
            graph.image(&fit.maps.shape, rect, &merged("shape"));
        }

        // Each pull, with an alpha of one half for the direction it doesn't pull in.
        for pull in ["across", "down"] {
            graph.composite(
                &format!("{pull}-{k}"),
                &format!("neutral-{k}"),
                BlendMode::SrcOver,
                &format!("{pull}-grey-{k}"),
                Some(rect),
            );
            graph.matrix(
                &format!("{pull}-grey-{k}"),
                rows(
                    [1.0, 0.0, 0.0, 0.0, 0.0],
                    [0.0, 1.0, 0.0, 0.0, 0.0],
                    [0.0, 0.0, 1.0, 0.0, 0.0],
                    [0.0, 0.0, 0.0, 0.0, 0.5],
                ),
                &format!("{pull}-pull-{k}"),
                Some(rect),
            );
        }
        // Each colour's ray: the content displaced as far as that colour bends.
        let spectrum = [1.0 + 0.2 * placed.dispersion, 1.0 + 0.1 * placed.dispersion, 1.0];
        for (i, share) in spectrum.iter().enumerate() {
            let across = image_filters::displacement_map(
                (ColorChannel::R, ColorChannel::A),
                placed.reach * share,
                graph.get(&format!("across-pull-{k}")),
                None,
                rect,
            );
            graph.set(&format!("across-{k}-{i}"), across);
            let down = image_filters::displacement_map(
                (ColorChannel::A, ColorChannel::R),
                placed.reach * share,
                graph.get(&format!("down-pull-{k}")),
                graph.get(&format!("across-{k}-{i}")),
                rect,
            );
            graph.set(&format!("ray-{k}-{i}"), down);
        }
        match fit.ink {
            Some(page) => inked(&mut graph, k, page, rect),
            None => spread(&mut graph, k, rect),
        }
        // The blur, laid on as far as the rim bends: from the shape map's grey.
        let mut bent = format!("bent-{k}");
        if fit.blur > 0.0 {
            graph.image(&fit.maps.shape, rect, &format!("weight-{k}"));
            graph.matrix(
                &format!("weight-{k}"),
                rows(ZERO, ZERO, ZERO, [1.0, 0.0, 0.0, 0.0, 0.0]),
                &format!("bends-{k}"),
                Some(rect),
            );
            // A blur of nothing is a tiny one: some browsers draw nothing at all for 0.
            let sigma = placed.blur.max(0.01);
            let soft = image_filters::blur((sigma, sigma), None, graph.get(&format!("bent-{k}")), rect);
            graph.set(&format!("soft-{k}"), soft);
            graph.composite(
                &format!("soft-{k}"),
                &format!("bends-{k}"),
                BlendMode::SrcIn,
                &format!("soft-in-{k}"),
                Some(rect),
            );
            graph.composite(
                &format!("bent-{k}"),
                &format!("bends-{k}"),
                BlendMode::SrcOut,
                &format!("sharp-{k}"),
                Some(rect),
            );
            graph.arithmetic(
                &format!("soft-in-{k}"),
                &format!("sharp-{k}"),
                [0.0, 1.0, 1.0, 0.0],
                &format!("softened-{k}"),
                Some(rect),
            );
            bent = format!("softened-{k}");
        }
        // The light on the rim, from its grey: added as white, or on a light page as shade multiplied in.
        let mut lit = bent.clone();
        let share = placed.light;
        if fit.shine > 0.0 {
            graph.matrix(
                &merged("raw"),
                rows(
                    [0.0, 0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.0, 0.0, 0.0, 1.0],
                    [0.0, 0.0, 1.0, 0.0, -128.0 / 255.0],
                ),
                &format!("glint-{k}"),
                Some(rect),
            );
            graph.arithmetic(
                &format!("glint-{k}"),
                &bent,
                [0.0, fit.shine * share, 1.0, 0.0],
                &format!("lit-{k}"),
                Some(rect),
            );
            lit = format!("lit-{k}");
        } else if fit.shine < 0.0 {
            let by = fit.shine * share;
            let line = [0.0, 0.0, by, 0.0, 1.0 - (128.0 * by) / 255.0];
            graph.matrix(
                &merged("raw"),
                rows(line, line, line, [0.0, 0.0, 0.0, 0.0, 1.0]),
                &format!("shade-{k}"),
                Some(rect),
            );
            graph.arithmetic(
                &format!("shade-{k}"),
                &bent,
                [1.0, 0.0, 0.0, 0.0],
                &format!("lit-{k}"),
                Some(rect),
            );
            lit = format!("lit-{k}");
        }
        // Where the map covers, the bent content, split by the map's own alpha.
        graph.composite(&lit, &merged("raw"), BlendMode::SrcIn, &merged("inside"), Some(rect));
    }
    if !single {
        let mut names = vec!["raw", "inside"];
        if stand_in {
            names.push("shape");
        }
        for name in names {
            let parts: Vec<Option<ImageFilter>> =
                (0..lenses.len()).map(|k| graph.get(&format!("{name}-{k}"))).collect();
            let merged = image_filters::merge(parts, region);
            graph.set(name, merged);
        }
    }
    // Elsewhere the content as it was, split by the maps' alpha the other way.
    graph.composite("SourceGraphic", "raw", BlendMode::SrcOut, "outside", None);
    graph.arithmetic("inside", "outside", [0.0, 1.0, 1.0, 0.0], "seen", None);
    if stand_in {
        graph.composite("seen", "shape", BlendMode::SrcIn, "final", None);
        return graph.get("final");
    }
    graph.get("seen")
}

/// A brightness and saturation filter, as CSS's `brightness(gain) saturate(saturation)`.
/// Composes both matrices into a single `ColorFilter` so Skia evaluates brightness + saturation
/// in one GPU pass instead of allocating two separate offscreen image-filter passes.
pub fn finish(gain: f32, saturation: f32, input: Option<ImageFilter>) -> Option<ImageFilter> {
    let has_gain = (gain - 1.0).abs() > 1e-4;
    let has_sat = (saturation - 1.0).abs() > 1e-4;
    if !has_gain && !has_sat {
        return input;
    }
    let brightness = has_gain.then(|| {
        let matrix = rows(
            [gain, 0.0, 0.0, 0.0, 0.0],
            [0.0, gain, 0.0, 0.0, 0.0],
            [0.0, 0.0, gain, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0, 0.0],
        );
        color_filters::matrix_row_major(&matrix, None)
    });
    let saturate = has_sat.then(|| {
        let s = saturation;
        let matrix = rows(
            [0.213 + 0.787 * s, 0.715 - 0.715 * s, 0.072 - 0.072 * s, 0.0, 0.0],
            [0.213 - 0.213 * s, 0.715 + 0.285 * s, 0.072 - 0.072 * s, 0.0, 0.0],
            [0.213 - 0.213 * s, 0.715 - 0.715 * s, 0.072 + 0.928 * s, 0.0, 0.0],
            [0.0, 0.0, 0.0, 1.0, 0.0],
        );
        color_filters::matrix_row_major(&matrix, None)
    });
    let combined = match (brightness, saturate) {
        (Some(b), Some(s)) => color_filters::compose(s, b)?,
        (Some(b), None) => b,
        (None, Some(s)) => s,
        (None, None) => return input,
    };
    image_filters::color_filter(combined, input, None)
}

/// The bezel's width for glass of this shape: what `--lg-glass-depth` and the glass's own lens give.
pub fn glass_depth(shape: &Shape, options: &LensOptions) -> f32 {
    depth_of(shape, options) as f32
}
