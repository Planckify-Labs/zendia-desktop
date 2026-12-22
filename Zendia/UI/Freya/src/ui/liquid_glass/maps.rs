/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The pictures glass is drawn with: a lens's displacement maps, the light on a rim, and a lifted selection's rim.
//!
//! Each is an exact port of glisse's (`lens.ts` `lensMap`, `refraction.ts` `rimMap`, `alongRimMap` and
//! `selectionMaps`), computed in doubles and rounded as JavaScript rounds, so the bytes match the browser's. They are
//! drawn at the glass's size, `density` pixels to the px, and stretched over the glass as CSS stretches them.

use std::sync::OnceLock;

use super::geometry::Shape;

/// `Math.round` then a `Uint8ClampedArray` store.
#[inline]
pub(crate) fn byte(value: f64) -> u8 {
    (value + 0.5).floor().clamp(0.0, 255.0) as u8
}

#[inline]
fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

// erf(x) ≈ tanh(√π x)
#[inline]
fn erf(x: f64) -> f64 {
    (1.7724538509 * x).tanh()
}

/// How a lens bends what's under it (glisse's `LensOptions`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensOptions {
    /// How far in the rim reaches for what it shows, as a share of the lens's shorter side (or of the bezel).
    pub strength: f64,
    /// The strength on a dark page, if it differs.
    pub dark_strength: Option<f64>,
    /// How strongly the rim catches the light, if not the page's lens shine.
    pub shine: Option<f64>,
    /// Width of the lit edge, in px, if not the page's.
    pub edge_width: Option<f64>,
    /// How much further red bends than blue: at 1, a fifth further.
    pub dispersion: f64,
    /// Width of the band around the rim that bends, in px (or a share, with `relative`).
    pub depth: f64,
    /// Sag of the dome whose slope sets the bend along the rim, in px.
    pub dome: f64,
    /// How far the bend near each side keeps to that side's own direction, 0 to 1.
    pub splay: f64,
    /// Whether `depth` and `dome` are shares of the lens's shorter side.
    pub relative: bool,
    /// Whether the glass paints the light on its rim itself.
    pub paints_light: bool,
    /// Whether the content is ink (labels) over whatever is under it.
    pub ink: bool,
    /// Gaussian blur, in px, over what the rim bends.
    pub blur: Option<f64>,
    /// Bends as light does through a rounded bezel (Snell's law over a squircle's slope).
    pub bezel: bool,
    /// The most `depth` comes to, in px, when it's a share of the lens.
    pub max_depth: Option<f64>,
    /// Whether the light on the rim comes and goes with how far the lens bends.
    pub light_lifts: bool,
}

impl LensOptions {
    pub const fn base() -> Self {
        Self {
            strength: 0.0,
            dark_strength: None,
            shine: None,
            edge_width: None,
            dispersion: 0.0,
            depth: 0.0,
            dome: 0.0,
            splay: 1.0,
            relative: false,
            paints_light: false,
            ink: false,
            blur: None,
            bezel: false,
            max_depth: None,
            light_lifts: false,
        }
    }

    pub fn key(&self) -> String {
        format!("{self:?}")
    }
}

/// Glass's own lens (refraction.ts `GLASS`): a rounded bezel three tenths of its shorter side wide, 36px at most.
pub const GLASS: LensOptions = LensOptions {
    strength: 2.0,
    dispersion: 0.6,
    depth: 0.3,
    max_depth: Some(36.0),
    dome: 0.0,
    splay: 1.0,
    relative: true,
    bezel: true,
    paints_light: true,
    ..LensOptions::base()
};

/// The tab bar's lifted lens over its labels (segments.tsx `LENS`).
pub const TAB_LENS: LensOptions = LensOptions {
    strength: 0.2,
    dispersion: 4.0,
    depth: 4.0,
    dome: 0.0,
    splay: 1.0,
    ink: true,
    blur: Some(3.0),
    light_lifts: true,
    ..LensOptions::base()
};

/// A segmented control's lifted lens (segments.tsx `SEGMENT_LENS`).
pub const SEGMENT_LENS: LensOptions = LensOptions {
    strength: 0.3,
    dispersion: 0.1,
    depth: 2.5,
    dome: 0.0,
    splay: 1.0,
    light_lifts: true,
    ..LensOptions::base()
};

