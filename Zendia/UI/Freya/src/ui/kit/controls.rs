/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Interactive themed controls wrapping Freya's built-in `Button`, `Chip`, `Switch`, and `Slider`.

use crate::ui::kit::IconSize;
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::icons::{Icon, favicon_glyph};
use crate::ui::kit::interactive::{mix_color, use_interactive_feedback};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::use_vivid;
use crate::ui::kit::tooltip::KitTooltip;
use crate::ui::liquid_glass::appearance::use_glass_appearance;
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::motion::{SpringSpec, rubber_clamp};
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, Glass, GlassSlider, use_glass_tokens, use_provide_glass_tokens};
use crate::ui::theme::{ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_module_api::ui::UiTone;

/// Converts a domain value in `min..=max` into Freya's `0.0..=100.0` slider percentage.
pub fn normalize_slider_value(value: f32, min: f32, max: f32) -> f64 {
    if (max - min).abs() <= f32::EPSILON {
        return 0.0;
    }
    let clamped = value.clamp(min.min(max), min.max(max));
    ((clamped - min) as f64 / (max - min) as f64 * 100.0).clamp(0.0, 100.0)
}

/// Converts Freya's `0.0..=100.0` slider percentage back into a domain value in `min..=max`, snapping to `step` if set.
pub fn denormalize_slider_value(percent: f64, min: f32, max: f32, step: Option<f32>) -> f32 {
    if (max - min).abs() <= f32::EPSILON {
        return min;
    }
    let raw = min as f64 + (percent.clamp(0.0, 100.0) / 100.0) * (max - min) as f64;
    let snapped = match step.filter(|s| *s > 0.0 && s.is_finite()) {
        Some(step) => {
            let step = step as f64;
            min as f64 + ((raw - min as f64) / step).round() * step
        }
        None => raw,
    };
    (snapped as f32).clamp(min.min(max), min.max(max))
}

/// Converts a domain step into a percentage step for Freya's [`Slider`].
pub fn slider_step_percent(min: f32, max: f32, step: Option<f32>) -> Option<f64> {
    let span = (max - min).abs();
    let step = step?;
    if span <= f32::EPSILON || step <= 0.0 || !step.is_finite() {
        return None;
    }
    Some((step as f64 / span as f64) * 100.0)
}

/// Square icon button matching Zendia's panel/toolbar button styling, with animated hover (`120 ms`), active press
/// scale (`0.98`), keyboard focus ring, and optional delayed tooltip with shortcut badge.
#[derive(Clone, PartialEq)]
pub struct IconButton {
    icon: String,
    label: String,
    tooltip: Option<String>,
    shortcut: Option<String>,
    size: f32,
    icon_size: IconSize,
    active: bool,
    disabled: bool,
    role: ThemeRole,
    on_press: Option<EventHandler<Event<PressEventData>>>,
    key: DiffKey,
}

impl KeyExt for IconButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl IconButton {
    pub fn new(icon: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            icon: icon.into(),
            label: label.into(),
            tooltip: None,
            shortcut: None,
            size: 28.0,
            icon_size: IconSize::Regular,
            active: false,
            disabled: false,
            role: ThemeRole::TextMuted,
            on_press: None,
            key: DiffKey::None,
        }
    }

    /// Shows a delayed floating tooltip on hover (with an optional shortcut badge).
    pub fn tooltip(mut self, tooltip: impl Into<String>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    /// Sets a shortcut hint displayed inside the button's hover tooltip.
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    pub fn icon_size(mut self, icon_size: IconSize) -> Self {
        self.icon_size = icon_size;
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn role(mut self, role: ThemeRole) -> Self {
        self.role = role;
        self
    }

    pub fn on_press(mut self, handler: impl Into<EventHandler<Event<PressEventData>>>) -> Self {
        self.on_press = Some(handler.into());
        self
    }
}

impl Component for IconButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let increase_contrast = use_glass_appearance().increase_contrast;
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let icon_role = if self.active {
            ThemeRole::Accent
        } else if feedback.is_hovered() {
            ThemeRole::Text
        } else {
            self.role
        };
        let rest_bg = if self.active {
            theme.rgba(ThemeRole::Accent).with_alpha(0.24).to_color()
        } else {
            Color::TRANSPARENT
        };
        let hover_bg = if self.active {
            theme.rgba(ThemeRole::Accent).with_alpha(0.32).to_color()
        } else {
            theme.color(ThemeRole::Hover)
        };
        let pressed_bg = if self.active {
            theme.rgba(ThemeRole::Accent).with_alpha(0.40).to_color()
        } else {
            theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color()
        };
        let bg = feedback.background(rest_bg, hover_bg, pressed_bg);
        let rest_border = if increase_contrast {
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(theme.rgba(ThemeRole::Text).with_alpha(0.6).to_color())
        } else {
            Border::new()
        };
        let border = focus_ring_border(focus() == Focus::Keyboard, &theme, rest_border);
        let on_press = self.on_press.clone();
        let on_key_press = self.on_press.clone();

        let button = rect()
            .a11y_id(a11y_id)
            .a11y_enabled(enabled)
            .a11y_focusable(enabled)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label.clone())
            .width(Size::px(self.size))
            .height(Size::px(self.size))
            .corner_radius(CornerRadius::new_all(theme.radii.sm))
            .background(bg)
            .border(border)
            .opacity(if enabled { 1.0 } else { 0.42 })
            .center()
            .cursor(if enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e| {
                if enabled && let Some(handler) = &on_press {
                    handler.call(e);
                }
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if enabled
                    && (e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " "))
                    && let Some(_handler) = &on_key_press
                {
                    // Accessibility press events are also dispatched by Freya on Enter/Space when focusable.
                    e.stop_propagation();
                }
            })
            // Lifts into glass while it's pressed (LiquidGlassEverywhere.md).
            .child(liquid.lift(Corners::Fixed(theme.radii.sm)))
            .child(Icon::new(self.icon.clone()).size(self.icon_size).role(icon_role));
        let button = liquid.attach(button, Some(feedback));

        let tooltip_text = self.tooltip.as_deref().unwrap_or(self.label.as_str());
        if self.tooltip.is_some() || self.shortcut.is_some() {
            KitTooltip::new(tooltip_text)
                .maybe_shortcut(self.shortcut.clone())
                .enabled(enabled)
                .child(button)
                .into_element()
        } else {
            button.into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Compact selectable chip styled with Zendia's theme roles, wrapping Freya's [`Chip`].
#[derive(Clone, PartialEq)]
pub struct KitChip {
    label: String,
    icon: Option<String>,
    selected: bool,
    disabled: bool,
    tone: UiTone,
    on_press: Option<EventHandler<Event<PressEventData>>>,
    key: DiffKey,
}

impl KeyExt for KitChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl KitChip {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            selected: false,
            disabled: false,
            tone: UiTone::Neutral,
            on_press: None,
            key: DiffKey::None,
        }
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn tone(mut self, tone: UiTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn on_press(mut self, handler: impl Into<EventHandler<Event<PressEventData>>>) -> Self {
        self.on_press = Some(handler.into());
        self
    }
}

impl Component for KitChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let increase_contrast = use_glass_appearance().increase_contrast;
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let feedback_liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let accent_role = if self.tone == UiTone::Neutral {
            ThemeRole::Accent
        } else {
            ThemeRole::from_tone(self.tone)
        };
        let accent = theme.rgba(accent_role);
        let text_role = if self.selected { accent_role } else { ThemeRole::Text };

        let rest_bg = if self.selected {
            accent.with_alpha(0.22).to_color()
        } else {
            theme.color(ThemeRole::SurfaceRaised)
        };
        let hover_bg = if self.selected {
            accent.with_alpha(0.30).to_color()
        } else {
            theme.rgba(ThemeRole::SurfaceRaised).mix(accent, 0.14).to_color()
        };
        let pressed_bg = if self.selected {
            accent.with_alpha(0.36).to_color()
        } else {
            theme.rgba(ThemeRole::SurfaceRaised).mix(accent, 0.22).to_color()
        };
        let bg = feedback.background(rest_bg, hover_bg, pressed_bg);

        let rest_border = if self.selected {
            accent.with_alpha(if increase_contrast { 1.0 } else { 0.65 }).to_color()
        } else if increase_contrast {
            theme.rgba(ThemeRole::Text).with_alpha(0.6).to_color()
        } else {
            theme.color(ThemeRole::BorderSubtle)
        };
        let border_col = mix_color(
            rest_border,
            accent.with_alpha(0.55).to_color(),
            feedback.hover_progress(),
        );
        let border = focus_ring_border(
            focus() == Focus::Keyboard && enabled,
            &theme,
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(border_col),
        );

        let on_press = self.on_press.clone();
        let on_press_key = self.on_press.clone();
        let interactive = enabled && self.on_press.is_some();

        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Capsule, Gaps::new(4.0, 10.0, 4.0, 10.0)))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(interactive)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .main_align(Alignment::center())
                .spacing(5.0)
                .padding(Gaps::new(4.0, 10.0, 4.0, 10.0))
                .corner_radius(CornerRadius::new_all(theme.radii.pill))
                .background(bg)
                .border(border)
                .opacity(if enabled { 1.0 } else { 0.45 })
                .cursor(if interactive {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    if enabled && let Some(handler) = &on_press {
                        handler.call(e);
                    }
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if enabled
                        && (e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " "))
                        && on_press_key.is_some()
                    {
                        e.stop_propagation();
                    }
                })
                .maybe_child(
                    self.icon
                        .as_ref()
                        .map(|name| favicon_glyph(name, IconSize::Regular, theme.color(text_role))),
                )
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(theme.font_sizes.sm)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(text_role)),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Toggle switch styled to Zendia's theme and 36×20 proportions, built on Freya's [`Switch`].
#[derive(Clone, PartialEq)]
pub struct KitSwitch {
    label: Option<String>,
    named: Option<String>,
    checked: bool,
    disabled: bool,
    on_toggle: Option<EventHandler<bool>>,
    key: DiffKey,
}

