/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia's icon set and how it is drawn (`Documentation/IconGuide.md`).
//!
//! `Meta/icons/build.py` writes every meaning once per size, on that size's own grid: 12, 16, 20 and 32px. A file is
//! a list of layers in drawing order: areas and round-capped centre lines, each `primary`, `secondary` (duotone's
//! faint layer), `front` (parted from what's behind it by the size's gap), `cut` (a detail cut out of a secondary
//! area in mono, drawn at full strength in duotone) or `hole` (always cut out). This module parses those files once
//! and draws them with Skia, so one drawing serves mono, duotone, glass (a heavier line), Increase Contrast (no
//! secondary layer) and animation (layers moved, faded or drawn on).
//!
//! It depends on Freya and Skia only, so the glass module can use it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use skia_safe::{
    BlendMode, Canvas, Color as SkColor, Color4f, Paint, PaintCap, PaintJoin, PaintStyle, Path, PathEffect, Rect,
};

pub use super::icon_table::{ICON_ALIASES, ICON_TABLE, SPACE_ICON_ALIASES, SPACE_ICON_TABLE};

/// The motion a meaning plays (`IconGuide.md`, section 6). Everything else is still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconMotion {
    Still,
    /// Once, morphing one drawing into its other state.
    StateChange,
    /// Once, then back: "that worked".
    Confirmation,
    /// Follows a real value.
    Progress,
    /// Loops only while something is happening.
    Activity,
    /// Once: something arrived or finished.
    Event,
    /// Forward on hover, back on leave: the library button only.
    SignatureHover,
}

/// A meaning and its drawing at each size.
#[derive(Debug, PartialEq)]
pub struct IconEntry {
    pub name: &'static str,
    /// What the icon means (or, for a space icon, the words it is found by).
    pub meaning: &'static str,
    /// Whether a duotone variant is drawn.
    pub duotone: bool,
    pub motion: IconMotion,
    /// The files at 12, 16, 20 and 32px.
    pub files: [&'static [u8]; 4],
}

/// The fixed scale (`IconGuide.md`, section 2). No other sizes: a control that needs more presence takes the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum IconSize {
    /// 12px: inline status and tab badges. Never on glass.
    Small,
    /// 16px: lists, menus, sidebar rows, toolbar buttons.
    #[default]
    Regular,
    /// 20px: buttons on glass bars, the address bar, primary actions.
    Large,
    /// 32px and up: empty states, onboarding, library and dialog headers.
    Display(u16),
}

impl IconSize {
    /// A display size; below 32px it is 32px.
    pub fn display(px: u16) -> Self {
        IconSize::Display(px.max(32))
    }

    /// The size of the scale for a size asked for from outside (an agent's declared UI, an extension's toolbar
    /// slot): the scale has no other sizes.
    pub fn fit(px: f32) -> Self {
        if px <= 12.5 {
            IconSize::Small
        } else if px <= 17.5 {
            IconSize::Regular
        } else if px <= 26.0 {
            IconSize::Large
        } else {
            IconSize::display(px.round().clamp(32.0, 512.0) as u16)
        }
    }

    pub fn px(self) -> f32 {
        match self {
            IconSize::Small => 12.0,
            IconSize::Regular => 16.0,
            IconSize::Large => 20.0,
            IconSize::Display(px) => px.max(32) as f32,
        }
    }

    /// The drawing this size uses: its own grid's file (the 32px one for every display size).
    fn file(self) -> usize {
        match self {
            IconSize::Small => 0,
            IconSize::Regular => 1,
            IconSize::Large => 2,
            IconSize::Display(_) => 3,
        }
    }

    /// The line weight at this size, in px.
    pub fn weight(self) -> f32 {
        match self {
            IconSize::Small => 1.25,
            IconSize::Regular => 1.5,
            IconSize::Large => 1.75,
            IconSize::Display(_) => 2.5 * self.px() / 32.0,
        }
    }

    /// The stroke at this size; on glass a quarter px heavier (thin lines are lost first over a bent backdrop).
    pub fn stroke(self, on_glass: bool) -> f32 {
        if on_glass {
            self.weight() + GLASS_EXTRA_WEIGHT
        } else {
            self.weight()
        }
    }

