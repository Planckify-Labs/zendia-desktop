/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! glisse's `TabBar` (internal/segments.tsx, styles.css "Tab bar"): a row of tabs on glass, as iOS 26's tab bar. The
//! selection springs between them, follows a drag, and lifts into a lens while held.
//!
//! On top of glisse, the gesture's physics (LiquidGlassMotion.md): the lens stretches with its speed and squashes once
//! as it stops; past the first or last tab it rubber-bands; let go, it picks the tab a flick was heading for and
//! carries the pointer's speed into its spring, bouncing back if it was pulled past an end.
//!
//! The bar is drawn as glisse's DOM paints it, layer over layer:
//!
//! 1. its glass, a field's (tinted, saturated, lit along its top and bottom), bending the picture behind it, with a
//!    glow that comes up while the lens is lifted;
//! 2. the labels, in the page's colour, cut away under a lifted lens;
//! 3. the selection's well, with the labels again in the selected colour inside it;
//! 4. while the lens is lifted, a copy of the labels in the selected colour, seen only through the lens and bent at
//!    its rim with each colour apart (the ink lens of `filters.rs`);
//! 5. the lens itself: a faint fill, its rim's light, and a glow under the press.
//!
//! On a light page the lens drops under the labels as it lifts and bends the bar's glass and the page behind it, and
//! the grey selection over the label at rest fades out first (`--lg-rest`, `--lg-under`).

use freya::prelude::*;
use skia_safe::canvas::SaveLayerRec;
use skia_safe::textlayout::{FontCollection, TextAlign};
use skia_safe::{BlendMode, Canvas, Color4f, Paint, PaintStyle, Path, RRect, Rect as SkRect};

use super::adapt::{Probe, use_adaptation};
use super::appearance::use_glass_appearance;
use super::filters::{self, FitInput, LensOver, Placed};
use super::geometry::Shape;
use super::glass::{GlassMaterial, Visual, density, paint_glass};
use super::maps::{TAB_LENS, selection_maps};
use super::motion::{DECELERATION_FAST, SpringSpec, VelocityTracker, project, rubber_clamp, tokens as feel};
use super::picture::{GlassBackdrop, try_use_glass_backdrop};
use super::skia::snap;
use super::skia::{BoxShadow, cached_image, draw_stretched, image_from_rgba, paint_box_shadow, radial};
use super::spring::{EASE, use_spring_spec, use_transition};
use super::text::{TextLook, paint_cap_centred_text, paint_css_text};
use super::tokens::{GlassTokens, Rgba, TRANSPARENT, rgba, use_glass_tokens};
use crate::ui::kit::icon_set::{GLASS_EXTRA_WEIGHT, IconSize, IconStyle, drawing, icon_entry, paint_icon};

/// A tab: its value, its label, and its icon: a meaning from Zendia's icon set (`IconGuide.md`).
#[derive(Clone, Debug, PartialEq)]
pub struct TabItem {
    pub value: String,
    pub label: String,
    pub icon: Option<String>,
}

impl TabItem {
    pub fn new(value: &str, label: &str, icon: &str) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: Some(icon.into()),
        }
    }

    pub fn text(value: &str, label: &str) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
        }
    }
}

/// The bar's measures (styles.css `.lg-tab-bar`, and `[data-icons]` for tabs with icons).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub tab_width: f32,
    pub tab_height: f32,
    pub inset: f32,
    pub thumb_inset: f32,
    pub grow_x: f32,
    pub grow_y: f32,
    pub font_size: f32,
    pub font_weight: i32,
    pub icons: bool,
}

impl Metrics {
    pub const TEXT: Metrics = Metrics {
        tab_width: 84.0,
        tab_height: 32.0,
        inset: 4.0,
        thumb_inset: 0.0,
        grow_x: 27.0,
        grow_y: 20.0,
        font_size: 14.0,
        font_weight: 400,
        icons: false,
    };

    pub const ICONS: Metrics = Metrics {
        tab_width: 72.0,
        tab_height: 52.0,
        inset: 4.0,
        thumb_inset: 0.0,
        grow_x: 24.0,
        grow_y: 16.0,
        font_size: 10.0,
        font_weight: 500,
        icons: true,
    };

    fn lens_width(&self) -> f32 {
        self.tab_width - 2.0 * self.thumb_inset
    }

    fn lens_height(&self) -> f32 {
        self.tab_height - 2.0 * self.thumb_inset
    }
}

// How far the lens lifts before it drops under the labels on a light page.
const UNDER: f32 = 0.5;
/// Room around the bar for the grown lens, its shadows and the glow, and the lens pulled past an end.
const ROOM: f32 = 40.0;

