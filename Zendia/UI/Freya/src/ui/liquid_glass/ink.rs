/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Ink: the colour of text and icons on glass, solved against what can be behind them so it stays legible over any
//! tint, any transparency setting and anything behind the window (Zendia/Documentation/InkSystem.md).
//!
//! Pure maths, no Freya: APCA contrast, OKLCH lightness, a [`Backdrop`] (the range of colours ink can end up on), and
//! [`solve_ink`], which picks a polarity, moves a starting colour's lightness only as far as its [`InkLevel`] needs,
//! and keeps the levels apart by contrast when the glass can't give every level its target.

use std::cell::RefCell;
use std::collections::HashMap;

/// Whether ink is solved at all: on, unless `ZENDIA_INK=0` (to compare with the theme's plain colours).
pub fn ink_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("ZENDIA_INK").map_or(true, |value| value != "0"))
}

/// A colour in sRGB, channels 0–1, opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

pub const BLACK: Rgb = Rgb::new(0.0, 0.0, 0.0);
pub const WHITE: Rgb = Rgb::new(1.0, 1.0, 1.0);

impl Rgb {
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    /// From 0–255 channels.
    pub fn from_u8(r: u8, g: u8, b: u8) -> Self {
        Self::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
    }

    pub fn to_u8(self) -> [u8; 3] {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        [q(self.r), q(self.g), q(self.b)]
    }

    /// `self` share `t` of the way to `other`, in stored sRGB values, as alpha compositing mixes them.
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        Rgb::new(
            self.r + (other.r - self.r) * t,
            self.g + (other.g - self.g) * t,
            self.b + (other.b - self.b) * t,
        )
    }

    /// `colour` at `alpha` painted over this.
    pub fn under(self, colour: Rgb, alpha: f32) -> Rgb {
        self.mix(colour, alpha)
    }

    /// APCA's screen luminance (its simple 2.4 exponent, not the piecewise sRGB curve).
    pub fn apca_y(self) -> f32 {
        let lin = |v: f32| v.clamp(0.0, 1.0).powf(2.4);
        0.212_672_9 * lin(self.r) + 0.715_152_2 * lin(self.g) + 0.072_175 * lin(self.b)
    }

    /// Lightness as a number 0–1 (OKLab's L).
    pub fn lightness(self) -> f32 {
        Oklch::from_rgb(self).l
    }

    fn key(self) -> [u8; 3] {
        self.to_u8()
    }
}

/// APCA's lightness contrast (Lc) of `text` on `background`: positive for dark on light, negative for light on dark,
/// up to about ±106. APCA 0.0.98G-4g.
pub fn apca(text: Rgb, background: Rgb) -> f32 {
    const BLACK_THRESHOLD: f32 = 0.022;
    const BLACK_CLAMP: f32 = 1.414;
    let clamp = |y: f32| {
        if y >= BLACK_THRESHOLD {
            y
        } else {
            y + (BLACK_THRESHOLD - y).powf(BLACK_CLAMP)
        }
    };
    let t = clamp(text.apca_y());
    let b = clamp(background.apca_y());
    if (b - t).abs() < 0.0005 {
        return 0.0;
    }
    if b > t {
        let s = (b.powf(0.56) - t.powf(0.57)) * 1.14;
        if s < 0.1 { 0.0 } else { (s - 0.027) * 100.0 }
    } else {
        let s = (b.powf(0.65) - t.powf(0.62)) * 1.14;
        if s > -0.1 { 0.0 } else { (s + 0.027) * 100.0 }
    }
}