/// A slider thumb's filtered lens (slider.tsx `LENS`).
pub const SLIDER_LENS: LensOptions = LensOptions {
    strength: 0.75,
    dispersion: 0.65,
    depth: 2.0,
    dome: 5.0,
    splay: 0.5,
    ..LensOptions::base()
};

/// Where the light catches the rim.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Light {
    pub angle: f64,
    pub glow: f64,
    pub spread: f64,
    pub glow_power: f64,
    pub edge: f64,
    pub edge_width: f64,
    pub edge_power: f64,
}

/// Aave's light for dark surroundings.
pub const DARK_LIGHT: Light = Light {
    angle: 45.0,
    glow: 0.4,
    spread: 0.5,
    glow_power: 1.5,
    edge: 0.5,
    edge_width: 2.0,
    edge_power: 1.5,
};
/// And for light ones.
pub const LIGHT_LIGHT: Light = Light {
    angle: 30.0,
    glow: 0.4,
    spread: 0.5,
    glow_power: 2.0,
    edge: 0.5,
    edge_width: 1.5,
    edge_power: 1.0,
};

/// f64 twins of [`edge_of`] and [`distance`]: the maps are drawn in doubles, as JavaScript draws them.
pub(crate) mod exact {
    #[derive(Clone, Copy, Default)]
    pub struct Edge {
        pub distance: f64,
        pub x: f64,
        pub y: f64,
    }

    fn squarer(x: f64, y: f64, radius: f64, exponent: f64, edge: &mut Edge) {
        let most = x.max(y);
        let across = x / most;
        let down = y / most;
        let level = most * (across.powf(exponent) + down.powf(exponent)).powf(1.0 / exponent);
        let nx = across.powf(exponent - 1.0);
        let ny = down.powf(exponent - 1.0);
        let length = nx.hypot(ny);
        let slope = length / (level / most).powf(exponent - 1.0);
        let depth = radius - level;
        let eased = if depth > 0.0 {
            slope + ((1.0 - slope) * depth) / radius
        } else {
            slope
        };
        edge.distance = -radius.min(depth / eased);
        edge.x = nx / length;
        edge.y = ny / length;
    }

    pub fn edge_of(x: f64, y: f64, half_width: f64, half_height: f64, radius: f64, exponent: f64, edge: &mut Edge) {
        let qx = x.abs() - half_width + radius;
        let qy = y.abs() - half_height + radius;
        if qx > 0.0 && qy > 0.0 {
            if exponent == 2.0 || radius <= 0.0 {
                let length = qx.hypot(qy);
                edge.distance = length - radius;
                edge.x = qx / length;
                edge.y = qy / length;
            } else {
                squarer(qx, qy, radius, exponent, edge);
            }
        } else if qx > qy {
            edge.distance = qx - radius;
            edge.x = 1.0;
            edge.y = 0.0;
        } else {
            edge.distance = qy - radius;
            edge.x = 0.0;
            edge.y = 1.0;
        }
    }

    pub fn distance(x: f64, y: f64, half_width: f64, half_height: f64, radius: f64, exponent: f64) -> f64 {
        if exponent != 2.0 {
            let mut measured = Edge::default();
            edge_of(x, y, half_width, half_height, radius, exponent, &mut measured);
            return measured.distance;
        }
        let qx = x.abs() - half_width + radius;
        let qy = y.abs() - half_height + radius;
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
    }
}

struct Arc {
    radius: f64,
    scale: f64,
}

// The circular arc that sags by `sag` across `half`, scaled so its slope averages a half over that span.
fn arc(sag: f64, half: f64) -> Arc {
    let radius = (half * half + sag * sag) / (2.0 * sag);
    let mut sum = 0.0;
    for i in 0..=200 {
        let x = (i as f64 / 200.0) * half;
        let slope = x / (radius * radius - x * x).sqrt();
        sum += if i == 0 || i == 200 { slope / 2.0 } else { slope };
    }
    let mean = sum / 200.0;
    Arc {
        radius,
        scale: if mean > 0.0 { 0.5 / mean } else { 1.0 },
    }
}

fn slope(x: f64, arc: &Arc) -> f64 {
    let inside = x.min(0.999 * arc.radius);
    (inside / (arc.radius * arc.radius - inside * inside).sqrt()) * arc.scale
}