/// A press or drag on the bar.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Gesture {
    /// Where it began, logical px in the window.
    x: f32,
    /// The lens's position when it began.
    anchor: f32,
    moved: bool,
    /// The bar's left and top edges, in the window.
    left: f32,
    top: f32,
    /// The pointer's speed across the bar.
    tracker: VelocityTracker,
}

/// A tab bar of glass.
#[derive(Clone, PartialEq)]
pub struct GlassTabBar {
    items: Vec<TabItem>,
    value: Option<String>,
    on_change: Option<EventHandler<String>>,
    key: DiffKey,
}

impl KeyExt for GlassTabBar {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl GlassTabBar {
    pub fn new(items: Vec<TabItem>, value: Option<String>) -> Self {
        Self {
            items,
            value,
            on_change: None,
            key: DiffKey::None,
        }
    }

    pub fn on_change(mut self, handler: impl Into<EventHandler<String>>) -> Self {
        self.on_change = Some(handler.into());
        self
    }
}

/// What a frame of the bar is drawn from.
#[derive(Clone)]
struct Frame {
    items: Vec<TabItem>,
    metrics: Metrics,
    tokens: GlassTokens,
    active: i32,
    x: f32,
    /// How far the lens has stretched along its travel with its speed (below 0 while it squashes).
    stretch: f32,
    lift: f32,
    lifted: bool,
    pressed: bool,
    /// The glow over the bar while lifted (`.lg-tab-bar-glass::before`), and where across the bar it is.
    glow: f32,
    glow_x: f32,
    /// The press's light on the lens (`.lg-tab-lens[data-pressed]::after`), and where across the lens it is.
    press: f32,
    press_x: f32,
    /// The well's colour, as its transition has it now.
    well: Rgba,
    /// The lens's fill, as its transition has it now.
    lens: Rgba,
    /// Whether the selected tab shows its keyboard focus ring.
    ring: bool,
    /// How far each tab has brightened under the pointer, 0 to 1.
    hover: Vec<f32>,
    backdrop: Option<GlassBackdrop>,
    /// The bar's glass, with the person's settings and what's behind it applied.
    material: GlassMaterial,
    /// Reads what's behind the bar.
    probe: Option<Probe>,
    /// The darkened edge's opacity.
    edge: f32,
    /// How strong the bar's drop shadow is against its own.
    shadow: f32,
}

impl Component for GlassTabBar {
    fn render(&self) -> impl IntoElement {
        let given = use_glass_tokens();
        let appearance = use_glass_appearance();
        // A tab bar is small glass: it flips light and dark with what's behind it.
        let (probe, adaptation) = use_adaptation(true, true, given.scheme, &appearance);
        let mut tokens = adaptation.tokens(&given);
        if appearance.increase_contrast {
            tokens = tokens.contrasted();
        }
        let material = GlassMaterial::field(&tokens)
            .with_appearance(&appearance, &tokens, super::glass::GlassVariant::Default, false)
            .adapted(&adaptation);
        // With Reduce Motion the selection slides without lifting into a lens or overshooting.
        let motion = !appearance.reduce_motion;
        let backdrop = try_use_glass_backdrop();
        let a11y = use_a11y();
        let focus = use_focus(a11y);
        let ring = *focus.read() == Focus::Keyboard;
        let metrics = if self.items.iter().any(|item| item.icon.is_some()) {
            Metrics::ICONS
        } else {
            Metrics::TEXT
        };
        let slot = metrics.tab_width;
        let count = self.items.len().max(1);
        let selected = self
            .value
            .as_ref()
            .and_then(|value| self.items.iter().position(|item| &item.value == value))
            .map(|index| index as i32)
            .unwrap_or(-1);

        // The springs are glisse's (segments.tsx `REST` and `DRAG`), named in motion.rs.
        let mut x = use_spring_spec(selected.max(0) as f32 * slot, feel::SELECT);
        let mut lift = use_spring_spec(0.0, feel::SELECT_LIFT);
        // The lens's gel stretches with its speed; with Reduce Motion it keeps its shape.
        x.jelly(motion.then_some(feel::JELLY), 1.0);
        let mut gesture = use_state(|| None::<Gesture>);
        let mut shown = use_state(|| selected >= 0);
        let mut active = use_state(|| selected);
        let mut glow = use_transition(0.0);
        let mut press_light = use_transition(0.0);
        let mut glow_x = use_state(|| 0.2f32);
        let mut press_x = use_state(|| 0.5f32);
        let mut well = use_transition(1.0);
        let mut lens_fill = use_transition(0.0);
        // Each tab's colour under the pointer, for the first eight tabs (`transition: color 200ms ease`).
        let mut hovers = [
            use_transition(0.0),
            use_transition(0.0),
            use_transition(0.0),
            use_transition(0.0),
            use_transition(0.0),
            use_transition(0.0),
            use_transition(0.0),
            use_transition(0.0),
        ];

        // A new selection from outside: the lens settles on it.
        if *active.peek() != selected {
            active.set(selected);
            if gesture.peek().is_none() && selected >= 0 {
                let instant = !*shown.peek();
                x.spec(feel::SELECT.motion(!motion));
                lift.spec(feel::SELECT_LIFT);
                x.set(selected as f32 * slot, instant, None);
                lift.set(0.0, instant, None);
                shown.set(true);
            }
        }

        let lifted = gesture.read().is_some();
        let frame = Frame {
            items: self.items.clone(),
            metrics,
            tokens,
            active: selected,
            x: x.value(),
            stretch: x.stretch(),
            lift: lift.value(),
            lifted,
            pressed: lifted,
            glow: glow.value(),
            glow_x: *glow_x.read(),
            press: press_light.value(),
            press_x: *press_x.read(),
            well: tokens.tab_well.fade(well.value()),
            lens: tokens.lens.fade(lens_fill.value()),
            ring,
            hover: hovers.iter().map(|fade| fade.value()).collect(),
            backdrop,
            material,
            probe: adaptation.active.then_some(probe),
            edge: if appearance.increase_contrast || !adaptation.active {
                0.0
            } else {
                (0.05 + 0.15 * adaptation.light) * if appearance.window_focused { 1.0 } else { 0.6 }
            },
            shadow: if adaptation.active {
                (1.0 + 1.6 * adaptation.busy) * if appearance.window_focused { 1.0 } else { 0.45 }
            } else {
                1.0
            },
        };
        let width = count as f32 * slot + 2.0 * metrics.inset;
        let height = metrics.tab_height + 2.0 * metrics.inset;

        let callback = RenderCallback::new(move |ctx| {
            let scale_factor = ctx.scale_factor;
            if let RenderTarget::Background {
                canvas,
                font_collection,
            } = &mut ctx.target
            {
                let count = canvas.save();
                canvas.translate((ROOM, ROOM));
                snap(canvas);
                paint_bar(canvas, font_collection, scale_factor, &frame);
                canvas.restore_to_count(count);
            }
        });

        let items = self.items.clone();
        let on_change = self.on_change.clone();
        let inset = metrics.inset;
        let last = slot * (count as f32 - 1.0);

        // Heads the lens for `target`, lifted or not, on the drag's springs while there's a drag. With Reduce Motion
        // nothing overshoots.
        let mut move_to = move |target: f32, lifted: bool, instant: bool, dragging: bool| {
            let (slide, rise) = if dragging {
                (feel::TRACK, feel::TRACK_LIFT)
            } else {
                (feel::SELECT, feel::SELECT_LIFT)
            };
            x.spec(slide.motion(!motion));
            lift.spec(rise);
            x.set(target, instant, None);
            lift.set(if lifted && motion { 1.0 } else { 0.0 }, instant, None);
        };
        // Let go: the lens settles on `target` on `spring`, carrying the pointer's speed (px/s) into it. With Reduce
        // Motion nothing is thrown.
        let mut settle = move |target: f32, spring: SpringSpec, velocity: f32| {
            x.spec(spring.motion(!motion));
            lift.spec(feel::SELECT_LIFT);
            x.set(target, false, motion.then_some(velocity));
            lift.set(0.0, false, None);
        };

        let mut light = move |pointer_x: f32, left: f32, lens_x: f32| {
            let across = pointer_x - left;
            glow_x.set((across / width).clamp(0.0, 1.0));
            press_x.set(((across - inset - lens_x) / slot).clamp(0.0, 1.0));
        };

        let mut release = move || {
            gesture.set(None);
            glow.set(0.0, 0.16, EASE);
            press_light.set(0.0, 0.22, [0.42, 0.0, 0.58, 1.0]);
            well.set(1.0, 0.14, EASE);
            lens_fill.set(0.0, 0.14, EASE);
        };

        // The arrows move the selection, wrapping round; Home and End go to the ends.
        let key_items = self.items.clone();
        let key_change = self.on_change.clone();
        let on_key_down = move |event: Event<KeyboardEventData>| {
            let total = key_items.len();
            if total == 0 {
                return;
            }
            let current = (*active.peek()).max(0) as usize;
            let next = match &event.key {
                Key::Named(NamedKey::ArrowRight) => (current + 1) % total,
                Key::Named(NamedKey::ArrowLeft) => (current + total - 1) % total,
                Key::Named(NamedKey::Home) => 0,
                Key::Named(NamedKey::End) => total - 1,
                _ => return,
            };
            event.stop_propagation();
            if let Some(handler) = &key_change {
                handler.call(key_items[next].value.clone());
            }
        };

        rect()
            .a11y_id(a11y)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::TabList)
            .width(Size::px(width))
            .height(Size::px(height))
            .on_key_down(on_key_down)
            .on_pointer_move(move |event: Event<PointerEventData>| {
                let x = event.element_location().x as f32 - inset;
                let under = (x / slot).floor();
                for (index, fade) in hovers.iter_mut().enumerate() {
                    fade.set(if under == index as f32 { 1.0 } else { 0.0 }, 0.2, EASE);
                }
            })
            .on_pointer_out(move |_: Event<PointerEventData>| {
                for fade in hovers.iter_mut() {
                    fade.set(0.0, 0.2, EASE);
                }
            })
            .on_pointer_down(move |event: Event<PointerEventData>| {
                if gesture.peek().is_some() {
                    return;
                }
                a11y.request_focus();
                let local = event.element_location();
                let global = event.global_location();
                let index = ((local.x as f32 - inset) / slot).floor();
                if index < 0.0 || index >= count as f32 {
                    return;
                }
                let anchor = index * slot;
                let left = global.x as f32 - local.x as f32;
                let top = global.y as f32 - local.y as f32;
                let mut tracker = VelocityTracker::default();
                tracker.add(global.x as f32, global.y as f32);
                gesture.set(Some(Gesture {
                    x: global.x as f32,
                    anchor,
                    moved: false,
                    left,
                    top,
                    tracker,
                }));
                glow.set(1.0, 0.12, EASE);
                press_light.set(1.0, 0.0, EASE);
                well.set(0.0, 0.1, EASE);
                lens_fill.set(1.0, 0.1, EASE);
                light(global.x as f32, left, anchor);
                let instant = !*shown.peek();
                move_to(anchor, true, instant, true);
                shown.set(true);
            })
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let Some(mut now) = *gesture.peek() else {
                    return;
                };
                let global = event.global_location();
                let pointer = global.x as f32;
                now.tracker.add(pointer, global.y as f32);
                if !now.moved && (pointer - now.x).abs() > feel::DRAG_SLOP {
                    now.moved = true;
                }
                gesture.set(Some(now));
                // Past the first or last tab it gives less and less: a rubber band, against half a tab.
                let position = if motion {
                    rubber_clamp(now.anchor + (pointer - now.x), 0.0, last, slot / 2.0)
                } else {
                    (now.anchor + (pointer - now.x)).clamp(0.0, last)
                };
                if now.moved {
                    move_to(position, true, false, true);
                }
                light(pointer, now.left, x.peek().value);
            })
            .on_global_pointer_up(move |event: Event<PointerEventData>| {
                let Some(now) = *gesture.peek() else {
                    return;
                };
                let global = event.global_location();
                let pulled = now.anchor + (global.x as f32 - now.x);
                let position = pulled.clamp(0.0, last);
                // A flick picks the tab it was heading for: where it would come to rest, slowing as a small control
                // does. Only a drag throws; a press without one picks the tab under it.
                let mut tracker = now.tracker;
                let thrown = tracker.release(global.x as f32, global.y as f32).0;
                let velocity = if now.moved { thrown } else { 0.0 };
                let heading = if motion {
                    (position + project(velocity, DECELERATION_FAST)).clamp(0.0, last)
                } else {
                    position
                };
                let index = (heading / slot).round() as usize;
                release();
                let near = (global.y as f32) >= now.top - 24.0 && (global.y as f32) <= now.top + height + 24.0;
                // Let go over the bar, or after a drag, it picks the tab under the lens.
                let picked = (now.moved || near)
                    .then_some(index)
                    .filter(|index| *index < items.len());
                let target = match (picked, &on_change) {
                    (Some(index), Some(handler)) => {
                        handler.call(items[index].value.clone());
                        index as f32 * slot
                    }
                    _ => (*active.peek()).max(0) as f32 * slot,
                };
                // Pulled past an end, it springs back with a bounce: there's nothing further.
                let spring = if now.moved && (pulled < 0.0 || pulled > last) {
                    feel::REBOUND
                } else {
                    feel::SELECT
                };
                settle(target, spring, velocity);
            })
            .child(
                rect()
                    .position(Position::new_absolute().left(-ROOM).top(-ROOM))
                    // The room around it is drawn on, never pressed (`pointer-events: none`).
                    .interactive(false)
                    .width(Size::px(width + 2.0 * ROOM))
                    .height(Size::px(height + 2.0 * ROOM))
                    .background(Fill::Callback(callback)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Draws the tabs' contents, each in its slot from `(left, top)`: an icon over a small label, or a label alone.
fn paint_contents(
    canvas: &Canvas,
    fonts: &FontCollection,
    items: &[TabItem],
    metrics: &Metrics,
    left: f32,
    top: f32,
    colour: impl Fn(usize) -> Rgba,
) {
    let line = metrics.font_size * 1.65;
    for (index, item) in items.iter().enumerate() {
        let colour = colour(index);
        if colour.a <= 0.0 {
            continue;
        }
        let slot_left = left + index as f32 * metrics.tab_width;
        // A column of the icon, 1px, and the label's line, centred in the tab.
        let column = if item.icon.is_some() && metrics.icons {
            26.0 + 1.0 + line
        } else {
            line
        };
        let mut y = top + (metrics.tab_height - column) / 2.0;
        if let (Some(name), true) = (&item.icon, metrics.icons) {
            // The Large size on glass, a quarter px heavier, centred in glisse's 26px slot.
            let size = IconSize::Large;
            if let Some(found) = icon_entry(name).and_then(|entry| drawing(entry, size)) {
                let inset = (26.0 - size.px()) / 2.0;
                let count = canvas.save();
                canvas.translate((slot_left + (metrics.tab_width - 26.0) / 2.0 + inset, y + inset));
                snap(canvas);
                let [r, g, b, a] = colour.unit();
                let mut style = IconStyle::mono(Color4f::new(r, g, b, a));
                style.extra_weight = GLASS_EXTRA_WEIGHT;
                paint_icon(canvas, &found, size.px(), &style, None);
                canvas.restore_to_count(count);
            }
            y += 27.0;
        }
        let look = TextLook::new(metrics.font_size, metrics.font_weight, colour);
        if item.icon.is_some() && metrics.icons {
            paint_css_text(
                canvas,
                fonts,
                &item.label,
                &look,
                slot_left,
                y,
                metrics.tab_width,
                TextAlign::Center,
            );
        } else {
            // A label alone is centred by its capitals (`.lg-tab-text`).
            let centre = top + metrics.tab_height / 2.0;
            paint_cap_centred_text(
                canvas,
                fonts,
                &item.label,
                &look,
                slot_left,
                centre,
                metrics.tab_width,
                TextAlign::Center,
            );
        }
    }
}

/// The lens's box in the bar: its slot moved by `x`, grown by the lift about its middle, and stretched along its
/// travel by `stretch` and thinned across it, keeping its area as a liquid does.
fn lens_box(metrics: &Metrics, x: f32, lift: f32, stretch: f32) -> (SkRect, f32, f32) {
    let width = metrics.lens_width();
    let height = metrics.lens_height();
    let along = (1.0 + stretch).max(0.5);
    let sx = (1.0 + (metrics.grow_x / width) * lift) * along;
    let sy = (1.0 + (metrics.grow_y / height) * lift) / along;
    let centre_x = metrics.inset + metrics.thumb_inset + x + width / 2.0;
    let centre_y = metrics.inset + metrics.thumb_inset + height / 2.0;
    (
        SkRect::from_xywh(
            centre_x - width * sx / 2.0,
            centre_y - height * sy / 2.0,
            width * sx,
            height * sy,
        ),
        sx,
        sy,
    )
}

/// The lens's own shape, at rest: a capsule its slot's size.
fn lens_rrect(metrics: &Metrics) -> RRect {
    let radius = metrics.tab_height / 2.0 - metrics.thumb_inset;
    RRect::new_rect_xy(
        SkRect::from_wh(metrics.lens_width(), metrics.lens_height()),
        radius,
        radius,
    )
}

/// The lens's outline as it stands, in the bar's px.
fn lens_path(metrics: &Metrics, x: f32, sx: f32, sy: f32) -> Path {
    let width = metrics.lens_width();
    let height = metrics.lens_height();
    let mut matrix = skia_safe::Matrix::translate((
        metrics.inset + metrics.thumb_inset + x + width / 2.0,
        metrics.inset + metrics.thumb_inset + height / 2.0,
    ));
    matrix.pre_scale((sx, sy), None);
    matrix.pre_translate((-width / 2.0, -height / 2.0));
    Path::rrect(lens_rrect(metrics), None).make_transform(&matrix)
}

/// Sets the canvas to the lens's own px: its slot moved by `x`, scaled `sx` by `sy` about its middle.
fn enter_lens(canvas: &Canvas, metrics: &Metrics, x: f32, sx: f32, sy: f32) -> usize {
    let count = canvas.save();
    let width = metrics.lens_width();
    let height = metrics.lens_height();
    canvas.translate((
        metrics.inset + metrics.thumb_inset + x + width / 2.0,
        metrics.inset + metrics.thumb_inset + height / 2.0,
    ));
    canvas.scale((sx, sy));
    canvas.translate((-width / 2.0, -height / 2.0));
    count
}

fn paint_bar(canvas: &Canvas, fonts: &FontCollection, scale_factor: f64, frame: &Frame) {
    let metrics = &frame.metrics;
    let tokens = &frame.tokens;
    let count = frame.items.len().max(1);
    let width = count as f32 * metrics.tab_width + 2.0 * metrics.inset;
    let height = metrics.tab_height + 2.0 * metrics.inset;
    let lift = frame.lift;
    let amount = lift.clamp(0.0, 1.0);
    let lensing = lift > 0.01;
    let light_page = tokens.lens_shine < 0.0;
    let under = ((lift - UNDER) / (1.0 - UNDER)).clamp(0.0, 1.0);
    let rest = (1.0 - lift / UNDER).clamp(0.0, 1.0);
    let hidden = frame.active < 0 && !frame.lifted;
    let away = frame.active < 0 || (frame.x - frame.active as f32 * metrics.tab_width).abs() > 0.5;
    let selected_colour = if metrics.icons {
        tokens.tab_selected()
    } else {
        tokens.foreground
    };
    let (lens_rect, sx, sy) = lens_box(metrics, frame.x, lift, frame.stretch);
    let lens_shape = Shape::capsule(metrics.lens_width(), metrics.lens_height());

    // 1. The bar's glass: a field's, with its hairline and side shades outside it.
    let bar = RRect::new_rect_xy(SkRect::from_wh(width, height), height / 2.0, height / 2.0);
    if let Some(probe) = &frame.probe {
        probe.measure(canvas, Visual::of(canvas, width, height, scale_factor).device);
    }
    let drop = if frame.probe.is_some() {
        // Over text the shadow rises, as it does for all adaptive glass.
        rgba(0.0, 0.0, 0.0, 0.07 * frame.shadow)
    } else {
        tokens.drop
    };
    for shadow in [
        BoxShadow::new(0.0, 0.0, 0.0, 0.5, tokens.field_outline, false),
        BoxShadow::new(1.5, 0.0, 0.0, -0.5, tokens.field_shade, false),
        BoxShadow::new(-1.5, 0.0, 0.0, -0.5, tokens.field_shade, false),
        BoxShadow::new(0.0, 1.0, 3.0, 0.0, drop, false),
    ] {
        paint_box_shadow(canvas, &bar, &shadow);
    }
    // The darkened edge just outside it.
    if frame.edge > 0.0 {
        let mut line = Paint::default();
        line.set_anti_alias(true);
        line.set_style(PaintStyle::Stroke);
        line.set_stroke_width(1.0);
        line.set_color(rgba(0.0, 0.0, 0.0, frame.edge).sk());
        canvas.draw_rrect(super::skia::spread_rrect(&bar, 0.5), &line);
    }
    {
        let count = canvas.save();
        canvas.clip_rrect(bar, skia_safe::ClipOp::Intersect, true);
        let material = frame.material;
        let shape = Shape::capsule(width, height);
        paint_glass(canvas, scale_factor, &shape, &material, frame.backdrop.as_ref(), &[]);
        // The glow under a lifted lens: a wide circle about the pointer.
        if frame.glow > 0.0 {
            let colours = [
                skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.09),
                skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.045),
                skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.0),
            ];
            if let Some(shader) = radial((frame.glow_x * width, height / 2.0), 260.0, &colours, &[0.0, 0.6, 1.0]) {
                let mut paint = Paint::default();
                paint.set_shader(shader);
                paint.set_alpha_f(frame.glow);
                canvas.draw_rect(SkRect::from_wh(width, height), &paint);
            }
        }
        canvas.restore_to_count(count);
    }

    // On a light page, the lens lies under the labels once it's lifted past halfway.
    let lens_under_labels = light_page && lift > UNDER;
    if lens_under_labels {
        paint_lens(
            canvas,
            scale_factor,
            frame,
            sx,
            sy,
            &lens_shape,
            under,
            rest,
            light_page,
        );
    }

    // 2. The labels, cut away under a lifted lens, which shows its own copy of them.
    let maps = lensing.then(|| lens_fit(&lens_shape, tokens, scale_factor)).flatten();
    {
        let count = canvas.save_layer(&SaveLayerRec::default());
        paint_contents(
            canvas,
            fonts,
            &frame.items,
            metrics,
            metrics.inset,
            metrics.inset,
            |index| {
                if index as i32 == frame.active && !away && !hidden {
                    TRANSPARENT
                } else if metrics.icons {
                    tokens.foreground
                } else {
                    // `.lg-tab` is muted, and the page's colour under the pointer, over 200ms.
                    let hover = frame.hover.get(index).copied().unwrap_or(0.0);
                    tokens.foreground.mix(hover, tokens.muted)
                }
            },
        );
        if let Some(fit) = &maps {
            let mut cut = Paint::default();
            cut.set_blend_mode(BlendMode::DstOut);
            draw_stretched_with(canvas, &fit.maps.shape, lens_rect, &cut);
        }
        canvas.restore_to_count(count);
    }

    // The focused tab's ring (`.lg-tab:focus-visible`: 2px, 2px inside its edge).
    if frame.ring && frame.active >= 0 {
        let mut outline = Paint::default();
        outline.set_anti_alias(true);
        outline.set_style(PaintStyle::Stroke);
        outline.set_stroke_width(2.0);
        outline.set_color(tokens.ring.sk());
        let slot = SkRect::from_xywh(
            metrics.inset + frame.active as f32 * metrics.tab_width,
            metrics.inset,
            metrics.tab_width,
            metrics.tab_height,
        )
        .with_inset((1.0, 1.0));
        let radius = metrics.tab_height / 2.0 - 1.0;
        canvas.draw_rrect(RRect::new_rect_xy(slot, radius, radius), &outline);
    }

    // 3. The selection's well, with the labels again inside it in the selected colour.
    if !hidden {
        let count = enter_lens(canvas, metrics, frame.x, sx, sy);
        canvas.clip_rrect(lens_rrect(metrics), skia_safe::ClipOp::Intersect, true);
        let mut well = Paint::default();
        well.set_anti_alias(true);
        well.set_color(frame.well.sk());
        canvas.draw_rect(SkRect::from_wh(metrics.lens_width(), metrics.lens_height()), &well);
        canvas.restore_to_count(count);
        if !lensing {
            let count = canvas.save();
            canvas.clip_path(&lens_path(metrics, frame.x, sx, sy), skia_safe::ClipOp::Intersect, true);
            paint_contents(
                canvas,
                fonts,
                &frame.items,
                metrics,
                metrics.inset,
                metrics.inset,
                |_| selected_colour,
            );
            canvas.restore_to_count(count);
        }
    }

    // 4. Through the lens, the labels in the selected colour, bent at its rim.
    if let (Some(fit), true) = (&maps, lensing) {
        // The copy's box: the labels with room around them for the whole grown lens (`.lg-tab-labels`).
        let room_x = metrics.grow_x / 2.0 + 4.0;
        let room_y = metrics.grow_y / 2.0 + 4.0;
        let origin = (metrics.inset - room_x, metrics.inset - room_y);
        let across = count as f32 * metrics.tab_width + 2.0 * room_x;
        let down = metrics.tab_height + 2.0 * room_y;
        let reach = fit.reach * ((lens_rect.width().min(lens_rect.height())) / fit.width.min(fit.height)) * amount;
        let placed = Placed {
            x: lens_rect.left - origin.0,
            y: lens_rect.top - origin.1,
            width: lens_rect.width(),
            height: lens_rect.height(),
            reach,
            dispersion: fit.dispersion,
            blur: fit.blur * amount,
            light: amount,
        };
        if let Some(filter) = filters::build(&[LensOver { fit, placed }], across, down, true) {
            let count = canvas.save();
            canvas.translate(origin);
            let mut paint = Paint::default();
            paint.set_image_filter(filter);
            let bounds = SkRect::from_wh(across, down);
            canvas.save_layer(&SaveLayerRec::default().bounds(&bounds).paint(&paint));
            paint_contents(canvas, fonts, &frame.items, metrics, room_x, room_y, |_| {
                selected_colour
            });
            canvas.restore_to_count(count);
        }
    }

    // 5. The lens over it all (on a dark page, or a light one before it drops under).
    if !lens_under_labels && !hidden {
        paint_lens(
            canvas,
            scale_factor,
            frame,
            sx,
            sy,
            &lens_shape,
            under,
            rest,
            light_page,
        );
    }
}