impl KeyExt for KitSwitch {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl KitSwitch {
    pub fn new(checked: bool) -> Self {
        Self {
            label: None,
            named: None,
            checked,
            disabled: false,
            on_toggle: None,
            key: DiffKey::None,
        }
    }

    /// Writes `label` beside the switch.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// What a screen reader calls it, for a switch in a row that already says what it is for.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.named = Some(name.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_toggle(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_toggle = Some(handler.into());
        self
    }
}

impl Component for KitSwitch {
    fn render(&self) -> impl IntoElement {
        // Liquid glass's switch (LiquidGlassEverywhere.md): the thumb is a capsule that swells into a clear glass lens
        // while it's held, follows a drag (rubber-banding past the ends), and springs across with a little bounce,
        // stretching along its travel with its speed. With Reduce Motion it slides without bounce or stretch.
        let theme = use_theme();
        let appearance = use_glass_appearance();
        let reduce_motion = appearance.reduce_motion;
        let increase_contrast = appearance.increase_contrast;
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let checked = self.checked;

        let travel = SWITCH_WIDTH - SWITCH_THUMB_WIDTH - 2.0 * SWITCH_INSET;
        let rest = if checked { travel } else { 0.0 };
        let mut thumb = use_spring_spec(rest, SWITCH_SPRING);
        let mut lift = use_spring_spec(0.0, glass_motion::THUMB_LIFT);
        let mut on = use_spring_spec(if checked { 1.0 } else { 0.0 }, glass_motion::MOVE);
        // Where a drag began (pointer x, thumb x), and whether it has moved past the slop.
        let mut drag = use_state(|| None::<(f32, f32, bool)>);
        // Whether the last press was a drag, so the click that ends it doesn't toggle again.
        let mut dragged = use_state(|| false);

        let spec = SWITCH_SPRING.motion(reduce_motion);
        thumb.spec(spec);
        if reduce_motion {
            thumb.jelly(None, 1.0);
        } else {
            thumb.jelly(Some(glass_motion::JELLY), 1.0);
        }
        if drag.peek().is_none() && thumb.peek().target != rest {
            thumb.set(rest, false, None);
        }
        let on_target = if checked { 1.0 } else { 0.0 };
        if on.peek().target != on_target {
            on.spec(glass_motion::MOVE.motion(reduce_motion));
            on.set(on_target, false, None);
        }
        let held = feedback.is_pressed() || drag.read().is_some();
        let lift_target = if held && enabled && !reduce_motion { 1.0 } else { 0.0 };
        if lift.peek().target != lift_target {
            lift.spec(if lift_target > 0.0 {
                glass_motion::THUMB_LIFT
            } else {
                glass_motion::RELEASE
            });
            lift.set(lift_target, false, None);
        }

        let on_t = on.value().clamp(0.0, 1.0);
        let lifted = lift.value().clamp(0.0, 1.2);
        let track_off = theme.rgba(ThemeRole::Text).with_alpha(0.2).to_color();
        // On is the green every control says it with (LiquidGlassEverywhere.md, "Control tiles").
        let track_on = use_vivid().on.to_color();
        let track_bg = mix_color(track_off, track_on, on_t);

        // The thumb: white at rest; held, it grows and turns to clear glass, letting the track show through.
        let stretch = thumb.stretch().clamp(-0.25, 0.4);
        let grow = 1.0 + 0.32 * lifted;
        let thumb_w = SWITCH_THUMB_WIDTH * grow * (1.0 + stretch);
        let thumb_h = SWITCH_THUMB_HEIGHT * grow / (1.0 + stretch * 0.5);
        let thumb_x = SWITCH_INSET + thumb.value() + (SWITCH_THUMB_WIDTH - thumb_w) / 2.0;
        let thumb_y = (SWITCH_HEIGHT - thumb_h) / 2.0;
        let fill = 1.0 - 0.88 * lifted.clamp(0.0, 1.0);

        let on_toggle_press = self.on_toggle.clone();
        let on_toggle_key = self.on_toggle.clone();
        let on_toggle_drag = self.on_toggle.clone();
        let rest_border = if increase_contrast {
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(theme.rgba(ThemeRole::Text).with_alpha(0.6).to_color())
        } else {
            Border::new()
        };
        let border = focus_ring_border(focus() == Focus::Keyboard, &theme, rest_border);

        let mut track = rect()
            .a11y_id(a11y_id)
            .a11y_enabled(enabled)
            .a11y_focusable(enabled)
            .a11y_role(AccessibilityRole::Switch)
            .a11y_alt(
                self.named
                    .clone()
                    .or_else(|| self.label.clone())
                    .unwrap_or_else(|| "Toggle switch".to_string()),
            )
            .width(Size::px(SWITCH_WIDTH))
            .height(Size::px(SWITCH_HEIGHT))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(track_bg)
            .border(border)
            .opacity(if enabled { 1.0 } else { 0.45 })
            .cursor(if enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_pointer_down(move |e: Event<PointerEventData>| {
                if !enabled {
                    return;
                }
                let mut pressed = feedback.pressed;
                pressed.set_if_modified(true);
                dragged.set_if_modified(false);
                drag.set(Some((e.global_location().x as f32, thumb.peek().value, false)));
            })
            .on_global_pointer_move(move |e: Event<PointerEventData>| {
                let Some((x0, from, moved)) = *drag.peek() else {
                    return;
                };
                let dx = e.global_location().x as f32 - x0;
                let moved = moved || dx.abs() > glass_motion::DRAG_SLOP;
                if moved {
                    dragged.set_if_modified(true);
                    let to = rubber_clamp(from + dx, 0.0, travel, SWITCH_THUMB_WIDTH);
                    thumb.spec(glass_motion::FOLLOW);
                    thumb.set(to, false, None);
                }
                drag.set(Some((x0, from, moved)));
            })
            .on_global_pointer_up(move |_| {
                let mut pressed = feedback.pressed;
                pressed.set_if_modified(false);
                let Some((_, _, moved)) = *drag.peek() else {
                    return;
                };
                drag.set(None);
                thumb.spec(spec);
                if moved {
                    // A drag decides by where the thumb was let go, carrying its speed into the spring.
                    let now = thumb.peek();
                    let lands_on = now.value + now.velocity * 0.08 > travel / 2.0;
                    let velocity = Some(now.velocity);
                    thumb.set(if lands_on { travel } else { 0.0 }, false, velocity);
                    if lands_on != checked
                        && let Some(handler) = &on_toggle_drag
                    {
                        handler.call(lands_on);
                    }
                } else {
                    thumb.set(rest, false, None);
                }
            })
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                // A drag already decided; a click toggles.
                if *dragged.peek() {
                    dragged.set(false);
                    return;
                }
                if enabled && let Some(handler) = &on_toggle_press {
                    handler.call(!checked);
                }
            })
            .on_key_down(move |e: Event<KeyboardEventData>| {
                if enabled
                    && (e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " "))
                    && let Some(handler) = &on_toggle_key
                {
                    e.stop_propagation();
                    e.prevent_default();
                    handler.call(!checked);
                }
            });

        let thumb_el = rect()
            .position(Position::new_absolute().left(thumb_x).top(thumb_y))
            .width(Size::px(thumb_w))
            .height(Size::px(thumb_h))
            .interactive(Interactive::No)
            .maybe_child((lifted > 0.01).then(|| {
                Glass::new()
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .optical(true)
                    .adaptive(false)
                    .presence(lifted.clamp(0.0, 1.0))
                    .into_element()
            }))
            .child(
                rect()
                    .position(Position::new_absolute().left(0.0).top(0.0))
                    .width(Size::percent(100.0))
                    .height(Size::percent(100.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(Color::from_argb((255.0 * fill) as u8, 255, 255, 255))
                    .shadow(Shadow::new().y(1.0).blur(3.0 + 4.0 * lifted).color(Color::from_argb(
                        (60.0 * fill + 20.0) as u8,
                        0,
                        0,
                        0,
                    ))),
            );
        track = track.child(thumb_el);

        if let Some(text) = &self.label {
            let on_label_toggle = self.on_toggle.clone();
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(theme.spacing.lg)
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled && let Some(handler) = &on_label_toggle {
                        handler.call(!checked);
                    }
                })
                .child(track)
                .child(
                    label()
                        .text(text.clone())
                        .font_size(theme.font_sizes.md)
                        .color(if self.disabled {
                            theme.color(ThemeRole::TextMuted)
                        } else {
                            theme.color(ThemeRole::Text)
                        }),
                )
                .into_element()
        } else {
            track.into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

const SWITCH_WIDTH: f32 = 38.0;
const SWITCH_HEIGHT: f32 = 22.0;
const SWITCH_INSET: f32 = 2.0;
const SWITCH_THUMB_WIDTH: f32 = 22.0;
const SWITCH_THUMB_HEIGHT: f32 = 18.0;
/// The thumb springing across: quick, with the bounce glass's controls have.
const SWITCH_SPRING: SpringSpec = SpringSpec::new(0.32, 0.22);

/// Native Zendia checkbox (`16×16`, `4px` radius, `TextOnAccent` checkmark) matching Zen's settings checkboxes.
#[derive(Clone, PartialEq)]
pub struct KitCheckbox {
    label: Option<String>,
    checked: bool,
    disabled: bool,
    on_toggle: Option<EventHandler<bool>>,
    key: DiffKey,
}

impl KeyExt for KitCheckbox {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl KitCheckbox {
    pub fn new(checked: bool) -> Self {
        Self {
            label: None,
            checked,
            disabled: false,
            on_toggle: None,
            key: DiffKey::None,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_toggle(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_toggle = Some(handler.into());
        self
    }
}

impl Component for KitCheckbox {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let increase_contrast = use_glass_appearance().increase_contrast;
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let feedback_liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let checked = self.checked;

        let accent = theme.rgba(ThemeRole::Accent);
        let rest_bg = if checked { accent.to_color() } else { Color::TRANSPARENT };
        let hover_bg = if checked {
            accent.with_alpha(0.88).to_color()
        } else {
            theme.color(ThemeRole::Hover)
        };
        let pressed_bg = if checked {
            accent.with_alpha(0.78).to_color()
        } else {
            theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color()
        };
        let box_bg = feedback.background(rest_bg, hover_bg, pressed_bg);
        let box_border_col = if checked {
            accent.to_color()
        } else if increase_contrast {
            theme.rgba(ThemeRole::Text).with_alpha(0.65).to_color()
        } else {
            mix_color(
                theme.color(ThemeRole::Border),
                theme.color(ThemeRole::TextMuted),
                feedback.hover_progress(),
            )
        };
        let box_border = focus_ring_border(
            focus() == Focus::Keyboard && enabled,
            &theme,
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(box_border_col),
        );

        let on_toggle_press = self.on_toggle.clone();
        let on_toggle_key = self.on_toggle.clone();

        let checkbox_box = feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift(Corners::Fixed(4.0)))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::CheckBox)
                .a11y_alt(self.label.clone().unwrap_or_else(|| "Checkbox".to_string()))
                .width(Size::px(16.0))
                .height(Size::px(16.0))
                .corner_radius(CornerRadius::new_all(4.0))
                .background(box_bg)
                .border(box_border)
                .opacity(if enabled { 1.0 } else { 0.45 })
                .center()
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled && let Some(handler) = &on_toggle_press {
                        handler.call(!checked);
                    }
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if enabled
                        && (e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " "))
                        && let Some(handler) = &on_toggle_key
                    {
                        e.stop_propagation();
                        e.prevent_default();
                        handler.call(!checked);
                    }
                })
                .maybe_child(checked.then(|| Icon::new("check").size(IconSize::Small).role(ThemeRole::TextOnAccent))),
            Some(feedback),
        );

        if let Some(text) = &self.label {
            let on_label_toggle = self.on_toggle.clone();
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled && let Some(handler) = &on_label_toggle {
                        handler.call(!checked);
                    }
                })
                .child(checkbox_box)
                .child(
                    label()
                        .text(text.clone())
                        .font_size(theme.font_sizes.md)
                        .color(if self.disabled {
                            theme.color(ThemeRole::TextMuted)
                        } else {
                            theme.color(ThemeRole::Text)
                        }),
                )
                .into_element()
        } else {
            checkbox_box.into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Slider styled to Zendia's theme roles, wrapping Freya's [`Slider`] with domain min/max/step mapping.
#[derive(Clone, PartialEq)]
pub struct KitSlider {
    label: Option<String>,
    value: f32,
    min: f32,
    max: f32,
    step: Option<f32>,
    disabled: bool,
    width: Size,
    accent_role: ThemeRole,
    on_change: Option<EventHandler<f32>>,
    key: DiffKey,
}

impl KeyExt for KitSlider {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl KitSlider {
    pub fn new(value: f32) -> Self {
        Self {
            label: None,
            value,
            min: 0.0,
            max: 100.0,
            step: None,
            disabled: false,
            width: Size::fill(),
            accent_role: ThemeRole::Accent,
            on_change: None,
            key: DiffKey::None,
        }
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn range(mut self, min: f32, max: f32) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    pub fn step(mut self, step: Option<f32>) -> Self {
        self.step = step;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn width(mut self, width: Size) -> Self {
        self.width = width;
        self
    }

    pub fn accent_role(mut self, role: ThemeRole) -> Self {
        self.accent_role = role;
        self
    }

    pub fn on_change(mut self, handler: impl Into<EventHandler<f32>>) -> Self {
        self.on_change = Some(handler.into());
        self
    }
}

impl Component for KitSlider {
    fn render(&self) -> impl IntoElement {
        // Liquid glass's slider (glisse's, LiquidGlassMotion.md): its thumb lifts into a glass lens while held, follows
        // the pointer, rubber-bands past the ends and glides on after a throw. Filled with the theme's accent.
        let theme = use_theme();
        let mut tokens = use_glass_tokens();
        let accent = theme.rgba(self.accent_role);
        tokens.fill = crate::ui::liquid_glass::tokens::rgba(
            accent.r as f32,
            accent.g as f32,
            accent.b as f32,
            accent.a as f32 / 255.0,
        );
        use_provide_glass_tokens(tokens);
        let on_change = self.on_change.clone();
        let step = self
            .step
            .unwrap_or(((self.max - self.min) / 100.0).abs().max(f32::EPSILON));

        let slider = GlassSlider::new(self.value)
            .range(self.min, self.max)
            .step(step)
            .disabled(self.disabled)
            .on_change(move |next: f32| {
                if let Some(handler) = &on_change {
                    handler.call(next);
                }
            });

        let opacity = if self.disabled { 0.45 } else { 1.0 };

        if let Some(text) = &self.label {
            rect()
                .width(self.width.clone())
                .spacing(theme.spacing.xs)
                .opacity(opacity)
                .child(
                    label()
                        .text(text.clone())
                        .font_size(theme.font_sizes.sm)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(slider)
                .into_element()
        } else {
            rect()
                .width(self.width.clone())
                .opacity(opacity)
                .child(slider)
                .into_element()
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_normalization_and_stepping_round_trip() {
        assert!((normalize_slider_value(0.5, 0.0, 1.0) - 50.0).abs() < 1e-6);
        assert!((normalize_slider_value(-5.0, 0.0, 10.0) - 0.0).abs() < 1e-6);
        assert!((normalize_slider_value(15.0, 0.0, 10.0) - 100.0).abs() < 1e-6);

        assert!((denormalize_slider_value(50.0, 0.0, 1.0, None) - 0.5).abs() < 1e-5);
        assert!((denormalize_slider_value(37.0, 0.0, 4.0, Some(1.0)) - 1.0).abs() < 1e-5);
        assert!((denormalize_slider_value(63.0, 0.0, 4.0, Some(1.0)) - 3.0).abs() < 1e-5);
        assert_eq!(slider_step_percent(0.0, 4.0, Some(1.0)), Some(25.0));
        assert_eq!(slider_step_percent(5.0, 5.0, Some(1.0)), None);
    }
}
