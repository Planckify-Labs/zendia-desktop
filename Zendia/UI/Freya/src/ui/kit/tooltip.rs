/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Delayed floating tooltip with optional shortcut badge, clamped inside the window and painted above page content.

use crate::ui::chrome::menus::AnchorRect;
use crate::ui::kit::popup_presence::{PopupHorizontalAlign, anchor_popup_origin};
use crate::ui::liquid_glass::{Glass, GlassVariant};
use crate::ui::theme::{ResolvedScheme, Rgba, TOOLTIP_OVERLAY_LEVEL, ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;

/// Splits a trailing parenthesized shortcut hint (e.g. `"Reload (Ctrl+R)"` -> `("Reload", Some("Ctrl+R"))`) when
/// callers pass a combined tooltip string without an explicit `.shortcut(...)`.
pub fn split_tooltip_shortcut(raw: &str) -> (&str, Option<&str>) {
    let trimmed = raw.trim();
    if let Some(open) = trimmed.rfind(" (")
        && trimmed.ends_with(')')
    {
        let label = trimmed[..open].trim_end();
        let inner = &trimmed[open + 2..trimmed.len() - 1];
        let looks_like_shortcut = !inner.is_empty()
            && inner.len() <= 24
            && !label.is_empty()
            && (inner.contains('+')
                || inner.contains('<')
                || inner.starts_with("Ctrl")
                || inner.starts_with("Alt")
                || inner.starts_with("Shift")
                || inner.eq_ignore_ascii_case("Esc")
                || inner.eq_ignore_ascii_case("Tab")
                || (inner.starts_with('F') && inner[1..].chars().all(|c| c.is_ascii_digit())));
        if looks_like_shortcut {
            return (label, Some(inner));
        }
    }
    (trimmed, None)
}

/// Maximum tooltip card width before wrapping onto additional lines.
const TOOLTIP_MAX_WIDTH: f32 = 340.0;

/// Estimates tooltip `(width, height)` for window-edge clamping before layout measurement.
pub fn estimate_tooltip_size(text: &str, shortcut: Option<&str>) -> (f32, f32) {
    let shortcut_w = shortcut.map_or(0.0, |s| s.chars().count() as f32 * 6.4 + 18.0);
    let usable = (TOOLTIP_MAX_WIDTH - 20.0).max(80.0);
    let mut max_line_w = 0.0_f32;
    let mut total_lines = 0.0_f32;
    for part in text.split('\n') {
        let line_w = part.chars().count() as f32 * 6.8;
        max_line_w = max_line_w.max(line_w);
        if shortcut.is_none() && line_w + 20.0 > TOOLTIP_MAX_WIDTH {
            total_lines += (line_w / usable).ceil().max(1.0);
        } else {
            total_lines += 1.0;
        }
    }
    let raw_width = max_line_w + shortcut_w + 20.0;
    let width = raw_width.clamp(48.0, TOOLTIP_MAX_WIDTH);
    let lines = total_lines.clamp(1.0, 4.0);
    let height = 12.0 + lines * 16.0;
    (width, height)
}

/// Context: an area tooltips must not cover, such as an open popover. Controls inside it keep their own tooltips.
#[derive(Clone, Copy, PartialEq)]
pub struct TooltipKeepClear(pub State<Option<AnchorRect>>);

/// Whether a `card` sized tooltip of the control at `anchor` would land on `area` from outside it.
fn tooltip_covers(area: AnchorRect, anchor: AnchorRect, card: AnchorRect) -> bool {
    let center = (anchor.x + anchor.width * 0.5, anchor.y + anchor.height * 0.5);
    let own = (area.x..=area.x + area.width).contains(&center.0) && (area.y..=area.y + area.height).contains(&center.1);
    !own && card.x < area.x + area.width
        && area.x < card.x + card.width
        && card.y < area.y + area.height
        && area.y < card.y + card.height
}

/// Wraps a control and displays a delayed floating tooltip (with optional shortcut hint) on pointer hover.
///
/// The tooltip floats at [`TOOLTIP_OVERLAY_LEVEL`], clamps inside window bounds, flips above controls near the bottom
/// edge (or opens beside the control when [`KitTooltip::beside`] is set), hides immediately on pointer leave or click,
/// and stops redrawing once hidden.
#[derive(Clone, PartialEq)]
pub struct KitTooltip {
    text: String,
    shortcut: Option<String>,
    delay: Duration,
    enabled: bool,
    /// The keyboard cursor rests on the control.
    pointed: bool,
    fill_width: bool,
    /// Places the tooltip horizontally beside the control (like sidebar popovers) instead of below/above it.
    beside: bool,
    children: Vec<Element>,
    key: DiffKey,
}

impl KeyExt for KitTooltip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ChildrenExt for KitTooltip {
    fn children_mut(&mut self) -> &mut Vec<Element> {
        &mut self.children
    }
}

impl KitTooltip {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            delay: motion::TOOLTIP_DELAY,
            enabled: true,
            pointed: false,
            fill_width: false,
            beside: false,
            children: Vec::new(),
            key: DiffKey::None,
        }
    }

    /// Places the tooltip beside the control (left or right depending on available space, like sidebar popovers)
    /// instead of below/above it so vertical rail neighbors stay unobstructed.
    pub fn beside(mut self, beside: bool) -> Self {
        self.beside = beside;
        self
    }

    /// Sets an explicit shortcut hint displayed beside the tooltip text (e.g. `"Ctrl+R"`).
    pub fn shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Sets an optional shortcut hint.
    pub fn maybe_shortcut(mut self, shortcut: Option<String>) -> Self {
        self.shortcut = shortcut;
        self
    }

    /// Overrides the hover delay before showing (defaults to [`motion::TOOLTIP_DELAY`]).
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Disables showing the tooltip (e.g. while a menu anchored to this button is already open).
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Shows the tooltip as if hovered while a keyboard cursor rests on the control.
    pub fn pointed(mut self, pointed: bool) -> Self {
        self.pointed = pointed;
        self
    }

    /// Sizes the tooltip wrapper to [`Size::fill()`] horizontally (required when wrapping full-width rows or tiles).
    pub fn fill_width(mut self, fill: bool) -> Self {
        self.fill_width = fill;
        self
    }
}