/// The WCAG 2 contrast ratio, reported beside APCA for reference.
pub fn wcag_ratio(a: Rgb, b: Rgb) -> f32 {
    let lum = |c: Rgb| {
        let lin = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// A colour in OKLCH: lightness 0–1, chroma, hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

impl Oklch {
    pub fn from_rgb(rgb: Rgb) -> Self {
        let lin = |v: f32| {
            if v <= 0.040_45 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (lin(rgb.r), lin(rgb.g), lin(rgb.b));
        let l = 0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_995 * b;
        let m = 0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b;
        let s = 0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b;
        let (l, m, s) = (l.cbrt(), m.cbrt(), s.cbrt());
        let ok_l = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
        let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
        let bb = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
        Oklch {
            l: ok_l,
            c: (a * a + bb * bb).sqrt(),
            h: bb.atan2(a).to_degrees().rem_euclid(360.0),
        }
    }

    /// The colour in sRGB, or `None` when it's outside it.
    pub fn to_rgb_checked(self) -> Option<Rgb> {
        let (a, b) = (self.c * self.h.to_radians().cos(), self.c * self.h.to_radians().sin());
        let l = self.l + 0.396_337_78 * a + 0.215_803_76 * b;
        let m = self.l - 0.105_561_346 * a - 0.063_854_17 * b;
        let s = self.l - 0.089_484_18 * a - 1.291_485_5 * b;
        let (l, m, s) = (l * l * l, m * m * m, s * s * s);
        let r = 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s;
        let g = -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s;
        let bl = -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s;
        let enc = |v: f32| {
            if v <= 0.003_130_8 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            }
        };
        let out = Rgb::new(enc(r), enc(g), enc(bl));
        let inside = |v: f32| (-0.001..=1.001).contains(&v);
        (inside(out.r) && inside(out.g) && inside(out.b))
            .then(|| Rgb::new(out.r.clamp(0.0, 1.0), out.g.clamp(0.0, 1.0), out.b.clamp(0.0, 1.0)))
    }

    /// The colour in sRGB, its chroma lowered until it fits (hue and lightness kept).
    pub fn to_rgb(self) -> Rgb {
        if let Some(rgb) = self.to_rgb_checked() {
            return rgb;
        }
        let (mut lo, mut hi) = (0.0_f32, self.c);
        for _ in 0..16 {
            let mid = (lo + hi) / 2.0;
            if (Oklch { c: mid, ..self }).to_rgb_checked().is_some() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        Oklch { c: lo, ..self }.to_rgb_checked().unwrap_or_else(|| {
            let v = self.l.clamp(0.0, 1.0);
            Oklch { l: v, c: 0.0, h: 0.0 }
                .to_rgb_checked()
                .unwrap_or(Rgb::new(v, v, v))
        })
    }
}

/// How strongly ink shows (InkSystem.md section 4). Hierarchy is contrast, never opacity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum InkLevel {
    /// Titles, tab names, menu items, button labels, values.
    #[default]
    Primary,
    /// Details under a title, section labels, placeholders.
    Secondary,
    /// Dates and group headers, hints, counts; 12px semibold or larger only.
    Tertiary,
    /// Controls that can't be used now.
    Disabled,
}

impl InkLevel {
    /// The APCA Lc this level must reach, with or without Increase Contrast.
    pub fn target(self, increase_contrast: bool) -> f32 {
        let base = match self {
            InkLevel::Primary => 75.0,
            InkLevel::Secondary => 60.0,
            InkLevel::Tertiary => 45.0,
            InkLevel::Disabled => 30.0,
        };
        if increase_contrast { base + 15.0 } else { base }
    }
}

/// Dark ink on a light backdrop, or light ink on a dark one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Polarity {
    Dark,
    Light,
}

impl Polarity {
    /// The ink's own extreme: black for dark ink.
    pub fn extreme(self) -> Rgb {
        match self {
            Polarity::Dark => BLACK,
            Polarity::Light => WHITE,
        }
    }

    pub fn opposite(self) -> Polarity {
        match self {
            Polarity::Dark => Polarity::Light,
            Polarity::Light => Polarity::Dark,
        }
    }
}

/// The most colours a backdrop keeps: a gradient's stops, each over black and over white, with and without an overlay.
const MAX_SAMPLES: usize = 16;

/// What can lie behind ink: the corners of the range of colours it may end up on (InkSystem.md section 5). Ink that
/// passes against every corner passes against everything between, because contrast only grows away from the ink.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    samples: [Rgb; MAX_SAMPLES],
    count: usize,
}

impl Backdrop {
    /// Exactly one colour (an opaque fill, or a band squeezed to a point).
    pub fn exact(colour: Rgb) -> Self {
        Self::of(&[colour])
    }

    /// Up to sixteen colours; extras are dropped.
    pub fn of(colours: &[Rgb]) -> Self {
        let mut samples = [BLACK; MAX_SAMPLES];
        let count = colours.len().clamp(1, MAX_SAMPLES);
        if colours.is_empty() {
            samples[0] = Rgb::new(0.5, 0.5, 0.5);
        }
        for (slot, colour) in samples.iter_mut().zip(colours.iter()) {
            *slot = *colour;
        }
        Self { samples, count }
    }

