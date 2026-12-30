/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Control tiles: a panel laid out as Control Center lays out its own, in Zendia's glass
//! (`LiquidGlassEverywhere.md`, "Control tiles").
//!
//! - [`Tile`]: a rounded plate that groups one thing. On glass it is a fill, never glass on glass.
//! - [`IconDisc`]: an icon in a circle. Its circle fills with Zendia's green while what it stands for is on, and its
//!   icon plays its motion once as it comes on.
//! - [`ControlTile`]: a disc, a name and the value it has now. Pressing it switches it, or opens what it holds.
//! - [`Segmented`]: one of a few, with a lens that glides to the choice.
//! - [`CapsuleButton`] and [`RoundAction`]: a panel's actions.
//!
//! Green says "on" or "chosen" and nothing else. A panel's main action is the solid inverted pill.

use crate::ui::kit::animated_icon::{AnimatedIcon, IconAnimation, IconEvent};
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::icon_set::IconSize;
use crate::ui::kit::icons::Icon;
use crate::ui::kit::interactive::{mix_color, use_interactive_feedback};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::selection_plate::SelectionPlate;
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::theme::ink::use_raw_theme;
use crate::ui::theme::{ResolvedTheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;

/// A tile's corner radius.
pub const TILE_RADIUS: f32 = 20.0;
/// The gap between tiles.
pub const TILE_GAP: f32 = 8.0;
/// A [`ControlTile`]'s height, lying down.
pub const CONTROL_TILE_HEIGHT: f32 = 54.0;
/// A [`ControlTile`]'s height, standing up.
pub const STACKED_TILE_HEIGHT: f32 = 96.0;
/// The ink of small words that explain something: between text and muted text, as they are read, not glanced at.
pub fn detail_color(theme: &ResolvedTheme) -> Color {
    mix_color(theme.color(ThemeRole::TextMuted), theme.color(ThemeRole::Text), 0.3)
}

/// A [`ControlTile`]'s height with a [`ControlTile::detail`].
pub const DETAIL_TILE_HEIGHT: f32 = 78.0;

/// Zendia's colours as fills (`fill_roles`): full strength in both schemes, with the ink that reads on them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vivid {
    /// On, chosen, moving.
    pub on: Rgba,
    /// Waiting: paused, queued, trying again.
    pub busy: Rgba,
    pub danger: Rgba,
    /// What is drawn on any of them.
    pub ink: Rgba,
    /// `on` and `busy` deep enough to draw an icon with on white.
    pub on_deep: Rgba,
    pub busy_deep: Rgba,
}

/// [`Vivid`] for this theme. Read from the theme as the person set it: inside glass the accent role is the glass's ink.
pub fn use_vivid() -> Vivid {
    let raw = use_raw_theme();
    let side = use_theme().scheme;
    let (light, dark) = if raw.scheme.is_dark() {
        (raw.other_scheme, raw.colors)
    } else {
        (raw.colors, raw.other_scheme)
    };
    let fill = |dark: Rgba, light: Rgba| if side.is_dark() { dark } else { dark.mix(light, 0.15) };
    Vivid {
        on: fill(dark.accent, light.accent),
        busy: fill(dark.warning, light.warning),
        danger: fill(dark.danger, light.danger),
        ink: Rgba::rgb(20, 26, 14),
        on_deep: light.accent,
        busy_deep: light.warning,
    }
}

/// The fill of a tile on glass, by how strongly it stands out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plate {
    /// At rest.
    Rest,
    /// Under the pointer.
    Hover,
    /// Held, or open.
    Open,
}

/// A tile's fill on glass that reads as `theme`'s side: light on dark glass, and on light glass a shade of its ink,
/// since white would be lost over a white page.
pub fn plate_color(theme: &ResolvedTheme, plate: Plate) -> Color {
    if theme.scheme.is_dark() {
        let alpha = match plate {
            Plate::Rest => 0.09,
            Plate::Hover => 0.14,
            Plate::Open => 0.20,
        };
        return Rgba::from_rgb_alpha(255, 255, 255, alpha).to_color();
    }
    let alpha = match plate {
        Plate::Rest => 0.055,
        Plate::Hover => 0.09,
        Plate::Open => 0.13,
    };
    theme.rgba(ThemeRole::Text).with_alpha(alpha).to_color()
}