/// The ink lens's maps for the lens's shape.
fn lens_fit(shape: &Shape, tokens: &GlassTokens, scale_factor: f64) -> Option<filters::Fit> {
    filters::fit(
        shape,
        &TAB_LENS,
        &FitInput {
            page_shine: tokens.lens_shine,
            strength: None,
            dispersion: None,
            bends: true,
            density: density(scale_factor),
        },
    )
}

fn draw_stretched_with(canvas: &Canvas, image: &skia_safe::Image, rect: SkRect, paint: &Paint) {
    let sampling = skia_safe::SamplingOptions::new(skia_safe::FilterMode::Linear, skia_safe::MipmapMode::None);
    canvas.draw_image_rect_with_sampling_options(image, None, rect, sampling, paint);
}

/// The lifted selection's rims (refraction.ts `selectionLens`): its light, and the brighter one for a light page.
fn selection_rims(shape: &Shape, scale_factor: f64) -> Option<(skia_safe::Image, skia_safe::Image)> {
    let density = scale_factor.clamp(1.0, 2.0);
    let key = format!("selection|{}|{}", shape.key(), density);
    let drawn = std::cell::OnceCell::new();
    let draw = || selection_maps(shape, density);
    let shine = cached_image(&format!("{key}|shine"), || {
        image_from_rgba(&drawn.get_or_init(draw).shine)
    })?;
    let bright = cached_image(&format!("{key}|bright"), || {
        image_from_rgba(&drawn.get_or_init(draw).bright)
    })?;
    Some((shine, bright))
}