    /// Coats of `colours` at `alpha` over anything at all: each over black and over white. The window's glass, which
    /// can't know the desktop behind it.
    pub fn coat(colours: &[Rgb], alpha: f32) -> Self {
        Self::coat_over_band(colours, alpha, 0.0, 1.0)
    }

    /// Coats of `colours` at `alpha` over a grey band from `low` to `high` lightness (stored values): floating glass
    /// over a page it squeezed into that band (InkSystem.md section 7).
    pub fn coat_over_band(colours: &[Rgb], alpha: f32, low: f32, high: f32) -> Self {
        let mut out = Vec::with_capacity(colours.len() * 2);
        let grey = |v: f32| Rgb::new(v, v, v);
        for colour in colours.iter().take(MAX_SAMPLES / 2) {
            out.push(grey(low).under(*colour, alpha));
            out.push(grey(high).under(*colour, alpha));
        }
        Self::of(&out)
    }

    pub fn samples(&self) -> &[Rgb] {
        &self.samples[..self.count]
    }

    /// A fill at `alpha` painted over this backdrop: a plate's own backdrop.
    pub fn under(&self, fill: Rgb, alpha: f32) -> Self {
        let mut out = *self;
        for sample in out.samples[..out.count].iter_mut() {
            *sample = sample.under(fill, alpha);
        }
        out
    }

    /// The darkest and lightest corners' lightness.
    pub fn lightness_range(&self) -> (f32, f32) {
        self.samples()
            .iter()
            .map(|c| c.lightness())
            .fold((f32::MAX, f32::MIN), |(lo, hi), l| (lo.min(l), hi.max(l)))
    }

    /// The mean colour, for the hue ink is pulled toward.
    pub fn mean(&self) -> Rgb {
        let n = self.count as f32;
        let sum = self
            .samples()
            .iter()
            .fold((0.0, 0.0, 0.0), |acc, c| (acc.0 + c.r, acc.1 + c.g, acc.2 + c.b));
        Rgb::new(sum.0 / n, sum.1 / n, sum.2 / n)
    }

    /// The worst Lc `ink` reaches in `polarity`'s direction across the range (0 where it goes the wrong way).
    pub fn worst_lc(&self, ink: Rgb, polarity: Polarity) -> f32 {
        self.samples()
            .iter()
            .map(|bg| directed(apca(ink, *bg), polarity))
            .fold(f32::MAX, f32::min)
    }

    /// The worst WCAG 2 ratio of `ink` across the range.
    pub fn worst_ratio(&self, ink: Rgb) -> f32 {
        self.samples()
            .iter()
            .map(|bg| wcag_ratio(ink, *bg))
            .fold(f32::MAX, f32::min)
    }

    fn key(&self) -> Vec<[u8; 3]> {
        self.samples().iter().map(|c| c.key()).collect()
    }
}

/// Lc counted in the direction a polarity needs: dark ink wants positive Lc.
fn directed(lc: f32, polarity: Polarity) -> f32 {
    match polarity {
        Polarity::Dark => lc.max(0.0),
        Polarity::Light => (-lc).max(0.0),
    }
}

/// A solved ink: its colour, its polarity, and the worst contrast it reaches across the backdrop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub colour: Rgb,
    pub polarity: Polarity,
    /// The worst Lc across the backdrop.
    pub lc: f32,
    /// The Lc this ink was solved for: the level's target, or less when the glass can't give it (see [`solve_ink`]).
    pub aimed: f32,
}

/// The polarity ink takes on `backdrop`. Ink follows the glass's own tint: the polarity that reads better on the
/// backdrop's middle (for a coat over anything, the coat over a mid grey) wins, so light glass keeps dark text and
/// dark glass light text. `preferred` (the scheme's own) wins when the two are within Lc 10 there.
pub fn choose_polarity(backdrop: &Backdrop, preferred: Polarity) -> Polarity {
    let middle = backdrop.mean();
    let reach = |polarity: Polarity| directed(apca(polarity.extreme(), middle), polarity);
    if reach(preferred.opposite()) >= reach(preferred) + 10.0 {
        preferred.opposite()
    } else {
        preferred
    }
}

