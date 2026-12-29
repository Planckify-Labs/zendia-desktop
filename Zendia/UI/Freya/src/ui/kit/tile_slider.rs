/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Sliders for control tiles (`kit::tile`).
//!
//! - [`FillSlider`]: tall, filling from the bottom, as Control Center's brightness and volume. It moves with the
//!   pointer, stretches a little when pulled past an end, and comes to rest on one of a few settings.
//! - [`RangeSlider`]: a timeline with a grip at each end of what is kept.

use crate::ui::kit::animated_icon::{AnimatedIcon, IconAnimation, IconEvent};
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::icon_set::IconSize;
use crate::ui::kit::tile::{TILE_RADIUS, use_vivid, well_color};
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::{rubber_band, tokens as feel};
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::theme::{Rgba, ThemeRole, use_theme};
use freya::prelude::*;

/// How much of a [`FillSlider`] is filled at its lowest setting: enough to hold its icon.
const LOWEST_FILL: f32 = 0.3;
/// The most a slider stretches when pulled past an end, as a share of its height.
const MOST_STRETCH: f32 = 0.08;

/// The share of a [`FillSlider`] filled at setting `index` of `count`.
fn fill_at(index: usize, count: usize, empty_when_zero: bool) -> f32 {
    if count < 2 {
        return 1.0;
    }
    if empty_when_zero && index == 0 {
        return 0.0;
    }
    LOWEST_FILL + (1.0 - LOWEST_FILL) * index.min(count - 1) as f32 / (count - 1) as f32
}

/// The setting nearest a fill of `share`.
fn setting_at(share: f32, count: usize, empty_when_zero: bool) -> usize {
    if count < 2 {
        return 0;
    }
    if empty_when_zero && share < LOWEST_FILL * 0.5 {
        return 0;
    }
    let along = ((share - LOWEST_FILL) / (1.0 - LOWEST_FILL)).clamp(0.0, 1.0);
    ((along * (count - 1) as f32).round() as usize).min(count - 1)
}

/// A tall slider that fills from the bottom (see the module's notes).
#[derive(Clone, PartialEq)]
pub struct FillSlider {
    icon: String,
    title: String,
    settings: Vec<String>,
    selected: usize,
    disabled: bool,
    live: bool,
    empty_when_zero: bool,
    width: f32,
    height: f32,
    on_select: EventHandler<usize>,
    key: DiffKey,
}

impl KeyExt for FillSlider {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl FillSlider {
    /// `settings` are what it can rest on, lowest first, as they read.
    pub fn new(
        icon: impl Into<String>,
        title: impl Into<String>,
        settings: Vec<String>,
        selected: usize,
        on_select: impl Into<EventHandler<usize>>,
    ) -> Self {
        Self {
            icon: icon.into(),
            title: title.into(),
            settings,
            selected,
            disabled: false,
            live: false,
            empty_when_zero: false,
            width: 74.0,
            height: 128.0,
            on_select: on_select.into(),
            key: DiffKey::None,
        }
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Asks for each setting as the pointer passes it, not only for the one it comes to rest on: for what is seen
    /// changing while it is held.
    pub fn live(mut self, live: bool) -> Self {
        self.live = live;
        self
    }

    /// Shows an empty (`0%`) track at setting index `0` (used for sliders whose lowest stop is `"Off"`).
    pub fn empty_when_zero(mut self, empty: bool) -> Self {
        self.empty_when_zero = empty;
        self
    }

    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width;
        self.height = height;
        self
    }
}

impl Component for FillSlider {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let (width, height) = (self.width, self.height);
        let count = self.settings.len();
        let selected = self.selected.min(count.saturating_sub(1));

        // Where the slider's top is on screen, while held.
        let mut held = use_state(|| None::<f32>);
        // The setting asked for, until what it controls says it has it.
        let mut asked = use_state(|| None::<usize>);
        let mut known = use_state(|| selected);
        // Its icon plays once each time it comes to rest on another setting.
        let mut changes = use_state(|| 0u64);
        if *known.peek() != selected {
            known.set(selected);
            asked.set(None);
            let next = *changes.peek() + 1;
            changes.set(next);
        }
        let resting = asked.read().unwrap_or(selected);