#[allow(clippy::too_many_arguments)]
fn paint_lens(
    canvas: &Canvas,
    scale_factor: f64,
    frame: &Frame,
    sx: f32,
    sy: f32,
    shape: &Shape,
    under: f32,
    rest: f32,
    light_page: bool,
) {
    let metrics = &frame.metrics;
    let tokens = &frame.tokens;
    let amount = frame.lift.clamp(0.0, 1.0);
    let own = lens_rrect(metrics);

    // Its shadow, iOS's, kept to its size against its own stretch.
    let drop = tokens.lens_drop.fade(amount);
    if drop.a > 0.0 {
        let count = enter_lens(canvas, metrics, frame.x, sx, sy);
        paint_box_shadow(
            canvas,
            &own,
            &BoxShadow::new(0.0, 7.0 / sy, 11.0 / sy, 0.0, drop, false),
        );
        canvas.restore_to_count(count);
    }

    // On a light page, once under the labels, it bends what's behind it: the bar's glass and the page.
    if light_page && under > 0.0 {
        let count = enter_lens(canvas, metrics, frame.x, sx, sy);
        canvas.clip_rrect(own, skia_safe::ClipOp::Intersect, true);
        let visual = Visual::of(canvas, metrics.lens_width(), metrics.lens_height(), scale_factor);
        let drawn = visual.size();
        let restore = visual.enter(canvas);
        if let Some(fit) = lens_fit(shape, tokens, scale_factor) {
            // In twentieths, as glisse rebuilds the backdrop's filter.
            let step = (under * 20.0).round() / 20.0;
            let placed = Placed {
                x: 0.0,
                y: 0.0,
                width: drawn.0,
                height: drawn.1,
                reach: fit.reach * step,
                dispersion: fit.dispersion,
                blur: fit.blur * step,
                light: 1.0,
            };
            let unlit = filters::Fit {
                shine: 0.0,
                ink: None,
                ..fit.clone()
            };
            if let Some(filter) = filters::build(&[LensOver { fit: &unlit, placed }], drawn.0, drawn.1, false) {
                let bounds = SkRect::from_wh(drawn.0, drawn.1);
                canvas.save_layer(&SaveLayerRec::default().bounds(&bounds).backdrop(&filter));
                canvas.restore();
            }
        }
        canvas.restore_to_count(restore);
        canvas.restore_to_count(count);
    }

    let count = enter_lens(canvas, metrics, frame.x, sx, sy);
    canvas.clip_rrect(own, skia_safe::ClipOp::Intersect, true);
    let full = SkRect::from_wh(metrics.lens_width(), metrics.lens_height());
    // Its fill: faint, in while it's lifted; on a light page only once it's under.
    let fill = if light_page {
        tokens.lens.fade(under)
    } else {
        frame.lens
    };
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_color(fill.sk());
    canvas.draw_rect(full, &paint);
    // The selection's grey over the label at rest (a light page's), fading as the lens lifts.
    let selection = if light_page {
        tokens.tab_selection.fade(rest)
    } else {
        tokens.tab_selection.fade(if frame.lifted { 0.0 } else { 1.0 })
    };
    paint.set_color(selection.sk());
    canvas.draw_rect(full, &paint);
    canvas.restore_to_count(count);

    // Its rim's light, coming and going with the lift (`.lg-tab-rim`, `opacity: var(--lg-lift)`).
    if let Some((shine, bright)) = selection_rims(shape, scale_factor) {
        let image = if light_page { bright } else { shine };
        let count = enter_lens(canvas, metrics, frame.x, sx, sy);
        canvas.clip_rrect(own, skia_safe::ClipOp::Intersect, true);
        draw_stretched(canvas, &image, full, amount);
        canvas.restore_to_count(count);
    }

    // The press's light (`.lg-tab-lens[data-pressed]::after` at a fifth).
    if frame.press > 0.0 {
        let count = enter_lens(canvas, metrics, frame.x, sx, sy);
        canvas.clip_rrect(own, skia_safe::ClipOp::Intersect, true);
        let colours = [
            skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.035),
            skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.025),
            skia_safe::Color4f::new(1.0, 1.0, 1.0, 0.0),
        ];
        if let Some(shader) = radial(
            (frame.press_x * metrics.lens_width(), metrics.lens_height() / 2.0),
            240.0,
            &colours,
            &[0.0, 0.5, 1.0],
        ) {
            let mut paint = Paint::default();
            paint.set_shader(shader);
            paint.set_alpha_f(0.2 * frame.press);
            canvas.draw_rect(full, &paint);
        }
        canvas.restore_to_count(count);
    }
}