/// The most contrast any ink of `polarity` reaches across the whole of `backdrop`: its extreme's worst Lc.
pub fn reachable(backdrop: &Backdrop, polarity: Polarity) -> f32 {
    backdrop.worst_lc(polarity.extreme(), polarity)
}

/// The colour nearest `start` (same hue, lightness moved as little as possible) that reaches `target` in `polarity`
/// across `backdrop`. When even the extreme falls short, the extreme.
pub fn solve_lightness(backdrop: &Backdrop, start: Rgb, polarity: Polarity, target: f32) -> Rgb {
    if backdrop.worst_lc(start, polarity) >= target {
        return start;
    }
    let lch = Oklch::from_rgb(start);
    let end = match polarity {
        Polarity::Dark => 0.0,
        Polarity::Light => 1.0,
    };
    let at = |t: f32| {
        Oklch {
            l: lch.l + (end - lch.l) * t,
            ..lch
        }
        .to_rgb()
    };
    if backdrop.worst_lc(at(1.0), polarity) < target {
        return polarity.extreme();
    }
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        if backdrop.worst_lc(at(mid), polarity) >= target {
            hi = mid
        } else {
            lo = mid
        }
    }
    at(hi)
}

/// Pulls a near-neutral ink toward the backdrop's hue, as Apple's vibrancy does: as much colour as it can take (up to
/// a chroma of 0.06) and still reach `target`, so ink on deep red glass is a light pink and on pale blue a navy.
fn pull_hue(ink: Rgb, backdrop: &Backdrop, polarity: Polarity, target: f32) -> Rgb {
    let own = Oklch::from_rgb(ink);
    if own.c > 0.03 {
        return ink;
    }
    let tint = Oklch::from_rgb(backdrop.mean());
    if tint.c < 0.02 {
        return ink;
    }
    let at = |c: f32| Oklch { l: own.l, c, h: tint.h }.to_rgb();
    let most = 0.06_f32.min(tint.c);
    if backdrop.worst_lc(at(most), polarity) >= target {
        return at(most);
    }
    let (mut lo, mut hi) = (0.0_f32, most);
    for _ in 0..12 {
        let mid = (lo + hi) / 2.0;
        if backdrop.worst_lc(at(mid), polarity) >= target {
            lo = mid
        } else {
            hi = mid
        }
    }
    if lo < 0.005 { ink } else { at(lo) }
}

/// Solves one ink (InkSystem.md section 6): polarity, lightness, hue.
///
/// `starts` are the colours to begin from for dark and for light ink (the theme's text colour in the light and dark
/// scheme); `preferred` is the scheme's own polarity. `fixed` forces the polarity already chosen for the surface, so
/// every level on one surface agrees.
///
/// When the glass can't give Primary its target across the whole backdrop (see-through glass over anything at all),
/// no colour can, so the levels keep their proportions instead: Primary takes the most the glass allows, and each
/// other level the same share of that as its target is of Primary's. Hierarchy stays contrast, never all levels
/// collapsing to the same black or white.
pub fn solve_ink(
    level: InkLevel,
    backdrop: &Backdrop,
    starts: InkStarts,
    preferred: Polarity,
    increase_contrast: bool,
    fixed: Option<Polarity>,
) -> Ink {
    let key = CacheKey {
        level,
        backdrop: backdrop.key(),
        starts: (starts.dark.key(), starts.light.key(), starts.pull_hue),
        preferred,
        increase_contrast,
        fixed,
    };
    if let Some(found) = CACHE.with(|cache| cache.borrow().get(&key).copied()) {
        return found;
    }
    let polarity = fixed.unwrap_or_else(|| choose_polarity(backdrop, preferred));
    let primary = InkLevel::Primary.target(increase_contrast);
    let target = level.target(increase_contrast) * (reachable(backdrop, polarity) / primary).min(1.0);
    let start = match polarity {
        Polarity::Dark => starts.dark,
        Polarity::Light => starts.light,
    };
    let mut colour = solve_lightness(backdrop, start, polarity, target);
    if starts.pull_hue {
        colour = pull_hue(colour, backdrop, polarity, target);
    }
    let ink = Ink {
        colour,
        polarity,
        lc: backdrop.worst_lc(colour, polarity),
        aimed: target,
    };
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() > 4096 {
            cache.clear();
        }
        cache.insert(key, ink);
    });
    ink
}