        let empty_when_zero = self.empty_when_zero;
        let min_fill = if empty_when_zero { 0.0 } else { LOWEST_FILL };
        let resting_fill = fill_at(resting, count, empty_when_zero);
        let mut fill = use_spring_spec(resting_fill, feel::FOLLOW);
        if held.read().is_none() && fill.peek().target != resting_fill {
            fill.spec(feel::SELECT.motion(reduce_motion));
            fill.set(resting_fill, reduce_motion, None);
        }
        let mut pull = use_spring_spec(0.0, feel::FOLLOW);
        let shown = fill.value().clamp(0.0, 1.0);
        let stretch = pull.value();
        let reads = if held.read().is_some() {
            setting_at(fill.peek().target, count, empty_when_zero)
        } else {
            resting
        };
        let value = self.settings.get(reads).cloned().unwrap_or_default();

        let mut follow = move |y: f32| {
            let share = 1.0 - y / height;
            fill.spec(feel::FOLLOW);
            fill.set(share.clamp(min_fill, 1.0), reduce_motion, None);
            let past = if share > 1.0 {
                share - 1.0
            } else {
                (share - min_fill).min(0.0)
            };
            let given = if reduce_motion {
                0.0
            } else {
                rubber_band(past, MOST_STRETCH)
            };
            pull.spec(feel::FOLLOW);
            pull.set(given, reduce_motion, None);
        };

        let icon = self.icon.clone();
        let animation = IconAnimation::Event {
            trigger: *changes.read(),
            event: IconEvent::Enable,
        };
        let face = move |value: String, colour: Color, detail: Color| {
            rect()
                .width(Size::px(width))
                .height(Size::px(height))
                .padding(Gaps::new(13.0, 4.0, 12.0, 4.0))
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .child(
                    label()
                        .text(value)
                        .font_size(13.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .max_lines(1)
                        .color(detail),
                )
                .child(
                    AnimatedIcon::new(icon.clone())
                        .size(IconSize::Large)
                        .color(colour)
                        .animation(animation.clone()),
                )
        };
        // The fill is Control Center's: light on either side, with dark ink on it.
        let dark = theme.scheme.is_dark();
        let filled = Rgba::from_rgb_alpha(255, 255, 255, if dark { 0.86 } else { 0.94 }).to_color();
        let edge = if dark {
            Border::new()
        } else {
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Outer)
                .fill(theme.rgba(ThemeRole::Text).with_alpha(0.09).to_color())
        };
        let on_filled = Rgba::rgb(28, 30, 38).to_color();
        let text = theme.color(ThemeRole::Text);