    /// The smallest gap or cut-out at this size, in px.
    pub fn gap(self) -> f32 {
        match self {
            IconSize::Small | IconSize::Regular => 1.0,
            IconSize::Large => 1.25,
            IconSize::Display(_) => 2.0 * self.px() / 32.0,
        }
    }

    pub const ALL: [IconSize; 4] = [
        IconSize::Small,
        IconSize::Regular,
        IconSize::Large,
        IconSize::Display(32),
    ];
}

/// The default strength of a duotone icon's secondary layer (the theme's `icon_secondary`).
pub const DEFAULT_SECONDARY: f32 = 0.35;

/// How much heavier lines are on glass, in px.
pub const GLASS_EXTRA_WEIGHT: f32 = 0.25;

/// How strong progress's still-to-come part is on glass (`IconGuide.md`, section 3).
pub const GLASS_PROGRESS_SECONDARY: f32 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerRole {
    Primary,
    Secondary,
    Front,
    Cut,
    Hole,
}

/// One layer of a drawing, in the file's own px.
#[derive(Clone, Debug)]
pub struct IconLayer {
    pub role: LayerRole,
    /// A centre line with round caps and joins, rather than an area.
    pub line: bool,
    /// A line's weight in the file's px.
    pub weight: f32,
    /// The name an animation finds the layer by (`slash`, `star`, `waves`, `arrow`, ...).
    pub name: Option<String>,
    pub path: Path,
}

/// A parsed drawing at one size.
#[derive(Clone, Debug)]
pub struct IconDrawing {
    /// The grid it was drawn on, in px.
    pub grid: f32,
    pub gap: f32,
    pub layers: Vec<IconLayer>,
}

impl IconDrawing {
    pub fn has_layer(&self, name: &str) -> bool {
        self.layers.iter().any(|layer| layer.name.as_deref() == Some(name))
    }

    pub fn has_secondary(&self) -> bool {
        self.layers.iter().any(|layer| layer.role == LayerRole::Secondary)
    }
}

/// Which set a name is looked up in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconSet {
    /// Interface meanings.
    Interface,
    /// The icons people pick for a space.
    Spaces,
}

/// The interface entry for a meaning or one of its synonyms.
pub fn icon_entry(name: &str) -> Option<&'static IconEntry> {
    let name = name.trim();
    let name = name.strip_suffix(".svg").unwrap_or(name);
    if let Some(entry) = ICON_TABLE.iter().find(|entry| entry.name == name) {
        return Some(entry);
    }
    let target = ICON_ALIASES.iter().find(|(alias, _)| *alias == name)?.1;
    ICON_TABLE.iter().find(|entry| entry.name == target)
}

/// The space icon for a name, including the names spaces were given before the redesign.
pub fn space_icon_entry(name: &str) -> Option<&'static IconEntry> {
    let name = name.trim();
    let name = name.strip_suffix(".svg").unwrap_or(name);
    if let Some(entry) = SPACE_ICON_TABLE.iter().find(|entry| entry.name == name) {
        return Some(entry);
    }
    let target = SPACE_ICON_ALIASES.iter().find(|(alias, _)| *alias == name)?.1;
    SPACE_ICON_TABLE.iter().find(|entry| entry.name == target)
}

pub fn entry_in(set: IconSet, name: &str) -> Option<&'static IconEntry> {
    match set {
        IconSet::Interface => icon_entry(name),
        IconSet::Spaces => space_icon_entry(name),
    }
}

thread_local! {
    static DRAWINGS: RefCell<HashMap<(usize, usize), Rc<IconDrawing>>> = RefCell::new(HashMap::new());
}

/// The entry's drawing at `size`, parsed once.
pub fn drawing(entry: &'static IconEntry, size: IconSize) -> Option<Rc<IconDrawing>> {
    let file = size.file();
    let key = (entry as *const IconEntry as usize, file);
    if let Some(found) = DRAWINGS.with(|drawings| drawings.borrow().get(&key).cloned()) {
        return Some(found);
    }
    let parsed = Rc::new(parse(entry.files[file])?);
    DRAWINGS.with(|drawings| drawings.borrow_mut().insert(key, parsed.clone()));
    Some(parsed)
}