// How far a rounded bezel bends, from 1 at its edge to 0 where it meets the flat of the glass.
fn bezel_table() -> &'static [f32; 256] {
    static TABLE: OnceLock<[f32; 256]> = OnceLock::new();
    TABLE.get_or_init(|| {
        // Float32Array samples, as glisse keeps them.
        let mut samples = [0f32; 256];
        let mut most = 0f32;
        for (i, sample) in samples.iter_mut().enumerate() {
            let t = 0.004f64.max(i as f64 / 255.0);
            let surface = (1.0 - (1.0 - t).powi(4)).powf(0.25);
            let incident = ((1.0 - t).powi(3) / surface.powi(3)).atan();
            let refracted = (incident.sin() / 1.5).asin();
            *sample = ((incident - refracted).tan() * (0.6 + surface)) as f32;
            most = most.max(*sample);
        }
        // `samples.map(sample => sample / most)` stays a Float32Array.
        for sample in samples.iter_mut() {
            *sample = ((*sample as f64) / (most as f64)) as f32;
        }
        samples
    })
}

fn bezel(t: f64) -> f64 {
    let table = bezel_table();
    let at = clamp(t, 0.0, 1.0) * 255.0;
    let lower = at.floor() as usize;
    let a = table[lower] as f64;
    a + (table[(lower + 1).min(255)] as f64 - a) * (at - lower as f64)
}

/// The width of the band that bends, in px.
pub fn depth_of(shape: &Shape, options: &LensOptions) -> f64 {
    let shorter = (shape.width as f64).min(shape.height as f64);
    let depth = options.depth * if options.relative { shorter } else { 1.0 };
    match options.max_depth {
        Some(most) => depth.min(most),
        None => depth,
    }
}

/// How a lens pulls at a point.
#[derive(Clone, Copy, Default)]
struct Pull {
    edge: f64,
    x: f64,
    y: f64,
    amount: f64,
}

/// A lens's pull at a point, from its centre.
type Puller = Box<dyn Fn(f64, f64, &mut Pull)>;

// A lens's pull at each point from its centre.
fn puller(shape: &Shape, options: &LensOptions) -> Puller {
    let half_width = shape.width as f64 / 2.0;
    let half_height = shape.height as f64 / 2.0;
    let most = half_width.min(half_height);
    let shape = *shape;
    let exponent = shape.exponent as f64;
    let depth = depth_of(&shape, options);

    if options.bezel {
        return Box::new(move |x, y, pull: &mut Pull| {
            let radius = clamp(shape.radius_at_f64(x, y), 0.0, most);
            let round = clamp(radius.max(depth), 0.0, most);
            pull.edge = exact::distance(x, y, half_width, half_height, radius, exponent);
            pull.x = 0.0;
            pull.y = 0.0;
            pull.amount = 0.0;
            if pull.edge >= 0.0 || depth <= 0.0 || -pull.edge >= depth {
                return;
            }
            let qx = x.abs() - half_width + round;
            let qy = y.abs() - half_height + round;
            if qx > 0.0 && qy > 0.0 {
                let most = qx.max(qy);
                let towards_x = if exponent == 2.0 {
                    qx
                } else {
                    (qx / most).powf(exponent - 1.0)
                };
                let towards_y = if exponent == 2.0 {
                    qy
                } else {
                    (qy / most).powf(exponent - 1.0)
                };
                let length = towards_x.hypot(towards_y);
                pull.x = (js_sign(x) * towards_x) / length;
                pull.y = (js_sign(y) * towards_y) / length;
            } else if qx > qy {
                pull.x = js_sign(x);
            } else {
                pull.y = js_sign(y);
            }
            pull.amount = bezel(-pull.edge / depth);
        });
    }

    let shorter = (shape.width as f64).min(shape.height as f64);
    let dome = options.dome * if options.relative { shorter } else { 1.0 };
    let splay = options.splay;
    let inner_width = (half_width - depth).max(0.0);
    let inner_height = (half_height - depth).max(0.0);
    let ramp = if depth > 0.0 {
        1.0 / (depth * std::f64::consts::SQRT_2)
    } else {
        1e6
    };
    let sag = 0.01f64.max(dome.min(half_width.min(half_height) - 1.0));
    let across = if dome > 0.0 { Some(arc(sag, half_width)) } else { None };
    let down = if dome > 0.0 { Some(arc(sag, half_height)) } else { None };
    let reach = 0.5 * half_width.min(half_height);

    Box::new(move |x, y, pull: &mut Pull| {
        let radius = clamp(shape.radius_at_f64(x, y), 0.0, most);
        let inner_radius = clamp(radius, 0.0, inner_width.min(inner_height));
        pull.edge = exact::distance(x, y, half_width, half_height, radius, exponent);
        pull.x = 0.0;
        pull.y = 0.0;
        pull.amount = 0.0;
        if pull.edge >= 0.0 {
            return;
        }
        let ax = x.abs();
        let ay = y.abs();
        let mut dx = match &across {
            Some(arc) => js_sign(x) * slope(ax, arc),
            None => clamp(x / half_width, -1.0, 1.0),
        };
        let mut dy = match &down {
            Some(arc) => js_sign(y) * slope(ay, arc),
            None => clamp(y / half_height, -1.0, 1.0),
        };
        if splay < 1.0 && reach > 0.0 {
            let keep_x = (1.0 - (half_height - ay) / reach).max(0.0) * (1.0 - splay);
            let keep_y = (1.0 - (half_width - ax) / reach).max(0.0) * (1.0 - splay);
            if keep_x > 0.001 || keep_y > 0.001 {
                let before = dx.hypot(dy);
                dx *= 1.0 - keep_x;
                dy *= 1.0 - keep_y;
                let after = dx.hypot(dy);
                if after > 0.001 {
                    dx *= before / after;
                    dy *= before / after;
                }
            }
        }
        pull.x = dx;
        pull.y = dy;
        pull.amount =
            0.5 * (1.0 + erf(exact::distance(x, y, inner_width, inner_height, inner_radius, exponent) * ramp));
    })
}