        let on_select = self.on_select.clone();
        let on_key_select = self.on_select.clone();
        let on_live_select = self.on_select.clone();
        let live = self.live;
        let disabled = self.disabled;
        let track = rect()
            .a11y_id(a11y_id)
            .a11y_focusable(!disabled)
            .a11y_role(AccessibilityRole::Slider)
            .a11y_alt(format!("{}: {value}", self.title))
            .width(Size::px(width))
            .height(Size::px(height))
            .corner_radius(CornerRadius::new_all(TILE_RADIUS + 2.0))
            .overflow(Overflow::Clip)
            .background(well_color(&theme))
            .border(focus_ring_border(focus() == Focus::Keyboard, &theme, edge))
            .maybe(!dark, |track| {
                // Filled, it is white: over a white page only its shadow and edge show where it is.
                track.shadow(
                    Shadow::new()
                        .x(0.0)
                        .y(1.0)
                        .blur(5.0)
                        .color(Color::from_argb(34, 0, 0, 0)),
                )
            })
            .transform_origin(if stretch < 0.0 { (0.5, 0.0) } else { (0.5, 1.0) })
            .scale((1.0 - stretch.abs() * 0.4, 1.0 + stretch.abs()))
            .cursor(if disabled {
                CursorIcon::Default
            } else {
                CursorIcon::Pointer
            })
            .maybe(!disabled, |track| {
                track
                    .on_pointer_down(move |e: Event<PointerEventData>| {
                        e.stop_propagation();
                        a11y_id.request_focus();
                        let local = e.element_location().y as f32;
                        held.set(Some(e.global_location().y as f32 - local));
                        follow(local);
                    })
                    .on_global_pointer_move(move |e: Event<PointerEventData>| {
                        if let Some(top) = *held.peek() {
                            follow(e.global_location().y as f32 - top);
                            let setting = setting_at(fill.peek().target, count, empty_when_zero);
                            if live && asked.peek().unwrap_or(selected) != setting {
                                asked.set(Some(setting));
                                on_live_select.call(setting);
                            }
                        }
                    })
                    .on_global_pointer_up(move |_: Event<PointerEventData>| {
                        if held.peek().is_none() {
                            return;
                        }
                        let setting = setting_at(fill.peek().target, count, empty_when_zero);
                        held.set(None);
                        pull.spec(feel::REBOUND.motion(reduce_motion));
                        pull.set(0.0, reduce_motion, None);
                        if live && *asked.peek() == Some(setting) {
                            return;
                        }
                        if setting != selected {
                            asked.set(Some(setting));
                            on_select.call(setting);
                        } else {
                            asked.set(None);
                        }
                    })
                    .on_press(|e: Event<PressEventData>| e.stop_propagation())
                    .on_key_down(move |e: Event<KeyboardEventData>| {
                        let next = match &e.key {
                            Key::Named(NamedKey::ArrowUp | NamedKey::ArrowRight | NamedKey::PageUp) => resting + 1,
                            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowLeft | NamedKey::PageDown) => {
                                resting.saturating_sub(1)
                            }
                            Key::Named(NamedKey::Home) => 0,
                            Key::Named(NamedKey::End) => count.saturating_sub(1),
                            _ => return,
                        }
                        .min(count.saturating_sub(1));
                        e.stop_propagation();
                        if next != resting {
                            asked.set(Some(next));
                            on_key_select.call(next);
                        }
                    })
            })
            .child(face(value.clone(), text, text))
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(height * (1.0 - shown)))
                    .interactive(false)
                    .width(Size::px(width))
                    .height(Size::px(height * shown))
                    .overflow(Overflow::Clip)
                    .background(filled)
                    .child(
                        // The same words and icon in the ink that reads on the fill, showing where it covers them.
                        rect()
                            .position(Position::new_absolute().left(0.0).top(-height * (1.0 - shown)))
                            .width(Size::px(width))
                            .height(Size::px(height))
                            .child(face(value, on_filled, on_filled)),
                    ),
            );
        rect()
            .width(Size::px(width))
            .cross_align(Alignment::center())
            .spacing(6.0)
            .opacity(if disabled { 0.45 } else { 1.0 })
            .child(track)
            .child(
                label()
                    .text(self.title.clone())
                    .font_size(11.0)
                    .font_weight(FontWeight::MEDIUM)
                    .max_lines(1)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// How wide a [`RangeSlider`]'s grips are.
const GRIP: f32 = 16.0;
const RANGE_HEIGHT: f32 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    Start,
    Finish,
}

/// A timeline with a grip at each end of what is kept (see the module's notes). Values are whole seconds.
#[derive(Clone, PartialEq)]
pub struct RangeSlider {
    range: (f64, f64),
    length: f64,
    /// Places worth seeing along it, such as where chapters start.
    marks: Vec<f64>,
    on_change: EventHandler<(f64, f64)>,
    on_done: Option<EventHandler<(f64, f64)>>,
    key: DiffKey,
}

impl KeyExt for RangeSlider {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl RangeSlider {
    pub fn new(range: (f64, f64), length: f64, on_change: impl Into<EventHandler<(f64, f64)>>) -> Self {
        Self {
            range,
            length: length.max(1.0),
            marks: Vec::new(),
            on_change: on_change.into(),
            on_done: None,
            key: DiffKey::None,
        }
    }