/// The light along a tile's edge.
pub fn plate_edge(theme: &ResolvedTheme) -> Border {
    Border::new()
        .width(1.0)
        .alignment(BorderAlignment::Inner)
        .fill(Rgba::from_rgb_alpha(255, 255, 255, if theme.scheme.is_dark() { 0.10 } else { 0.45 }).to_color())
}

/// The lens over the chosen one of a few in a well.
pub fn lens_color(theme: &ResolvedTheme) -> Color {
    Rgba::from_rgb_alpha(255, 255, 255, if theme.scheme.is_dark() { 0.22 } else { 0.92 }).to_color()
}

/// The hollow a control sits in: a slider's track, a field, a disc that is off.
pub fn well_color(theme: &ResolvedTheme) -> Color {
    let alpha = if theme.scheme.is_dark() { 0.13 } else { 0.10 };
    theme.rgba(ThemeRole::Text).with_alpha(alpha).to_color()
}

/// A rounded plate that groups one thing (see the module's notes).
#[derive(Clone, PartialEq)]
pub struct Tile {
    radius: f32,
    padding: Gaps,
    spacing: f32,
    width: Size,
    height: Size,
    children: Vec<Element>,
    key: DiffKey,
}

impl Default for Tile {
    fn default() -> Self {
        Self::new()
    }
}