/// JavaScript's `Math.sign`: 0 at 0.
#[inline]
fn js_sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

// Fully in once the pull reaches about a twentieth of its strength, and smoothed over the last pixel at the edge.
fn bends(pull: &Pull) -> f64 {
    1f64.min(pull.amount * 20.0).min(-pull.edge)
}

/// RGBA bytes, unpremultiplied, as a canvas's `ImageData` holds them.
#[derive(Clone, Debug)]
pub struct Rgba {
    pub columns: usize,
    pub rows: usize,
    pub data: Vec<u8>,
}

impl Rgba {
    fn new(columns: usize, rows: usize) -> Self {
        Self {
            columns,
            rows,
            data: vec![0; columns * rows * 4],
        }
    }
}

#[inline]
fn grey(data: &mut [u8], i: usize, value: u8, alpha: u8) {
    data[i] = value;
    data[i + 1] = value;
    data[i + 2] = value;
    data[i + 3] = alpha;
}

/// The same grey over the pixels `from..to`.
fn greys(data: &mut [u8], from: usize, to: usize, value: u8, alpha: u8) {
    data[from * 4..to * 4]
        .as_chunks_mut::<4>()
        .0
        .fill([value, value, value, alpha]);
}

/// A lens's maps, sized in device pixels.
pub struct LensMap {
    /// Greys of the pull across: 128 is none, lighter pulls from the right.
    pub across: Rgba,
    /// Greys of the pull down.
    pub down: Rgba,
    /// Greys of the light caught (128 is none), with alpha covering where the lens bends at all.
    pub light: Rgba,
    /// Greys of how much the rim bends, lightest at the rim, with alpha covering the lens's whole shape.
    pub shape: Rgba,
}

fn grid(shape: &Shape, density: f64) -> (usize, usize) {
    (
        1usize.max(js_round(shape.width as f64 * density) as usize),
        1usize.max(js_round(shape.height as f64 * density) as usize),
    )
}

#[inline]
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

// How far in from its sides a lens is flat: nothing bends there, no light is caught, and every pixel is the same. Only a
// bezel ends; a dome's pull fades out without reaching none.
fn flat_from(shape: &Shape, options: &LensOptions, light: &Light) -> Option<f64> {
    options.bezel.then(|| {
        let corner = shape.radii.into_iter().fold(shape.radius, f32::max) as f64;
        // A pixel more, to be past the smoothing at the edge and any rounding.
        depth_of(shape, options).max(corner).max(light.edge_width).max(0.0) + 1.0
    })
}

/// Draws a lens's map, after Aave's (glisse's `lensMap`).
pub fn lens_map(shape: &Shape, options: &LensOptions, light: &Light, density: f64) -> LensMap {
    draw_lens_map(shape, options, light, density, flat_from(shape, options, light))
}