    /// Called with the range once the grip is let go of, or a key moved it.
    pub fn on_done(mut self, handler: impl Into<EventHandler<(f64, f64)>>) -> Self {
        self.on_done = Some(handler.into());
        self
    }

    pub fn marks(mut self, marks: Vec<f64>) -> Self {
        self.marks = marks;
        self
    }
}

/// `range` with `end` moved to `at`, on whole seconds, keeping at least a second between the ends.
fn move_end(range: (f64, f64), end: End, at: f64, length: f64) -> (f64, f64) {
    let least = 1.0f64.min(length);
    match end {
        End::Start => (at.round().clamp(0.0, (range.1 - least).max(0.0)), range.1),
        End::Finish => {
            // The very end is the video's own length, which is seldom whole.
            let at = if at >= length - 0.5 { length } else { at.round() };
            (range.0, at.clamp((range.0 + least).min(length), length))
        }
    }
}

impl Component for RangeSlider {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let mut width = use_state(|| 0.0f32);
        // The end being dragged, and how far from its middle it was taken hold of.
        let mut held = use_state(|| None::<(End, f32, f32)>);
        let start_id = use_a11y();
        let finish_id = use_a11y();
        let start_focus = use_focus(start_id);
        let finish_focus = use_focus(finish_id);

        let length = self.length;
        let (from, to) = self.range;
        // The grips stand outside what they keep, so the timeline runs between them.
        let along = (*width.read() - 2.0 * GRIP).max(1.0);
        let at = move |seconds: f64| (seconds / length).clamp(0.0, 1.0) as f32 * along;
        let (left, right) = (at(from), at(to));