/// The colours an ink starts from, one per polarity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InkStarts {
    pub dark: Rgb,
    pub light: Rgb,
    /// Whether a neutral ink may take the backdrop's hue (text and mono icons yes; an accent keeps its own).
    pub pull_hue: bool,
}

impl InkStarts {
    pub fn neutral(dark: Rgb, light: Rgb) -> Self {
        Self {
            dark,
            light,
            pull_hue: true,
        }
    }

    /// An accent: the same colour both ways, its hue kept.
    pub fn accent(dark: Rgb, light: Rgb) -> Self {
        Self {
            dark,
            light,
            pull_hue: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    level: InkLevel,
    backdrop: Vec<[u8; 3]>,
    starts: ([u8; 3], [u8; 3], bool),
    preferred: Polarity,
    increase_contrast: bool,
    fixed: Option<Polarity>,
}

thread_local! {
    static CACHE: RefCell<HashMap<CacheKey, Ink>> = RefCell::new(HashMap::new());
}

/// The band of backdrop lightness (stored grey values) on which `ink` reaches `target`: where floating glass squeezes
/// what shows through it (InkSystem.md section 7). Lightness here is a grey's stored value, 0 black to 1 white.
pub fn band_for(ink: Rgb, polarity: Polarity, target: f32) -> (f32, f32) {
    let passes = |v: f32| directed(apca(ink, Rgb::new(v, v, v)), polarity) >= target;
    match polarity {
        Polarity::Dark => {
            if !passes(1.0) {
                return (1.0, 1.0);
            }
            let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.0;
                if passes(mid) { hi = mid } else { lo = mid }
            }
            (hi, 1.0)
        }
        Polarity::Light => {
            if !passes(0.0) {
                return (0.0, 0.0);
            }
            let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
            for _ in 0..16 {
                let mid = (lo + hi) / 2.0;
                if passes(mid) { lo = mid } else { hi = mid }
            }
            (0.0, lo)
        }
    }
}

/// A glass's tones (InkSystem.md section 6): what black and white are in the reference designs, made of the glass's
/// own colour, laid over the glass without changing it. On dark-reading glass the ink is a pale tone of the glass's
/// hue and the inverted pill a solid of that tone with deep lettering; on light-reading glass the other way round.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tones {
    /// The ink's side: light ink on dark glass.
    pub ink: Polarity,
    /// Ink at each level, solved over the glass.
    pub primary: Rgb,
    pub secondary: Rgb,
    pub tertiary: Rgb,
    pub disabled: Rgb,
    /// The glass's own colour, opaque: lettering on an inverted pill, and the deepest well.
    pub glass: Rgb,
    /// Lettering on a plate of `primary` (the inverted pill, a solid icon circle).
    pub on_primary: Rgb,
}

/// Light ink's lightness: a pale tone, nearly white.
pub const PALE_INK_L: f32 = 0.985;
/// Dark ink's lightness: a deep tone, nearly black.
pub const DEEP_INK_L: f32 = 0.2;
/// How much colour pale ink carries (deep ink twice this): enough to belong to the glass, little enough to read as ink.
pub const INK_CHROMA: f32 = 0.03;

/// A tone of `hue_of`'s hue at lightness `l`, as colourful as it can be up to `max_chroma`.
pub fn tone(hue_of: Rgb, l: f32, max_chroma: f32) -> Rgb {
    let source = Oklch::from_rgb(hue_of);
    Oklch {
        l,
        c: source.c.min(max_chroma),
        h: source.h,
    }
    .to_rgb()
}