fn draw_lens_map(shape: &Shape, options: &LensOptions, light: &Light, density: f64, flat: Option<f64>) -> LensMap {
    let (columns, rows) = grid(shape, density);
    let mut map = LensMap {
        across: Rgba::new(columns, rows),
        down: Rgba::new(columns, rows),
        light: Rgba::new(columns, rows),
        shape: Rgba::new(columns, rows),
    };
    // Big glass is drawn in bands at once: it's drawn in the frame it first has its size in, which would be a late one.
    let threads = if columns * rows < BIG_MAP {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |threads| threads.get().min(MOST_BANDS))
    };
    let band_rows = rows.div_ceil(threads);
    let band_bytes = band_rows * columns * 4;
    std::thread::scope(|scope| {
        let bands = (map.across.data.chunks_mut(band_bytes))
            .zip(map.down.data.chunks_mut(band_bytes))
            .zip(map.light.data.chunks_mut(band_bytes))
            .zip(map.shape.data.chunks_mut(band_bytes));
        for (index, (((across, down), caught), mask)) in bands.enumerate() {
            let band = LensBand {
                first_row: index * band_rows,
                across,
                down,
                caught,
                mask,
            };
            if threads == 1 {
                band.draw(shape, options, light, (columns, rows), flat);
            } else {
                scope.spawn(move || band.draw(shape, options, light, (columns, rows), flat));
            }
        }
    });
    map
}

/// Maps of fewer pixels than this are drawn sooner than threads start.
const BIG_MAP: usize = 96 * 1024;
/// More are no quicker: the rest of the time goes to memory.
const MOST_BANDS: usize = 2;

/// Some of the rows of a lens's maps.
struct LensBand<'a> {
    first_row: usize,
    across: &'a mut [u8],
    down: &'a mut [u8],
    caught: &'a mut [u8],
    mask: &'a mut [u8],
}

impl LensBand<'_> {
    fn draw(
        self,
        shape: &Shape,
        options: &LensOptions,
        light: &Light,
        (columns, rows): (usize, usize),
        flat: Option<f64>,
    ) {
        let Self {
            first_row,
            across,
            down,
            caught,
            mask,
        } = self;
        let width = shape.width as f64;
        let height = shape.height as f64;
        let half_width = width / 2.0;
        let half_height = height / 2.0;

        let pull_at = puller(shape, options);
        let mut pull = Pull::default();
        let cos = (light.angle * std::f64::consts::PI / 180.0).cos();
        let sin = (light.angle * std::f64::consts::PI / 180.0).sin();
        let glow_start = (1.0 - light.spread) * std::f64::consts::SQRT_2;
        let glow_range = light.spread * std::f64::consts::SQRT_2;

        for row in first_row..first_row + mask.len() / (columns * 4) {
            let row_start = (row - first_row) * columns;
            let y = ((row as f64 + 0.5) / rows as f64) * height - half_height;
            // The columns of this row that are flat, which big glass is nearly all made of.
            let (from, to) = match flat {
                Some(inset) if half_height - y.abs() >= inset && half_width > inset => {
                    let from = ((inset / width) * columns as f64).ceil() as usize;
                    (from, columns.saturating_sub(from))
                }
                _ => (columns, columns),
            };
            if from < to {
                let (first, last) = (row_start + from, row_start + to);
                greys(mask, first, last, 0, 255);
                greys(across, first, last, 128, 255);
                greys(down, first, last, 128, 255);
                greys(caught, first, last, 128, 0);
            }
            for column in (0..from.min(columns)).chain(to.max(from)..columns) {
                let i = (row_start + column) * 4;
                let x = ((column as f64 + 0.5) / columns as f64) * width - half_width;
                pull_at(x, y, &mut pull);
                let edge = pull.edge;
                let falloff = pull.amount;
                let inside = byte(255.0 * clamp(-edge, 0.0, 1.0));
                if edge >= 0.0 {
                    grey(mask, i, 0, inside);
                    grey(across, i, 128, 255);
                    grey(down, i, 128, 255);
                    grey(caught, i, 128, 0);
                    continue;
                }
                grey(mask, i, byte(255.0 * falloff), inside);
                grey(across, i, byte((0.5 - 0.5 * pull.x * falloff) * 255.0), 255);
                grey(down, i, byte((0.5 - 0.5 * pull.y * falloff) * 255.0), 255);

                let facing = (clamp(x / half_width, -1.0, 1.0) * cos + clamp(y / half_height, -1.0, 1.0) * sin).abs();
                let glow = if glow_range > 0.001 && facing > glow_start && falloff > 0.0 {
                    light.glow * clamp((facing - glow_start) / glow_range, 0.0, 1.0).powf(light.glow_power) * falloff
                } else {
                    0.0
                };
                let lit = (1.0 + edge / light.edge_width).max(0.0);
                let rim = if lit > 0.0 {
                    light.edge * lit * facing.powf(light.edge_power)
                } else {
                    0.0
                };
                let amount = 1f64.min(glow + rim);
                grey(caught, i, byte(127.0 * amount + 128.0), byte(255.0 * bends(&pull)));
            }
        }
    }
}