        let grip = |end: End| {
            let (id, focus, name) = match end {
                End::Start => (start_id, start_focus, "Start"),
                End::Finish => (finish_id, finish_focus, "End"),
            };
            let on_change = self.on_change.clone();
            let on_done = self.on_done.clone();
            let range = self.range;
            rect()
                .a11y_id(id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Slider)
                .a11y_alt(name)
                .position(Position::new_absolute().top(0.0).left(match end {
                    End::Start => left,
                    End::Finish => GRIP + right,
                }))
                .width(Size::px(GRIP))
                .height(Size::px(RANGE_HEIGHT))
                .corner_radius(match end {
                    End::Start => CornerRadius::new(12.0, 3.0, 3.0, 12.0),
                    End::Finish => CornerRadius::new(3.0, 12.0, 12.0, 3.0),
                })
                .background(vivid.on.to_color())
                .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                .center()
                .cursor(CursorIcon::EwResize)
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    let now = match end {
                        End::Start => range.0,
                        End::Finish => range.1,
                    };
                    let next = match &e.key {
                        Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowDown) => now - 1.0,
                        Key::Named(NamedKey::ArrowRight | NamedKey::ArrowUp) => now + 1.0,
                        Key::Named(NamedKey::PageDown) => now - 10.0,
                        Key::Named(NamedKey::PageUp) => now + 10.0,
                        Key::Named(NamedKey::Home) => 0.0,
                        Key::Named(NamedKey::End) => length,
                        _ => return,
                    };
                    e.stop_propagation();
                    let next = move_end(range, end, next, length);
                    on_change.call(next);
                    if let Some(done) = &on_done {
                        done.call(next);
                    }
                })
                .child(
                    rect()
                        .interactive(false)
                        .width(Size::px(2.5))
                        .height(Size::px(14.0))
                        .corner_radius(CornerRadius::new_all(1.25))
                        .background(vivid.ink.with_alpha(0.75).to_color()),
                )
        };
        let rail = |top: f32| {
            rect()
                .position(Position::new_absolute().top(top).left(left + GRIP - 2.0))
                .interactive(false)
                .width(Size::px((right - left + 4.0).max(0.0)))
                .height(Size::px(3.0))
                .background(vivid.on.to_color())
        };
        let kept = theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color();
        let mark = theme.rgba(ThemeRole::Text).with_alpha(0.34).to_color();

        let range = self.range;
        let on_change = self.on_change.clone();
        let on_done = self.on_done.clone();
        let mut track = rect()
            .width(Size::fill())
            .height(Size::px(RANGE_HEIGHT))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(well_color(&theme))
            .on_sized(move |e: Event<SizedEventData>| {
                let next = e.area.width();
                if (*width.peek() - next).abs() > 0.5 {
                    width.set(next);
                }
            })
            .on_pointer_down(move |e: Event<PointerEventData>| {
                e.stop_propagation();
                let x = e.element_location().x as f32;
                let (start, finish) = (left + GRIP / 2.0, GRIP + right + GRIP / 2.0);
                let (end, middle) = if (x - start).abs() <= (x - finish).abs() {
                    (End::Start, start)
                } else {
                    (End::Finish, finish)
                };
                // Pressed on a grip, it is dragged from where it was held; elsewhere the nearer one comes.
                let offset = if (x - middle).abs() <= GRIP { x - middle } else { 0.0 };
                held.set(Some((end, e.global_location().x as f32 - x, offset)));
                match end {
                    End::Start => start_id.request_focus(),
                    End::Finish => finish_id.request_focus(),
                }
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                let Some((end, origin, offset)) = *held.peek() else {
                    return;
                };
                let x = e.global_location().x as f32 - origin - offset;
                let share = match end {
                    End::Start => (x - GRIP / 2.0) / along,
                    End::Finish => (x - GRIP * 1.5) / along,
                };
                let next = move_end(range, end, f64::from(share) * length, length);
                if next != range {
                    on_change.call(next);
                }
            })
            .on_global_pointer_up(move |_: Event<PointerEventData>| {
                if held.peek().is_some() {
                    held.set(None);
                    if let Some(done) = &on_done {
                        done.call(range);
                    }
                }
            })
            .on_press(|e: Event<PressEventData>| e.stop_propagation())
            .child(
                rect()
                    .position(Position::new_absolute().top(0.0).left(left + GRIP))
                    .interactive(false)
                    .width(Size::px((right - left).max(0.0)))
                    .height(Size::px(RANGE_HEIGHT))
                    .background(kept),
            );
        for place in self.marks.iter().filter(|place| **place > 0.0 && **place < length) {
            track = track.child(
                rect()
                    .position(Position::new_absolute().top(15.0).left(GRIP + at(*place)))
                    .interactive(false)
                    .width(Size::px(2.0))
                    .height(Size::px(RANGE_HEIGHT - 30.0))
                    .corner_radius(CornerRadius::new_all(1.0))
                    .background(mark),
            );
        }
        track
            .child(rail(0.0))
            .child(rail(RANGE_HEIGHT - 3.0))
            .child(grip(End::Start))
            .child(grip(End::Finish))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fill_slider_rests_on_the_setting_it_shows() {
        for empty_when_zero in [false, true] {
            for count in 1..12 {
                for index in 0..count {
                    assert_eq!(
                        setting_at(fill_at(index, count, empty_when_zero), count, empty_when_zero),
                        index
                    );
                }
            }
            assert_eq!(setting_at(-1.0, 7, empty_when_zero), 0);
            assert_eq!(setting_at(2.0, 7, empty_when_zero), 6);
            assert_eq!(fill_at(6, 7, empty_when_zero), 1.0);
        }
        assert_eq!(fill_at(0, 17, true), 0.0);
    }

    #[test]
    fn the_ends_of_a_range_never_cross() {
        assert_eq!(move_end((10.0, 20.0), End::Start, 50.0, 60.5), (19.0, 20.0));
        assert_eq!(move_end((10.0, 20.0), End::Finish, 0.0, 60.5), (10.0, 11.0));
        assert_eq!(move_end((10.0, 20.0), End::Finish, 60.2, 60.5), (10.0, 60.5));
        assert_eq!(move_end((10.0, 20.0), End::Start, -4.0, 60.5), (0.0, 20.0));
        assert_eq!(move_end((0.0, 0.5), End::Start, 3.0, 0.5), (0.0, 0.5));
    }
}