/// Reads a file Meta/icons/build.py wrote: the root's grid and gap, then every layer outside `<defs>`.
pub fn parse(bytes: &[u8]) -> Option<IconDrawing> {
    let text = std::str::from_utf8(bytes).ok()?;
    let root_end = text.find('>')?;
    let root = &text[..root_end];
    let grid: f32 = attribute(root, "width")?.parse().ok()?;
    let gap: f32 = attribute(root, "data-gap")?.parse().ok()?;
    let body = match (text.find("<defs>"), text.find("</defs>")) {
        (Some(start), Some(end)) => format!("{}{}", &text[..start], &text[end + "</defs>".len()..]),
        _ => text.to_string(),
    };
    let mut layers = Vec::new();
    let mut rest = body.as_str();
    while let Some(start) = rest.find("<path ") {
        let after = &rest[start..];
        let end = after.find("/>")?;
        let element = &after[..end];
        rest = &after[end + 2..];
        let class = attribute(element, "class")?;
        let mut words = class.split_whitespace();
        let role = match words.next()? {
            "primary" => LayerRole::Primary,
            "secondary" => LayerRole::Secondary,
            "front" => LayerRole::Front,
            "cut" => LayerRole::Cut,
            "hole" => LayerRole::Hole,
            _ => return None,
        };
        let line = words.any(|word| word == "line");
        let weight = attribute(element, "stroke-width")
            .and_then(|value| value.parse().ok())
            .unwrap_or(0.0);
        let path = Path::from_svg(attribute(element, "d")?)?;
        layers.push(IconLayer {
            role,
            line,
            weight,
            name: attribute(element, "id").map(str::to_string),
            path,
        });
    }
    if layers.is_empty() {
        return None;
    }
    Some(IconDrawing { grid, gap, layers })
}

fn attribute<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    let needle = format!(" {name}=\"");
    let start = element.find(&needle)? + needle.len();
    let end = element[start..].find('"')?;
    Some(&element[start..start + end])
}

/// How a layer is changed by an animation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerFx {
    pub alpha: f32,
    /// Scale about the icon's centre.
    pub scale: f32,
    /// Offset as a share of the icon's size.
    pub offset: (f32, f32),
    /// Rotation about the icon's centre, in degrees.
    pub rotate: f32,
    /// Vertical scale about the icon's middle line (a level bar rising and falling).
    pub stretch: f32,
    /// For a line: how much of it is drawn, from its start (variable draw).
    pub drawn: f32,
}

impl Default for LayerFx {
    fn default() -> Self {
        Self {
            alpha: 1.0,
            scale: 1.0,
            offset: (0.0, 0.0),
            rotate: 0.0,
            stretch: 1.0,
            drawn: 1.0,
        }
    }
}

/// How to draw an icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconStyle {
    pub colour: Color4f,
    /// Draw the duotone variant, with its secondary layer at this strength. Ignored for drawings without one.
    pub duotone: Option<f32>,
    /// Leave the secondary layer out (Increase Contrast): the main layer reads alone.
    pub hide_secondary: bool,
    /// Extra line weight in px (on glass).
    pub extra_weight: f32,
    /// Variable draw: the share drawn at full strength, from the bottom up, the rest at `progress_secondary`.
    pub progress: Option<f32>,
    pub progress_secondary: f32,
    /// An outline around the whole icon, in px, for an icon drawn over any content (the Vim hint pointer).
    pub halo: Option<(Color4f, f32)>,
    /// Draw only the secondary areas, at full strength: the shape a glass back takes (`IconGuide.md`, section 4.7).
    pub secondary_only: bool,
}

impl IconStyle {
    pub fn mono(colour: Color4f) -> Self {
        Self {
            colour,
            duotone: None,
            hide_secondary: false,
            extra_weight: 0.0,
            progress: None,
            progress_secondary: DEFAULT_SECONDARY,
            halo: None,
            secondary_only: false,
        }
    }
}