// The light on glass's rim, as iOS 26.1 draws it on `.glassEffect()` (refraction.ts).
const RIM_WIDTH: f64 = 1.22;
const EDGE_WIDTH: f64 = 0.5;

/// An sRGB colour, 0–255, with alpha 0–1.
pub type Colour = [f64; 4];

/// The rim's light, white, over its edge line (glisse's `rimMap`).
pub fn rim_map(shape: &Shape, shine: f64, density: f64, edge: Colour) -> Rgba {
    let width = shape.width as f64;
    let height = shape.height as f64;
    let (columns, rows) = grid(shape, density);
    let mut out = Rgba::new(columns, rows);
    let half_width = width / 2.0;
    let half_height = height / 2.0;
    let most = half_width.min(half_height);
    let max_corner = clamp(shape.radius as f64, 0.0, most);
    let exponent = shape.exponent as f64;
    let half = 0.5 / density;
    let mut at = exact::Edge::default();
    let band = 2.0 * RIM_WIDTH + 2.0 / density;
    for row in 0..rows {
        let y = ((row as f64 + 0.5) / rows as f64) * height - half_height;
        let down = half_height - y.abs();
        let inner = if down > band {
            half_width - band.max(if down < max_corner { max_corner } else { 0.0 })
        } else {
            0.0
        };
        let from = if inner > 0.0 {
            (((half_width - inner) / width) * columns as f64).ceil() as usize
        } else {
            columns
        };
        let to = columns.saturating_sub(from);
        let mut column = 0;
        while column < columns {
            if column == from && to > from {
                column = to;
            }
            let x = ((column as f64 + 0.5) / columns as f64) * width - half_width;
            let corner = clamp(shape.radius_at_f64(x, y), 0.0, most);
            exact::edge_of(x, y, half_width, half_height, corner, exponent, &mut at);
            let depth = -at.distance;
            if !(depth < -half || depth > 2.0 * RIM_WIDTH) {
                let nx = js_sign(x) * at.x;
                let ny = js_sign(y) * at.y;
                let facing = (nx + ny).abs();
                let along = depth.max(0.0) / (RIM_WIDTH * facing.max(1.0).sqrt());
                let cover = clamp((depth + half) * density, 0.0, 1.0);
                let lined = clamp(
                    (EDGE_WIDTH.min(depth + half) - (depth - half).max(0.0)) * density,
                    0.0,
                    1.0,
                );
                let light = if along < 1.0 {
                    shine * facing.min(1.0).powf(1.5) * (1.0 - along.powf(1.5)) * cover
                } else {
                    0.0
                };
                let line = edge[3] * lined * (1.0 - light);
                let alpha = light + line;
                if alpha > 0.0 {
                    let i = (row * columns + column) * 4;
                    for (channel, colour) in edge.iter().take(3).enumerate() {
                        out.data[i + channel] = byte((255.0 * light + colour * line) / alpha);
                    }
                    out.data[i + 3] = byte(255.0 * alpha);
                }
            }
            column += 1;
        }
    }
    out
}

// The light on a rim lit along it (macOS's field glass).
const GLOW: f64 = 0.31;
const GLOW_FALL: f64 = 2.1;
const GLOW_REACH: f64 = 7.0;