impl Component for KitTooltip {
    fn render(&self) -> impl IntoElement {
        let _theme = use_theme();
        let mut anchor = use_state(|| None::<AnchorRect>);
        let mut shown = use_state(|| false);
        let mut delay_task = use_state(|| None::<TaskHandle>);

        use_drop(move || {
            let handle = delay_task.try_write().and_then(|mut guard| guard.take());
            if let Some(handle) = handle {
                handle.cancel();
            }
        });

        if !self.enabled && *shown.peek() {
            if let Some(handle) = delay_task.write().take() {
                handle.cancel();
            }
            shown.set(false);
        }

        let delay = self.delay;
        use_side_effect_with_deps(&(self.pointed && self.enabled), move |&pointed| {
            if let Some(handle) = delay_task.write().take() {
                handle.cancel();
            }
            if pointed {
                let task = spawn(async move {
                    timer(delay).await;
                    shown.set_if_modified(true);
                });
                delay_task.set(Some(task));
            } else {
                shown.set_if_modified(false);
            }
        });

        let visible_target = self.enabled && *shown.read();
        let fade = use_animation_with_dependencies(&visible_target, move |conf, open| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *open { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::TOOLTIP_FADE)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });

        let opacity = fade.get().value().clamp(0.0, 1.0);
        let enabled = self.enabled;

        let (label_text, derived_shortcut) = split_tooltip_shortcut(&self.text);
        let shortcut = self.shortcut.as_deref().or(derived_shortcut);