/// Draws `drawing` into a `size` square whose top-left is the canvas's origin.
pub fn paint_icon(
    canvas: &Canvas,
    drawing: &IconDrawing,
    size: f32,
    style: &IconStyle,
    fx: Option<&dyn Fn(&IconLayer) -> LayerFx>,
) {
    if let Some(progress) = style.progress {
        let progress = progress.clamp(0.0, 1.0);
        let split = size * (1.0 - progress);
        let faint = IconStyle {
            progress: None,
            colour: style.colour,
            ..*style
        };
        let progress_bounds = Rect::from_xywh(-size * 0.5, -size * 0.5, size * 2.0, size * 2.0);
        canvas.save();
        canvas.clip_rect(Rect::from_xywh(-size, -size, size * 3.0, split + size), None, true);
        canvas.save_layer_alpha_f(Some(progress_bounds), style.progress_secondary);
        paint_icon(canvas, drawing, size, &faint, fx);
        canvas.restore();
        canvas.restore();
        canvas.save();
        canvas.clip_rect(Rect::from_xywh(-size, split, size * 3.0, size * 2.0), None, true);
        paint_icon(canvas, drawing, size, &faint, fx);
        canvas.restore();
        return;
    }
    let scale = size / drawing.grid;
    let count = canvas.save();
    canvas.scale((scale, scale));
    let extra = style.extra_weight / scale;
    let colour = style.colour;
    let fx_of = |layer: &IconLayer| fx.map(|fx| fx(layer)).unwrap_or_default();
    // Bound offscreen layers tightly to the icon's local grid (plus stroke/halo/animation margin)
    // instead of passing `None` bounds, which otherwise allocates a full-window GPU render target
    // for every icon on every redraw.
    let halo_pad = style.halo.map_or(0.0, |(_, w)| w / scale);
    let pad = (extra + halo_pad + drawing.gap + 4.0).max(4.0);
    let layer_bounds = Rect::from_xywh(-pad, -pad, drawing.grid + pad * 2.0, drawing.grid + pad * 2.0);
    let layer_rec = skia_safe::canvas::SaveLayerRec::default().bounds(&layer_bounds);
    if style.secondary_only {
        canvas.save_layer(&layer_rec);
        for layer in drawing.layers.iter().filter(|layer| layer.role == LayerRole::Secondary) {
            draw_layer(
                canvas,
                drawing,
                layer,
                colour,
                0.0,
                extra,
                BlendMode::SrcOver,
                &fx_of(layer),
            );
        }
        canvas.restore();
        canvas.restore_to_count(count);
        return;
    }
    if let Some((halo, width)) = style.halo {
        // The silhouette, widened, under the icon: every area and line, not what is cut out of them.
        let grow = width / scale;
        canvas.save_layer(&layer_rec);
        for layer in &drawing.layers {
            if matches!(layer.role, LayerRole::Cut | LayerRole::Hole) {
                continue;
            }
            draw_layer(
                canvas,
                drawing,
                layer,
                halo,
                grow,
                extra,
                BlendMode::SrcOver,
                &fx_of(layer),
            );
        }
        canvas.restore();
    }
    let duotone = style.duotone.filter(|_| drawing.has_secondary());
    match duotone {
        None => {
            // Simple mono icons with no DstOut cutouts and no translucent multi-layer overlap can
            // draw directly onto the canvas without allocating any offscreen GPU layer.
            let needs_layer = drawing
                .layers
                .iter()
                .any(|l| matches!(l.role, LayerRole::Front | LayerRole::Cut | LayerRole::Hole))
                || (colour.a < 1.0 && drawing.layers.len() > 1);
            if needs_layer {
                canvas.save_layer(&layer_rec);
            }
            for layer in &drawing.layers {
                let layer_fx = fx_of(layer);
                match layer.role {
                    LayerRole::Primary | LayerRole::Secondary => draw_layer(
                        canvas,
                        drawing,
                        layer,
                        colour,
                        0.0,
                        extra,
                        BlendMode::SrcOver,
                        &layer_fx,
                    ),
                    LayerRole::Front => {
                        draw_layer(
                            canvas,
                            drawing,
                            layer,
                            colour,
                            drawing.gap,
                            extra,
                            BlendMode::DstOut,
                            &layer_fx,
                        );
                        draw_layer(
                            canvas,
                            drawing,
                            layer,
                            colour,
                            0.0,
                            extra,
                            BlendMode::SrcOver,
                            &layer_fx,
                        );
                    }
                    LayerRole::Cut | LayerRole::Hole => {
                        draw_layer(canvas, drawing, layer, colour, 0.0, extra, BlendMode::DstOut, &layer_fx)
                    }
                }
            }
            if needs_layer {
                canvas.restore();
            }
        }
        Some(secondary) => {
            if !style.hide_secondary {
                // The faint pass: secondary areas in one layer, so overlaps don't add up, with what is in front of
                // them, and what is cut out of them, taken away.
                canvas.save_layer_alpha_f(Some(layer_bounds), secondary.clamp(0.0, 1.0));
                for layer in &drawing.layers {
                    let layer_fx = fx_of(layer);
                    match layer.role {
                        LayerRole::Secondary => draw_layer(
                            canvas,
                            drawing,
                            layer,
                            colour,
                            0.0,
                            extra,
                            BlendMode::SrcOver,
                            &layer_fx,
                        ),
                        LayerRole::Front => draw_layer(
                            canvas,
                            drawing,
                            layer,
                            colour,
                            drawing.gap,
                            extra,
                            BlendMode::DstOut,
                            &layer_fx,
                        ),
                        LayerRole::Cut | LayerRole::Hole => {
                            draw_layer(canvas, drawing, layer, colour, 0.0, extra, BlendMode::DstOut, &layer_fx)
                        }
                        LayerRole::Primary => {}
                    }
                }
                canvas.restore();
            }
            // The full pass: the main layer, which reads on its own.
            let primary_needs_layer = drawing
                .layers
                .iter()
                .any(|l| matches!(l.role, LayerRole::Front | LayerRole::Hole))
                || (colour.a < 1.0
                    && drawing
                        .layers
                        .iter()
                        .filter(|l| matches!(l.role, LayerRole::Primary | LayerRole::Cut))
                        .count()
                        > 1);
            if primary_needs_layer {
                canvas.save_layer(&layer_rec);
            }
            for layer in &drawing.layers {
                let layer_fx = fx_of(layer);
                match layer.role {
                    LayerRole::Primary | LayerRole::Cut => draw_layer(
                        canvas,
                        drawing,
                        layer,
                        colour,
                        0.0,
                        extra,
                        BlendMode::SrcOver,
                        &layer_fx,
                    ),
                    LayerRole::Front => {
                        draw_layer(
                            canvas,
                            drawing,
                            layer,
                            colour,
                            drawing.gap,
                            extra,
                            BlendMode::DstOut,
                            &layer_fx,
                        );
                        draw_layer(
                            canvas,
                            drawing,
                            layer,
                            colour,
                            0.0,
                            extra,
                            BlendMode::SrcOver,
                            &layer_fx,
                        );
                    }
                    LayerRole::Hole => {
                        draw_layer(canvas, drawing, layer, colour, 0.0, extra, BlendMode::DstOut, &layer_fx)
                    }
                    LayerRole::Secondary => {}
                }
            }
            if primary_needs_layer {
                canvas.restore();
            }
        }
    }
    canvas.restore_to_count(count);
}