/// The light of a rim lit along its top and bottom, white (glisse's `alongRimMap`).
pub fn along_rim_map(shape: &Shape, shine: f64, density: f64) -> Rgba {
    let width = shape.width as f64;
    let height = shape.height as f64;
    let (columns, rows) = grid(shape, density);
    let mut out = Rgba::new(columns, rows);
    let half_width = width / 2.0;
    let half_height = height / 2.0;
    let most = half_width.min(half_height);
    let exponent = shape.exponent as f64;
    let half = 0.5 / density;
    let mut at = exact::Edge::default();
    let band = GLOW_REACH + 2.0 / density;
    for row in 0..rows {
        let y = ((row as f64 + 0.5) / rows as f64) * height - half_height;
        if half_height - y.abs() > band {
            continue;
        }
        for column in 0..columns {
            let x = ((column as f64 + 0.5) / columns as f64) * width - half_width;
            let corner = clamp(shape.radius_at_f64(x, y), 0.0, most);
            exact::edge_of(x, y, half_width, half_height, corner, exponent, &mut at);
            let depth = -at.distance;
            if depth < -half || depth > GLOW_REACH {
                continue;
            }
            let facing = at.y;
            if facing <= 0.0 {
                continue;
            }
            let inside = depth.max(0.0);
            let along = inside / RIM_WIDTH;
            let line = if along < 1.0 { 1.0 - along.powf(1.5) } else { 0.0 };
            let glow = GLOW * (-inside / GLOW_FALL).exp() * (1.0 - inside / GLOW_REACH);
            let alpha = shine * facing.powi(3) * line.max(glow) * clamp((depth + half) * density, 0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let i = (row * columns + column) * 4;
            out.data[i] = 255;
            out.data[i + 1] = 255;
            out.data[i + 2] = 255;
            out.data[i + 3] = byte(255.0 * alpha);
        }
    }
    out
}

/// A lifted selection's maps (glisse's `selectionMaps`): its displacement field, its rim, and its brighter rim.
pub struct SelectionMaps {
    pub field: Rgba,
    pub shine: Rgba,
    pub bright: Rgba,
    /// The displacement's scale, in px.
    pub scale: f64,
}

fn profile(bezel: f64, thickness: f64) -> ([f32; 128], f64) {
    let mut samples = [0f32; 128];
    let mut maximum = 0f64;
    for (i, sample) in samples.iter_mut().enumerate() {
        let t = 0.001f64.max(i as f64 / 127.0);
        let surface = (1.0 - (1.0 - t).powi(4)).powf(0.25);
        let incident = ((1.0 - t).powi(3) / surface.powi(3)).atan();
        let refracted = (incident.sin() / 1.5).asin();
        *sample = ((incident - refracted).tan() * (thickness + surface * bezel)) as f32;
        maximum = maximum.max(*sample as f64);
    }
    (samples, maximum)
}

/// glisse's `selectionMaps`, drawn at `density` (`min(devicePixelRatio, 2)` there).
pub fn selection_maps(shape: &Shape, density: f64) -> SelectionMaps {
    let width = shape.width as f64;
    let height = shape.height as f64;
    let shorter = width.min(height);
    let bezel = clamp(shorter * 0.12, 4.0, 10.0);
    let thickness = clamp(shorter * 0.2, 8.0, 24.0);
    let (samples, maximum) = profile(bezel, thickness);
    let columns = (width * density).ceil() as usize;
    let rows = (height * density).ceil() as usize;
    let mut field = Rgba::new(columns, rows);
    let mut shine = Rgba::new(columns, rows);
    let mut bright = Rgba::new(columns, rows);
    let mut at = exact::Edge::default();
    let most = (width / 2.0).min(height / 2.0);
    let exponent = shape.exponent as f64;
    for y in 0..rows {
        for x in 0..columns {
            let px = ((x as f64 + 0.5) * width) / columns as f64 - width / 2.0;
            let py = ((y as f64 + 0.5) * height) / rows as f64 - height / 2.0;
            let radius = clamp(shape.radius_at_f64(px, py), 0.0, most);
            exact::edge_of(px, py, width / 2.0, height / 2.0, radius, exponent, &mut at);
            let distance = -at.distance;
            let nx = at.x * js_sign(px);
            let ny = at.y * js_sign(py);
            let mut shift = 0.0;
            if (0.0..bezel).contains(&distance) {
                let sample = (distance / bezel) * 127.0;
                let lower = sample.floor() as usize;
                let a = samples[lower] as f64;
                let b = samples[(lower + 1).min(127)] as f64;
                shift = a + (b - a) * (sample - lower as f64);
            }
            let i = (y * columns + x) * 4;
            field.data[i] = byte(127.5 + ((nx * shift) / maximum) * 127.5);
            field.data[i + 1] = byte(127.5 + ((ny * shift) / maximum) * 127.5);
            field.data[i + 2] = 128;
            field.data[i + 3] = 255;

            let light = -(nx + ny) * std::f64::consts::FRAC_1_SQRT_2;
            let glint = light.max(0.0).powi(3);
            let reflected = (-light).max(0.0).powi(3);
            shine.data[i] = 255;
            shine.data[i + 1] = 255;
            shine.data[i + 2] = 255;
            let mut alpha = 0.0;
            if distance >= 0.0 {
                let bands = [0.18, 0.42, 0.66].map(|centre: f64| (-((distance - centre) / 0.22).powi(2)).exp());
                let peak = bands[0].max(bands[1]).max(bands[2]);
                alpha = peak * (0.06 + 0.8 * glint + 0.35 * reflected) * 0.85;
                for (channel, band) in bands.iter().enumerate() {
                    shine.data[i + channel] = byte(255.0 * (0.65 + 0.35 * if peak != 0.0 { band / peak } else { 0.0 }));
                }
                let wide = [0.4, 0.5, 0.6].map(|centre: f64| (-((distance - centre) / 0.4).powi(2)).exp());
                let top = wide[0].max(wide[1]).max(wide[2]);
                for (channel, band) in wide.iter().enumerate() {
                    bright.data[i + channel] = byte(255.0 * (0.85 + 0.15 * if top != 0.0 { band / top } else { 0.0 }));
                }
                bright.data[i + 3] = byte(clamp(top * (0.55 + 0.3 * glint + 0.15 * reflected), 0.0, 1.0) * 255.0);
            }
            shine.data[i + 3] = byte(clamp(alpha, 0.0, 1.0) * 255.0);
        }
    }
    SelectionMaps {
        field,
        shine,
        bright,
        scale: maximum * 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bezel_runs_from_one_to_none() {
        assert!((bezel(0.0) - 1.0).abs() < 0.05);
        assert!(bezel(1.0).abs() < 1e-6);
    }

    #[test]
    fn lens_map_is_neutral_in_the_middle() {
        let shape = Shape::capsule(72.0, 52.0);
        let map = lens_map(&shape, &TAB_LENS, &DARK_LIGHT, 1.0);
        let i = (26 * map.across.columns + 36) * 4;
        // A hair under one half, which rounds to 127 here as in JavaScript: the light map's alpha, which is 0 there,
        // is what keeps the middle exactly as it was.
        assert!((127..=128).contains(&map.across.data[i]));
        assert!((127..=128).contains(&map.down.data[i]));
        assert_eq!(map.light.data[i + 3], 0);
    }

    #[test]
    fn skipping_the_flat_middle_changes_no_byte() {
        for (width, height, radii) in [
            (301.0, 187.5, [22.0; 4]),
            (640.0, 96.0, [30.0, 4.0, 0.0, 48.0]),
            (90.0, 90.0, [45.0; 4]),
            (12.0, 7.0, [3.0; 4]),
            // Drawn in bands.
            (613.0, 471.0, [22.0; 4]),
        ] {
            for corner in [1.0, 1.4, 12.0] {
                let shape = Shape::with_corner_radii(width, height, radii, corner);
                for light in [DARK_LIGHT, LIGHT_LIGHT] {
                    for density in [1.0, 1.25, 2.0] {
                        let quick = lens_map(&shape, &GLASS, &light, density);
                        let full = draw_lens_map(&shape, &GLASS, &light, density, None);
                        assert!(quick.across.data == full.across.data, "across, {shape:?} at {density}");
                        assert!(quick.down.data == full.down.data, "down, {shape:?} at {density}");
                        assert!(quick.light.data == full.light.data, "light, {shape:?} at {density}");
                        assert!(quick.shape.data == full.shape.data, "shape, {shape:?} at {density}");
                    }
                }
            }
        }
    }

    #[test]
    fn rim_map_lights_the_top_left() {
        let shape = Shape::capsule(150.0, 150.0);
        let map = rim_map(&shape, 0.8, 1.0, [255.0, 255.0, 255.0, 0.08]);
        // Along the left edge, half way down, the rim is lit.
        let i = (75 * map.columns) * 4;
        assert!(map.data[i + 3] > 0);
    }
}