        let keep_clear = use_hook(try_consume_context::<TooltipKeepClear>);

        let popup = (opacity > 0.01 && !label_text.is_empty()).then(|| {
            (*anchor.read()).and_then(|rect_anchor| {
                let root_size = *Platform::get().current_window().root_size.read();
                let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
                let est = estimate_tooltip_size(label_text, shortcut);
                // Give the global overlay an explicit width of `TOOLTIP_MAX_WIDTH` so Torin never constrains an
                // auto-sized tooltip to a narrow parent's width (e.g. a 38px collapsed sidebar tab icon), and align
                // the inner auto-sized Glass card to the edge or center on frame 0 without clamping drift.
                let slot_w = TOOLTIP_MAX_WIDTH.min((window_size.0 - 16.0).max(80.0));
                let (slot_x, slot_y, h_align, enter_dx, enter_dy) = if self.beside {
                    let gap = 10.0;
                    let anchor_right = rect_anchor.x + rect_anchor.width;
                    let (sx, align, dx) = if anchor_right + gap + slot_w <= window_size.0 - 8.0 {
                        (anchor_right + gap, Alignment::Start, -3.0)
                    } else if rect_anchor.x - gap - slot_w >= 8.0 {
                        (rect_anchor.x - gap - slot_w, Alignment::End, 3.0)
                    } else if anchor_right + gap <= window_size.0 - 8.0 {
                        ((window_size.0 - slot_w - 8.0).max(8.0), Alignment::End, 3.0)
                    } else {
                        (8.0, Alignment::Start, -3.0)
                    };
                    let sy = (rect_anchor.y + (rect_anchor.height - est.1) * 0.5)
                        .clamp(8.0, (window_size.1 - est.1 - 8.0).max(8.0));
                    (sx, sy, align, dx, 0.0)
                } else {
                    let center_x = rect_anchor.x + rect_anchor.width * 0.5;
                    let (sx, align) = if center_x + slot_w * 0.5 > window_size.0 - 8.0 {
                        ((window_size.0 - slot_w - 8.0).max(8.0), Alignment::End)
                    } else if center_x - slot_w * 0.5 < 8.0 {
                        (8.0, Alignment::Start)
                    } else {
                        (center_x - slot_w * 0.5, Alignment::center())
                    };
                    let (_, sy) =
                        anchor_popup_origin(rect_anchor, est, window_size, PopupHorizontalAlign::Start, 6.0, 8.0);
                    (sx, sy, align, 0.0, 3.0)
                };

                let card_x = if h_align == Alignment::Start {
                    slot_x
                } else if h_align == Alignment::End {
                    slot_x + slot_w - est.0
                } else {
                    slot_x + (slot_w - est.0) * 0.5
                };
                let card = AnchorRect {
                    x: card_x,
                    y: slot_y,
                    width: est.0,
                    height: est.1,
                };
                if let Some(TooltipKeepClear(area)) = keep_clear
                    && let Some(area) = *area.read()
                    && tooltip_covers(area, rect_anchor, card)
                {
                    return None;
                }

                // Small liquid glass (LiquidGlassEverywhere.md): it materializes rather than fading, flips light and
                // dark with what's behind it, and its text (taking the glass's colour) flips with it.
                let text_el = if shortcut.is_none() && (est.1 > 30.0 || label_text.contains('\n')) {
                    label()
                        .text(label_text.to_string())
                        .max_width(Size::px(slot_w - 18.0))
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .max_lines(4)
                } else {
                    label()
                        .text(label_text.to_string())
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .max_lines(1)
                };

                Some(
                    rect()
                        .layer(Layer::OverlayLevel(TOOLTIP_OVERLAY_LEVEL))
                        .position(
                            Position::new_global()
                                .left(slot_x + (1.0 - opacity) * enter_dx)
                                .top(slot_y + (1.0 - opacity) * enter_dy),
                        )
                        .width(Size::px(slot_w))
                        .cross_align(h_align)
                        .interactive(Interactive::No)
                        .child(
                            Glass::new()
                                .variant(GlassVariant::Regular)
                                .corner_radius(8.0)
                                .presence(opacity)
                                .padding(Gaps::new(5.0, 9.0, 5.0, 9.0))
                                .child(
                                    rect()
                                        .max_width(Size::px(slot_w - 18.0))
                                        .spacing(7.0)
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .child(text_el)
                                        .maybe_child(shortcut.map(|sc| {
                                            rect()
                                                .padding(Gaps::new(1.0, 5.0, 1.0, 5.0))
                                                .corner_radius(CornerRadius::new_all(4.0))
                                                .background(Color::from_argb(40, 128, 128, 136))
                                                .child(
                                                    label()
                                                        .text(sc.to_string())
                                                        .font_size(11.0)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .opacity(0.75)
                                                        .max_lines(1),
                                                )
                                        })),
                                ),
                        ),
                )
            })
        });