/// Draws one layer, widened by `grow` on every side (a front's gap), in the drawing's own px.
#[allow(clippy::too_many_arguments)]
fn draw_layer(
    canvas: &Canvas,
    drawing: &IconDrawing,
    layer: &IconLayer,
    colour: Color4f,
    grow: f32,
    extra: f32,
    blend: BlendMode,
    fx: &LayerFx,
) {
    if fx.alpha <= 0.0 || (layer.line && fx.drawn <= 0.0) {
        return;
    }
    let mut paint = Paint::new(colour, None);
    paint.set_anti_alias(true);
    if blend == BlendMode::DstOut {
        paint.set_color(SkColor::BLACK);
        paint.set_alpha_f(fx.alpha);
    } else {
        paint.set_alpha_f(colour.a * fx.alpha);
    }
    paint.set_blend_mode(blend);
    paint.set_stroke_cap(PaintCap::Round);
    paint.set_stroke_join(PaintJoin::Round);
    if layer.line {
        paint.set_style(PaintStyle::Stroke);
        paint.set_stroke_width(layer.weight + extra + 2.0 * grow);
        if fx.drawn < 1.0
            && let Some(effect) = PathEffect::trim(0.0, fx.drawn.clamp(0.0, 1.0), None)
        {
            paint.set_path_effect(effect);
        }
    } else if grow > 0.0 {
        paint.set_style(PaintStyle::StrokeAndFill);
        paint.set_stroke_width(2.0 * grow);
    } else {
        paint.set_style(PaintStyle::Fill);
    }
    let moved = fx.scale != 1.0 || fx.offset != (0.0, 0.0) || fx.rotate != 0.0 || fx.stretch != 1.0;
    if moved {
        let centre = drawing.grid / 2.0;
        canvas.save();
        canvas.translate((centre + fx.offset.0 * drawing.grid, centre + fx.offset.1 * drawing.grid));
        if fx.rotate != 0.0 {
            canvas.rotate(fx.rotate, None);
        }
        canvas.scale((fx.scale, fx.scale * fx.stretch));
        canvas.translate((-centre, -centre));
    }
    canvas.draw_path(&layer.path, &paint);
    if moved {
        canvas.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_file_parses_at_every_size() {
        for (set, table) in [("ui", ICON_TABLE), ("spaces", SPACE_ICON_TABLE)] {
            for entry in table {
                for (index, file) in entry.files.iter().enumerate() {
                    let drawing =
                        parse(file).unwrap_or_else(|| panic!("{set}/{} at size {index} does not parse", entry.name));
                    assert_eq!(drawing.grid, [12.0, 16.0, 20.0, 32.0][index], "{}", entry.name);
                    for layer in &drawing.layers {
                        if layer.line {
                            assert!(layer.weight > 0.0, "{}: a line without a weight", entry.name);
                        }
                        assert!(
                            !(layer.line && layer.role == LayerRole::Secondary),
                            "{}: a secondary layer must be an area",
                            entry.name
                        );
                    }
                    if entry.duotone {
                        assert!(
                            drawing.has_secondary(),
                            "{} is duotone but has no secondary layer",
                            entry.name
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn aliases_are_synonyms_of_existing_meanings() {
        for (alias, target) in ICON_ALIASES {
            assert!(
                ICON_TABLE.iter().any(|entry| entry.name == *target),
                "{alias} -> {target}"
            );
            assert!(
                ICON_TABLE.iter().all(|entry| entry.name != *alias),
                "{alias} is a meaning of its own"
            );
        }
        for (old, new) in SPACE_ICON_ALIASES {
            assert!(
                SPACE_ICON_TABLE.iter().any(|entry| entry.name == *new),
                "{old} -> {new}"
            );
        }
    }

    #[test]
    fn names_resolve() {
        assert_eq!(icon_entry("back").map(|entry| entry.name), Some("back"));
        assert_eq!(icon_entry("trash").map(|entry| entry.name), Some("delete"));
        assert_eq!(icon_entry("back.svg").map(|entry| entry.name), Some("back"));
        assert!(icon_entry("definitely-not-an-icon").is_none());
        assert_eq!(
            space_icon_entry("selectable/rocket").map(|entry| entry.name),
            Some("rocket")
        );
        assert_eq!(space_icon_entry("media-play").map(|entry| entry.name), Some("film"));
    }

    #[test]
    fn the_scale_has_only_its_sizes() {
        assert_eq!(IconSize::Small.px(), 12.0);
        assert_eq!(IconSize::Regular.px(), 16.0);
        assert_eq!(IconSize::Large.px(), 20.0);
        assert_eq!(IconSize::display(24).px(), 32.0);
        assert_eq!(IconSize::display(48).px(), 48.0);
        assert_eq!(IconSize::Regular.stroke(true), 1.75);
    }
}