/// The tones of glass over `backdrop` whose ink is `ink`: pale and deep tones of the glass's mean colour.
pub fn tones(backdrop: &Backdrop, ink: Polarity, increase_contrast: bool) -> Tones {
    let glass_mean = backdrop.mean();
    let (pale, deep) = (
        tone(glass_mean, PALE_INK_L, INK_CHROMA),
        tone(glass_mean, DEEP_INK_L, INK_CHROMA * 2.0),
    );
    let glass = match ink {
        Polarity::Light => tone(glass_mean, Oklch::from_rgb(glass_mean).l.min(0.3), 0.09),
        Polarity::Dark => tone(glass_mean, Oklch::from_rgb(glass_mean).l.max(0.95), 0.04),
    };
    // Primary is the full pale (or deep) tone; the quieter levels start from the glass's own tone and stop at their
    // target, so each is its own softer tone of the hue, as the references' grey secondary text is.
    let primary = solve_ink(
        InkLevel::Primary,
        backdrop,
        InkStarts {
            dark: deep,
            light: pale,
            pull_hue: false,
        },
        ink,
        increase_contrast,
        Some(ink),
    )
    .colour;
    let soft = InkStarts {
        dark: tone(glass_mean, Oklch::from_rgb(glass_mean).l, INK_CHROMA * 2.0),
        light: tone(glass_mean, Oklch::from_rgb(glass_mean).l, INK_CHROMA * 2.0),
        pull_hue: false,
    };
    let level = |level: InkLevel| solve_ink(level, backdrop, soft, ink, increase_contrast, Some(ink)).colour;
    let on_primary = solve_ink(
        InkLevel::Primary,
        &Backdrop::exact(primary),
        InkStarts {
            dark: glass,
            light: glass,
            pull_hue: false,
        },
        ink.opposite(),
        increase_contrast,
        Some(ink.opposite()),
    )
    .colour;
    Tones {
        ink,
        primary,
        secondary: level(InkLevel::Secondary),
        tertiary: level(InkLevel::Tertiary),
        disabled: level(InkLevel::Disabled),
        glass,
        on_primary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(v: u32) -> Rgb {
        Rgb::from_u8((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    #[test]
    fn apca_matches_the_reference_values() {
        // APCA's published examples: #888 on #fff is Lc 63.06, #fff on #888 is -68.54, #000 on #aaa 58.15.
        assert!((apca(hex(0x888888), WHITE) - 63.06).abs() < 0.2);
        assert!((apca(WHITE, hex(0x888888)) + 68.54).abs() < 0.2);
        assert!((apca(BLACK, hex(0xaaaaaa)) - 58.15).abs() < 0.2);
    }

    #[test]
    fn oklch_round_trips() {
        for colour in [hex(0x7aa2f7), hex(0xf7768e), hex(0x1a1b26), WHITE, BLACK, hex(0x3760bf)] {
            let back = Oklch::from_rgb(colour).to_rgb();
            assert!((back.r - colour.r).abs() < 0.002, "{colour:?} -> {back:?}");
            assert!((back.g - colour.g).abs() < 0.002);
            assert!((back.b - colour.b).abs() < 0.002);
        }
    }

    /// The table in InkSystem.md section 6: at the default tinting no ink passes Secondary across a coat over anything.
    #[test]
    fn see_through_glass_cannot_pass_alone_at_the_default_tinting() {
        let alpha = 0.3 + 0.62 * 0.25;
        for coat in [hex(0xffffff), hex(0xbe5a8c), hex(0x787d96), hex(0x1e202d)] {
            let backdrop = Backdrop::coat(&[coat], alpha);
            let best = reachable(&backdrop, Polarity::Dark).max(reachable(&backdrop, Polarity::Light));
            assert!(best < 60.0, "{coat:?} reaches {best}");
        }
    }

    #[test]
    fn ink_follows_the_tint() {
        let alpha = 0.3 + 0.62 * 0.25;
        let deep = Backdrop::coat(&[Rgb::from_u8(60, 30, 80)], alpha);
        assert_eq!(choose_polarity(&deep, Polarity::Dark), Polarity::Light);
        let light = Backdrop::coat(&[Rgb::from_u8(250, 235, 240)], alpha);
        assert_eq!(choose_polarity(&light, Polarity::Light), Polarity::Dark);
    }

    /// Where the glass allows it, every level reaches its target; where it doesn't, levels keep their order.
    #[test]
    fn levels_pass_or_keep_their_order() {
        let text = InkStarts::neutral(hex(0x3760bf), hex(0xc0caf5));
        for tinting in [0.0, 0.25, 0.5, 1.0] {
            for coat in [
                hex(0xffffff),
                hex(0xbe5a8c),
                hex(0x787d96),
                hex(0x1e202d),
                hex(0x9ece6a),
                hex(0xe0af68),
            ] {
                for contrast in [false, true] {
                    let alpha = if contrast { 0.94 } else { 0.3 + 0.62 * tinting };
                    let backdrop = Backdrop::coat(&[coat], alpha);
                    let polarity = choose_polarity(&backdrop, Polarity::Dark);
                    let full = reachable(&backdrop, polarity) >= InkLevel::Primary.target(contrast);
                    let mut last = f32::MAX;
                    for level in [InkLevel::Primary, InkLevel::Secondary, InkLevel::Tertiary] {
                        let ink = solve_ink(level, &backdrop, text, Polarity::Dark, contrast, Some(polarity));
                        assert!(ink.lc >= ink.aimed - 0.5, "{level:?} on {coat:?} at {tinting}: {ink:?}");
                        if full {
                            assert!(
                                ink.lc >= level.target(contrast) - 0.5,
                                "{level:?} on {coat:?} at {tinting}"
                            );
                        }
                        assert!(ink.aimed < last);
                        last = ink.aimed;
                    }
                }
            }
        }
    }

    /// Near-opaque glass of a light or dark tint gives every level its target. (A mid tone, as a saturated pink, can't
    /// give Primary 75 to any ink even when opaque: white on it reaches about 70.)
    #[test]
    fn opaque_tinted_glass_passes_every_level() {
        let text = InkStarts::neutral(hex(0x3760bf), hex(0xc0caf5));
        for coat in [hex(0xffffff), hex(0xf2dde6), hex(0x1e202d), hex(0x3b2a4a)] {
            let backdrop = Backdrop::coat(&[coat], 0.94);
            for level in [InkLevel::Primary, InkLevel::Secondary, InkLevel::Tertiary] {
                let ink = solve_ink(level, &backdrop, text, Polarity::Dark, false, None);
                assert!(ink.lc >= level.target(false) - 0.5, "{level:?} on {coat:?}: {ink:?}");
            }
        }
    }

    #[test]
    fn ink_that_already_passes_is_left_alone() {
        let paper = Backdrop::exact(WHITE);
        let start = hex(0x3760bf);
        let ink = solve_ink(
            InkLevel::Secondary,
            &paper,
            InkStarts::neutral(start, WHITE),
            Polarity::Dark,
            false,
            None,
        );
        assert_eq!(ink.colour, start);
    }

    #[test]
    fn accents_keep_their_hue() {
        let grey = Backdrop::coat(&[hex(0x787d96)], 0.6);
        let blue = hex(0x7aa2f7);
        let ink = solve_ink(
            InkLevel::Secondary,
            &grey,
            InkStarts::accent(blue, blue),
            Polarity::Light,
            false,
            None,
        );
        let (before, after) = (Oklch::from_rgb(blue), Oklch::from_rgb(ink.colour));
        assert!(
            (before.h - after.h).abs() < 3.0 || after.c < 0.02,
            "{before:?} -> {after:?}"
        );
    }

    #[test]
    fn bands_match_the_documented_ones() {
        let (low, high) = band_for(Rgb::new(0.12, 0.12, 0.12), Polarity::Dark, 75.0);
        assert!((low - 0.81).abs() < 0.03 && high == 1.0, "{low}");
        let (low, high) = band_for(WHITE, Polarity::Light, 75.0);
        assert!(low == 0.0 && (high - 0.48).abs() < 0.03, "{high}");
    }

    #[test]
    fn tones_are_coloured_and_keep_their_order() {
        for tint in [
            hex(0xbe5a8c),
            hex(0x7aa2f7),
            hex(0x9ece6a),
            hex(0xe0af68),
            hex(0x3b2a4a),
            hex(0xf2c4d6),
        ] {
            for preferred in [Polarity::Dark, Polarity::Light] {
                let backdrop = Backdrop::coat(&[tint], 0.455);
                let ink = choose_polarity(&backdrop, preferred);
                let t = tones(&backdrop, ink, false);
                let lc = |c: Rgb| backdrop.worst_lc(c, ink);
                assert!(
                    lc(t.primary) > lc(t.secondary) && lc(t.secondary) > lc(t.tertiary),
                    "{tint:?}: {t:?}"
                );
                assert!(apca(t.on_primary, t.primary).abs() >= 74.5, "{tint:?}: {t:?}");
                // Where the glass gives Primary its target, the ink carries the glass's hue; where it can't, contrast
                // comes first and Primary is the plain extreme.
                if reachable(&backdrop, ink) >= InkLevel::Primary.target(false) + 3.0 {
                    assert!(Oklch::from_rgb(t.primary).c > 0.005, "{tint:?}: {t:?}");
                }
            }
        }
    }
}