        let mut wrapper = rect()
            .on_sized(move |e: Event<SizedEventData>| anchor.set_if_modified(Some(AnchorRect::from_area(e.area))))
            .on_pointer_over(move |_| {
                if !enabled || *shown.peek() || delay_task.peek().is_some() {
                    return;
                }
                let task = spawn(async move {
                    timer(delay).await;
                    shown.set_if_modified(true);
                });
                delay_task.set(Some(task));
            })
            .on_pointer_out(move |_| {
                if let Some(handle) = delay_task.write().take() {
                    handle.cancel();
                }
                shown.set_if_modified(false);
            })
            .on_pointer_down(move |_| {
                if let Some(handle) = delay_task.write().take() {
                    handle.cancel();
                }
                shown.set_if_modified(false);
            })
            .children(self.children.clone())
            .maybe_child(popup.flatten());
        if self.fill_width {
            wrapper = wrapper.width(Size::fill());
        }
        wrapper
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_covers_only_from_outside_the_kept_area() {
        let rect = |x, y, width, height| AnchorRect { x, y, width, height };
        let popover = rect(100.0, 100.0, 200.0, 200.0);
        let rail_row = rect(320.0, 150.0, 38.0, 36.0);
        assert!(tooltip_covers(popover, rail_row, rect(250.0, 190.0, 100.0, 28.0)));
        assert!(!tooltip_covers(popover, rail_row, rect(320.0, 190.0, 100.0, 28.0)));
        let own_tile = rect(120.0, 150.0, 56.0, 46.0);
        assert!(!tooltip_covers(popover, own_tile, rect(120.0, 200.0, 100.0, 28.0)));
    }

    #[test]
    fn split_tooltip_shortcut_extracts_trailing_shortcut_only() {
        assert_eq!(split_tooltip_shortcut("Reload (Ctrl+R)"), ("Reload", Some("Ctrl+R")));
        assert_eq!(
            split_tooltip_shortcut("All agents (<leader>aA)"),
            ("All agents", Some("<leader>aA"))
        );
        assert_eq!(split_tooltip_shortcut("Close (Esc)"), ("Close", Some("Esc")));
        assert_eq!(
            split_tooltip_shortcut("Your name (optional)"),
            ("Your name (optional)", None)
        );
        assert_eq!(split_tooltip_shortcut("Back"), ("Back", None));
    }

    #[test]
    fn estimate_tooltip_size_wraps_long_descriptions_within_max_width() {
        let (short_w, short_h) = estimate_tooltip_size("Reload Page", Some("F5"));
        assert!(short_w < TOOLTIP_MAX_WIDTH);
        assert_eq!(short_h, 28.0);

        let (long_w, long_h) = estimate_tooltip_size(
            "Side by side with the tab: no room beside this tab, so it floats for now",
            None,
        );
        assert_eq!(long_w, TOOLTIP_MAX_WIDTH);
        assert!(long_h > 28.0);
    }
}
