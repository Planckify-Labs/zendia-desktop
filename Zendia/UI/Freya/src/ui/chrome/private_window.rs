/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Private Window Liquid Glass chrome indicator pill and calm new-tab surface.
//!
//! Styled in Zendia's own frosted obsidian-slate / silver-mist glass palette — distinct from normal spaces without
//! using Firefox's purple look.

use crate::ui::kit::{Icon, IconSize, KitTooltip, surface_glass};
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;

/// Compact Liquid Glass indicator pill shown in the toolbar or sidebar of a Private Window.
#[derive(Clone, PartialEq)]
pub struct PrivateWindowBadge {
    pub compact: bool,
}

impl PrivateWindowBadge {
    pub fn new() -> Self {
        Self { compact: false }
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }
}

impl Default for PrivateWindowBadge {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for PrivateWindowBadge {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (pill_bg, pill_border, fg_color) = match theme.scheme {
            ResolvedScheme::Dark => (
                Rgba::from_rgb_alpha(132, 168, 214, 0.16).to_color(),
                Rgba::from_rgb_alpha(178, 206, 240, 0.28).to_color(),
                Rgba::rgb(218, 232, 248).to_color(),
            ),
            ResolvedScheme::Light => (
                Rgba::from_rgb_alpha(38, 68, 108, 0.11).to_color(),
                Rgba::from_rgb_alpha(38, 68, 108, 0.22).to_color(),
                Rgba::rgb(30, 52, 82).to_color(),
            ),
        };

        let pill = rect()
            .a11y_role(AccessibilityRole::Status)
            .a11y_alt("Private Window")
            .height(Size::px(if self.compact { 22.0 } else { 24.0 }))
            .padding(Gaps::new(
                0.0,
                if self.compact { 7.0 } else { 9.0 },
                0.0,
                if self.compact { 6.0 } else { 8.0 },
            ))
            .corner_radius(CornerRadius::new_all(999.0))
            .background(pill_bg)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(pill_border),
            )
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(5.0)
            .child(Icon::new("private-window").size(IconSize::Small).color(fg_color))
            .maybe_child((!self.compact).then(|| {
                label()
                    .text("Private")
                    .font_size(11.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(fg_color)
            }));

        KitTooltip::new("Private Window — history, cookies, and session are not saved")
            .child(pill)
            .into_element()
    }
}

/// Calm Liquid Glass empty/start surface shown on blank tabs inside a Private Window.
#[derive(Clone, PartialEq)]
pub struct PrivateWindowEmptySurface;

impl Component for PrivateWindowEmptySurface {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let (emblem_bg, emblem_border, emblem_fg, chip_bg, chip_border, chip_fg) = match theme.scheme {
            ResolvedScheme::Dark => (
                Rgba::from_rgb_alpha(138, 174, 220, 0.16).to_color(),
                Rgba::from_rgb_alpha(186, 212, 244, 0.26).to_color(),
                Rgba::rgb(220, 234, 250).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.07).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color(),
                Rgba::rgb(196, 208, 224).to_color(),
            ),
            ResolvedScheme::Light => (
                Rgba::from_rgb_alpha(38, 68, 108, 0.10).to_color(),
                Rgba::from_rgb_alpha(38, 68, 108, 0.22).to_color(),
                Rgba::rgb(28, 52, 84).to_color(),
                Rgba::from_rgb_alpha(20, 36, 58, 0.06).to_color(),
                Rgba::from_rgb_alpha(20, 36, 58, 0.12).to_color(),
                Rgba::rgb(46, 62, 84).to_color(),
            ),
        };

        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .padding(Gaps::new(24.0, 24.0, 24.0, 24.0))
            .interactive(Interactive::No)
            .child(
                surface_glass(20.0)
                    .clarity(0.95)
                    .width(Size::px(440.0))
                    .padding(Gaps::new(28.0, 28.0, 26.0, 28.0))
                    .child(
                        rect()
                            .width(Size::fill())
                            .cross_align(Alignment::center())
                            .spacing(14.0)
                            .child(
                                rect()
                                    .width(Size::px(52.0))
                                    .height(Size::px(52.0))
                                    .corner_radius(CornerRadius::new_all(16.0))
                                    .background(emblem_bg)
                                    .border(
                                        Border::new()
                                            .width(1.0)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(emblem_border),
                                    )
                                    .center()
                                    .child(Icon::new("private-window").size(IconSize::Large).color(emblem_fg)),
                            )
                            .child(
                                label()
                                    .text("Private Window")
                                    .font_size(20.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(text),
                            )
                            .child(
                                label()
                                    .text(
                                        "Pages you view here stay out of your history, saved session, passwords, and form history. Closing your last private window clears all private cookies and site data.",
                                    )
                                    .font_size(13.0)
                                    .line_height(1.5)
                                    .text_align(TextAlign::Center)
                                    .color(muted),
                            )
                            .child(
                                rect()
                                    .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .background(chip_bg)
                                    .border(
                                        Border::new()
                                            .width(1.0)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(chip_border),
                                    )
                                    .child(
                                        label()
                                            .text("Press Ctrl+L to search or enter an address")
                                            .font_size(11.5)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(chip_fg),
                                    ),
                            ),
                    ),
            )
            .into_element()
    }
}