impl ChildrenExt for Tile {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KeyExt for Tile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Tile {
    pub fn new() -> Self {
        Self {
            radius: TILE_RADIUS,
            padding: Gaps::new_all(12.0),
            spacing: 8.0,
            width: Size::fill(),
            height: Size::auto(),
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    pub fn padding(mut self, padding: impl Into<Gaps>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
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
}

impl Component for Tile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        rect()
            .width(self.width.clone())
            .height(self.height.clone())
            .padding(self.padding)
            .spacing(self.spacing)
            .corner_radius(CornerRadius::new_all(self.radius))
            .background(plate_color(&theme, Plate::Rest))
            .border(plate_edge(&theme))
            .overflow(Overflow::Clip)
            .children(self.children.clone())
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// What an [`IconDisc`]'s circle says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiscTone {
    /// Off, or something that is never on.
    #[default]
    Off,
    On,
    Busy,
    Danger,
    /// The panel's main action: the solid inverted disc.
    Solid,
}

/// The motion an icon plays once as what it stands for comes on.
pub(crate) fn enable_event(icon: &str) -> IconEvent {
    match icon {
        "notifications" => IconEvent::Swing,
        "sound" | "trim" | "chapters" | "cover-art" | "skip-sponsors" | "activity-log" | "open-file" | "file-check"
        | "tint" | "blur" | "transparency" | "adaptive-glass" | "frame-rate" | "swipe" | "pinch" | "edge-hover"
        | "flash-toolbar" | "slide-sidebar" | "recent-tabs" | "new-tab-top" | "video-out" | "harmony" | "texture"
        | "background-tabs" | "pop-out" => IconEvent::Enable,
        _ => IconEvent::Bounce,
    }
}

/// An icon in a circle (see the module's notes).
#[derive(Clone, PartialEq)]
pub struct IconDisc {
    icon: String,
    size: f32,
    icon_size: IconSize,
    tone: DiscTone,
    active: bool,
    key: DiffKey,
}

impl KeyExt for IconDisc {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl IconDisc {
    pub fn new(icon: impl Into<String>) -> Self {
        Self {
            icon: icon.into(),
            size: 36.0,
            icon_size: IconSize::Large,
            tone: DiscTone::Off,
            active: false,
            key: DiffKey::None,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, icon_size: IconSize) -> Self {
        self.icon_size = icon_size;
        self
    }

    pub fn tone(mut self, tone: DiscTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn on(self, on: bool) -> Self {
        self.tone(if on { DiscTone::On } else { DiscTone::Off })
    }

    /// Whether what it stands for is happening now: its icon loops slowly while it is.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }
}

impl Component for IconDisc {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let lit = self.tone != DiscTone::Off;

        // The colour it fills with stays while it empties.
        let mut last_lit = use_state(|| self.tone);
        if lit && *last_lit.peek() != self.tone {
            last_lit.set(self.tone);
        }
        let mut filled = use_transition(if lit { 1.0 } else { 0.0 });
        let target = if lit { 1.0 } else { 0.0 };
        if filled.target() != target {
            filled.set(target, 0.18, EASE);
        }
        let mut was_on = use_state(|| self.tone == DiscTone::On);
        let mut comes_on = use_state(|| 0u64);
        let is_on = self.tone == DiscTone::On;
        if *was_on.peek() != is_on {
            was_on.set(is_on);
            if is_on {
                let next = comes_on.peek().wrapping_add(1);
                comes_on.set(next);
            }
        }

        let (fill, ink) = match if lit { self.tone } else { *last_lit.peek() } {
            DiscTone::Off | DiscTone::On => (vivid.on.to_color(), vivid.ink.to_color()),
            DiscTone::Busy => (vivid.busy.to_color(), vivid.ink.to_color()),
            DiscTone::Danger => (vivid.danger.to_color(), vivid.ink.to_color()),
            DiscTone::Solid => (theme.color(ThemeRole::Accent), theme.color(ThemeRole::TextOnAccent)),
        };
        let t = filled.value();
        let background = mix_color(well_color(&theme), fill, t);
        let colour = mix_color(theme.color(ThemeRole::Text), ink, t);
        let animation = if self.active {
            IconAnimation::Activity(true)
        } else {
            IconAnimation::Event {
                trigger: *comes_on.read(),
                event: enable_event(&self.icon),
            }
        };
        rect()
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .corner_radius(CornerRadius::new_all(self.size / 2.0))
            .background(background)
            .center()
            .child(
                AnimatedIcon::new(self.icon.clone())
                    .size(self.icon_size)
                    .color(colour)
                    .animation(animation),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A disc, a name and the value it has now (see the module's notes).
#[derive(Clone, PartialEq)]
pub struct ControlTile {
    icon: String,
    title: String,
    value: String,
    tone: DiscTone,
    active: bool,
    /// Pressing it opens something: it shows the `choose` mark, and stands out while `open`.
    opens: bool,
    open: bool,
    switch: bool,
    disabled: bool,
    stacked: bool,
    detail: Option<String>,
    picture: Option<Element>,
    width: Size,
    on_press: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for ControlTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ControlTile {
    pub fn new(icon: impl Into<String>, title: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            icon: icon.into(),
            title: title.into(),
            value: value.into(),
            tone: DiscTone::Off,
            active: false,
            opens: false,
            open: false,
            switch: false,
            disabled: false,
            stacked: false,
            detail: None,
            picture: None,
            width: Size::flex(1.0),
            on_press: None,
            key: DiffKey::None,
        }
    }

    /// A tile that switches something: its value reads "On" or "Off", and its disc lights up.
    pub fn switch(icon: impl Into<String>, title: impl Into<String>, on: bool) -> Self {
        let mut tile = Self::new(icon, title, if on { "On" } else { "Off" });
        tile.switch = true;
        tile.tone = if on { DiscTone::On } else { DiscTone::Off };
        tile
    }

    /// Replaces the value, such as why a switch can't be used.
    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = value.into();
        self
    }

    pub fn tone(mut self, tone: DiscTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Pressing it opens and closes something.
    pub fn opens(mut self, open: bool) -> Self {
        self.opens = true;
        self.open = open;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// A picture where the disc would be, such as an agent's logo.
    pub fn picture(mut self, picture: impl IntoElement) -> Self {
        self.picture = Some(picture.into_element());
        self
    }

    /// Two lines that say what it does, under its name; the value moves to the name's other end.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Standing up: the disc above, the words below.
    pub fn stacked(mut self) -> Self {
        self.stacked = true;
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn on_press(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_press = Some(handler.into());
        self
    }
}

impl Component for ControlTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled && self.on_press.is_some();
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let mut opened = use_transition(if self.open { 1.0 } else { 0.0 });
        let target = if self.open { 1.0 } else { 0.0 };
        if opened.target() != target {
            opened.set(target, 0.16, EASE);
        }

        let rest = mix_color(
            plate_color(&theme, Plate::Rest),
            plate_color(&theme, Plate::Open),
            opened.value(),
        );
        let background = feedback.background(
            rest,
            mix_color(plate_color(&theme, Plate::Hover), rest, opened.value()),
            plate_color(&theme, Plate::Open),
        );
        let border = focus_ring_border(enabled && focus() == Focus::Keyboard, &theme, plate_edge(&theme));
        let padding = if self.stacked {
            Gaps::new(10.0, 10.0, 10.0, 10.0)
        } else {
            Gaps::new(0.0, 12.0, 0.0, 9.0)
        };
        let name = |width: Size| {
            label()
                .width(width)
                .text(self.title.clone())
                .font_size(13.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis)
                .color(theme.color(ThemeRole::Text))
        };
        let quiet = |width: Size, text: String, size: f32, lines: usize, colour: Color| {
            label()
                .width(width)
                .text(text)
                .font_size(size)
                .max_lines(lines)
                .text_overflow(TextOverflow::Ellipsis)
                .color(colour)
        };
        let muted = theme.color(ThemeRole::TextMuted);
        let words = rect().width(if self.stacked { Size::fill() } else { Size::flex(1.0) });
        let words = match &self.detail {
            Some(detail) => words
                .spacing(3.0)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(name(Size::flex(1.0)))
                        .child(quiet(Size::auto(), self.value.clone(), 12.0, 1, detail_color(&theme))),
                )
                .child(quiet(Size::fill(), detail.clone(), 11.5, 2, detail_color(&theme))),
            None => words.spacing(1.0).child(name(Size::fill())).child(quiet(
                Size::fill(),
                self.value.clone(),
                12.0,
                1,
                muted,
            )),
        };
        let disc = self.picture.clone().unwrap_or_else(|| {
            IconDisc::new(self.icon.clone())
                .size(if self.stacked { 34.0 } else { 36.0 })
                .tone(self.tone)
                .active(self.active)
                .into_element()
        });
        let mark = self
            .opens
            .then(|| Icon::new("choose").size(IconSize::Small).role(ThemeRole::TextMuted));
        let mut content = rect().width(Size::fill()).height(Size::fill()).content(Content::Flex);
        content = if self.stacked {
            content
                .main_align(Alignment::SpaceBetween)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::SpaceBetween)
                        .child(disc)
                        .maybe_child(mark),
                )
                .child(words)
        } else {
            content
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(10.0)
                .child(disc)
                .child(words)
                .maybe_child(mark)
        };

        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(liquid.lift_in(Corners::Fixed(TILE_RADIUS), padding))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(if self.switch {
                    AccessibilityRole::Switch
                } else {
                    AccessibilityRole::Button
                })
                .a11y_alt(format!("{}: {}", self.title, self.value))
                .width(self.width.clone())
                .height(Size::px(if self.stacked {
                    STACKED_TILE_HEIGHT
                } else if self.detail.is_some() {
                    DETAIL_TILE_HEIGHT
                } else {
                    CONTROL_TILE_HEIGHT
                }))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(TILE_RADIUS))
                .background(background)
                .border(border)
                .opacity(if self.disabled { 0.5 } else { 1.0 })
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled && let Some(handler) = &on_press {
                        handler.call(());
                    }
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if enabled && is_activation(&e) {
                        e.stop_propagation();
                    }
                })
                .child(content),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Enter or Space, which Freya turns into a press: a control keeps them from what is around it.
fn is_activation(e: &Event<KeyboardEventData>) -> bool {
    e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ")
}

/// One segment of a [`Segmented`].
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub label: String,
    pub icon: Option<&'static str>,
    pub width: f32,
}

impl Segment {
    pub fn new(label: impl Into<String>, width: f32) -> Self {
        Self {
            label: label.into(),
            icon: None,
            width,
        }
    }

    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// One of a few (see the module's notes).
#[derive(Clone, PartialEq)]
pub struct Segmented {
    segments: Vec<Segment>,
    selected: usize,
    height: f32,
    on_select: EventHandler<usize>,
    key: DiffKey,
}

impl KeyExt for Segmented {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Segmented {
    pub fn new(segments: Vec<Segment>, selected: usize, on_select: impl Into<EventHandler<usize>>) -> Self {
        Self {
            segments,
            selected,
            height: 34.0,
            on_select: on_select.into(),
            key: DiffKey::None,
        }
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
}

/// How far the lens stands in from the track's edge.
const SEGMENT_INSET: f32 = 3.0;

impl Component for Segmented {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let lens = lens_color(&theme);
        let inner = self.height - 2.0 * SEGMENT_INSET;
        let mut left = SEGMENT_INSET;
        let mut target = None;
        let mut row = rect()
            .direction(Direction::Horizontal)
            .padding(Gaps::new_all(SEGMENT_INSET));
        for (index, segment) in self.segments.iter().enumerate() {
            if index == self.selected {
                target = Some((left, segment.width));
            }
            left += segment.width;
            let on_select = self.on_select.clone();
            row = row.child(SegmentButton {
                segment: segment.clone(),
                height: inner,
                selected: index == self.selected,
                on_press: EventHandler::new(move |()| on_select.call(index)),
                key: DiffKey::from(&("segment", index)),
            });
        }
        rect()
            .a11y_role(AccessibilityRole::RadioGroup)
            .width(Size::px(left + SEGMENT_INSET))
            .height(Size::px(self.height))
            .corner_radius(CornerRadius::new_all(self.height / 2.0))
            .background(well_color(&theme))
            .child(
                SelectionPlate::new(target, lens)
                    .horizontal()
                    .corner_radius(inner / 2.0)
                    .inset(SEGMENT_INSET),
            )
            .child(row)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct SegmentButton {
    segment: Segment,
    height: f32,
    selected: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl Component for SegmentButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let inside_glass = crate::ui::liquid_glass::use_inside_glass();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(!inside_glass);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let role = if self.selected {
            ThemeRole::Text
        } else {
            ThemeRole::TextMuted
        };
        let on_press = self.on_press.clone();
        let button = rect()
            .maybe_child((!inside_glass).then(|| liquid.lift(Corners::Capsule)))
            .a11y_id(a11y_id)
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::RadioButton)
            .a11y_alt(self.segment.label.clone())
            .width(Size::px(self.segment.width))
            .height(Size::px(self.height))
            .corner_radius(CornerRadius::new_all(self.height / 2.0))
            .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(6.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if is_activation(&e) {
                    e.stop_propagation();
                }
            })
            .maybe_child(
                self.segment
                    .icon
                    .map(|name| Icon::new(name).size(IconSize::Regular).role(role)),
            )
            .child(
                label()
                    .text(self.segment.label.clone())
                    .font_size(12.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .max_lines(1)
                    .color(theme.color(role)),
            );

        if inside_glass {
            button
                .scale((feedback.scale(), feedback.scale()))
                .on_pointer_down(feedback.on_pointer_down())
                .on_global_pointer_up(feedback.on_pointer_up())
        } else {
            liquid.attach(button, Some(feedback))
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A panel's action, as a capsule.
#[derive(Clone, PartialEq)]
pub struct CapsuleButton {
    label: String,
    detail: Option<String>,
    icon: Option<String>,
    primary: bool,
    /// Whether it takes something away, and if so whether this press does it.
    danger: Option<bool>,
    disabled: bool,
    height: f32,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for CapsuleButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl CapsuleButton {
    pub fn new(label: impl Into<String>, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            icon: None,
            primary: false,
            danger: None,
            disabled: false,
            height: 36.0,
            on_press: on_press.into(),
            key: DiffKey::None,
        }
    }

    /// Says more in a quieter tone after the label, such as a size.
    pub fn detail(mut self, detail: Option<String>) -> Self {
        self.detail = detail;
        self
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// The solid inverted pill: a panel's one main action.
    pub fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }

    /// Takes something away for good: its label is red, or the whole capsule once this press does it (`now`).
    pub fn danger(mut self, now: bool) -> Self {
        self.danger = Some(now);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
}

impl Component for CapsuleButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let (rest, hover, pressed, role) = if self.danger == Some(true) {
            let red = vivid.danger;
            (
                red.to_color(),
                red.with_alpha(0.9).to_color(),
                red.with_alpha(0.8).to_color(),
                ThemeRole::Danger,
            )
        } else if self.danger == Some(false) {
            (
                plate_color(&theme, Plate::Rest),
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
                ThemeRole::Danger,
            )
        } else if self.primary {
            let solid = theme.rgba(ThemeRole::Accent);
            (
                solid.to_color(),
                solid.with_alpha(0.88).to_color(),
                solid.with_alpha(0.76).to_color(),
                ThemeRole::TextOnAccent,
            )
        } else {
            (
                plate_color(&theme, Plate::Rest),
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
                ThemeRole::Text,
            )
        };
        let rest_border = if self.primary || self.danger == Some(true) {
            Border::new()
        } else {
            plate_edge(&theme)
        };
        let ink = if self.danger == Some(true) {
            vivid.ink.to_color()
        } else {
            theme.color(role)
        };
        let side = if self.height > 30.0 { 16.0 } else { 12.0 };
        let padding = Gaps::new(0.0, side, 0.0, if self.icon.is_some() { side - 3.0 } else { side });
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Capsule, padding))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .height(Size::px(self.height))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(self.height / 2.0))
                .background(feedback.background(rest, hover, pressed))
                .border(focus_ring_border(
                    enabled && focus() == Focus::Keyboard,
                    &theme,
                    rest_border,
                ))
                .opacity(if enabled { 1.0 } else { 0.45 })
                .direction(Direction::Horizontal)
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .spacing(7.0)
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled {
                        on_press.call(());
                    }
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if enabled && is_activation(&e) {
                        e.stop_propagation();
                    }
                })
                .maybe_child(
                    self.icon
                        .as_ref()
                        .map(|name| Icon::new(name.clone()).size(IconSize::Regular).color(ink)),
                )
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(if self.height > 30.0 { 13.0 } else { 12.0 })
                        .font_weight(FontWeight::SEMI_BOLD)
                        .max_lines(1)
                        .color(ink),
                )
                .maybe_child(self.detail.as_ref().map(|detail| {
                    label()
                        .text(detail.clone())
                        .font_size(12.0)
                        .max_lines(1)
                        .color(theme.rgba(role).with_alpha(0.72).to_color())
                })),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// An action as a disc with its name under it, for the few things one can do with what a tile shows.
#[derive(Clone, PartialEq)]
pub struct RoundAction {
    icon: String,
    label: String,
    primary: bool,
    chosen: Option<bool>,
    plays: bool,
    width: f32,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for RoundAction {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl RoundAction {
    pub fn new(icon: impl Into<String>, label: impl Into<String>, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            icon: icon.into(),
            label: label.into(),
            primary: false,
            chosen: None,
            plays: false,
            width: 84.0,
            on_press: on_press.into(),
            key: DiffKey::None,
        }
    }

    /// The one to reach for: the solid inverted disc.
    pub fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }

    /// One of a few to choose from, green while it is the choice.
    pub fn choice(mut self, chosen: bool) -> Self {
        self.chosen = Some(chosen);
        self
    }

    /// Its icon plays once when pressed: the action was asked for, though nothing else shows it yet.
    pub fn plays(mut self) -> Self {
        self.plays = true;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

const ROUND_ACTION: f32 = 44.0;

impl Component for RoundAction {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let (rest, hover, pressed, role) = if self.primary {
            let solid = theme.rgba(ThemeRole::Accent);
            (
                solid.to_color(),
                solid.with_alpha(0.88).to_color(),
                solid.with_alpha(0.76).to_color(),
                ThemeRole::TextOnAccent,
            )
        } else {
            let ink = theme.rgba(ThemeRole::Text);
            (
                well_color(&theme),
                ink.with_alpha(0.18).to_color(),
                ink.with_alpha(0.24).to_color(),
                ThemeRole::Text,
            )
        };
        let chosen = self.chosen == Some(true);
        let (rest, hover, pressed) = if chosen {
            let on = vivid.on;
            (
                on.to_color(),
                on.with_alpha(0.9).to_color(),
                on.with_alpha(0.8).to_color(),
            )
        } else {
            (rest, hover, pressed)
        };
        let ink = if chosen {
            vivid.ink.to_color()
        } else {
            theme.color(role)
        };
        let name_role = if chosen { ThemeRole::Text } else { ThemeRole::TextMuted };
        let on_press = self.on_press.clone();
        let plays = self.plays;
        let mut presses = use_state(|| 0u64);
        rect()
            .width(Size::px(self.width))
            .cross_align(Alignment::center())
            .spacing(5.0)
            .child(
                liquid.attach(
                    rect()
                        .child(liquid.lift(Corners::Capsule))
                        .a11y_id(a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(if self.chosen.is_some() {
                            AccessibilityRole::RadioButton
                        } else {
                            AccessibilityRole::Button
                        })
                        .a11y_alt(self.label.clone())
                        .width(Size::px(ROUND_ACTION))
                        .height(Size::px(ROUND_ACTION))
                        .corner_radius(CornerRadius::new_all(ROUND_ACTION / 2.0))
                        .background(feedback.background(rest, hover, pressed))
                        .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(feedback.on_pointer_over())
                        .on_pointer_out(feedback.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            if plays {
                                let next = *presses.peek() + 1;
                                presses.set(next);
                            }
                            on_press.call(());
                        })
                        .on_key_down(move |e: Event<KeyboardEventData>| {
                            if is_activation(&e) {
                                e.stop_propagation();
                            }
                        })
                        .child(
                            AnimatedIcon::new(self.icon.clone())
                                .size(IconSize::Large)
                                .color(ink)
                                .animation(IconAnimation::Event {
                                    trigger: *presses.read(),
                                    event: IconEvent::Enable,
                                }),
                        ),
                    Some(feedback),
                ),
            )
            .child(
                label()
                    .text(self.label.clone())
                    .font_size(11.0)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(1)
                    .color(theme.color(name_role)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
