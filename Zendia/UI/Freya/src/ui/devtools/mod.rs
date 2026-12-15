/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass developer tools surfaces: the DevTools banner under the toolbar, tab performance monitor bar,
//! Task Manager secondary OS window, Compositor Layers inspector secondary OS window, Crash Reports review,
//! WebCompat report review, and Standard Keyboard Shortcuts modal.

pub mod banner;
pub mod compositor_layers;
pub mod dock;
pub mod modals;
pub mod performance_monitor;
pub mod task_manager;

pub use banner::DevToolsBanner;
pub use compositor_layers::{CompositorLayersView, CompositorLayersWindowHost, use_provide_compositor_layers_host};
pub use dock::{DevToolsDockPane, try_use_devtools_session, use_provide_devtools_session};
pub use modals::{
    CrashReportReviewCard, CrashReportsCard, DevToolsModalLayer, DevToolsModalState, ShortcutsCard,
    WebCompatReportCard, use_provide_devtools_modals,
};
pub use performance_monitor::PerformanceMonitorBar;
pub use task_manager::{TaskManagerView, TaskManagerWindowHost, use_provide_task_manager_host};

use crate::ui::kit::{Icon, IconSize, use_interactive_feedback, use_liquid_press};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;

/// Tone for a compact Liquid Glass action button inside DevTools/Crash/Report surfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassActionTone {
    #[default]
    Secondary,
    Primary,
    Danger,
    Ghost,
}

/// Compact Liquid Glass pill button with press lift, hover feedback, and accessible role.
#[derive(Clone, PartialEq)]
pub struct GlassActionButton {
    label: String,
    icon: Option<String>,
    tone: GlassActionTone,
    enabled: bool,
    compact: bool,
    on_press: Option<EventHandler<Event<PressEventData>>>,
    key: DiffKey,
}

impl KeyExt for GlassActionButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl GlassActionButton {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            tone: GlassActionTone::Secondary,
            enabled: true,
            compact: false,
            on_press: None,
            key: DiffKey::None,
        }
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn tone(mut self, tone: GlassActionTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = compact;
        self
    }

    pub fn on_press(mut self, handler: impl Into<EventHandler<Event<PressEventData>>>) -> Self {
        self.on_press = Some(handler.into());
        self
    }
}

impl Component for GlassActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(self.enabled);
        let liquid = use_liquid_press(self.enabled);
        let radius = if self.compact { 7.0 } else { 8.0 };

        let (rest_bg, hover_bg, border_color, text_color, icon_role) = match self.tone {
            GlassActionTone::Primary => {
                let accent = theme.rgba(ThemeRole::Accent);
                (
                    accent.with_alpha(0.92).to_color(),
                    accent.with_alpha(1.0).to_color(),
                    accent.with_alpha(0.45).to_color(),
                    theme.color(ThemeRole::TextOnAccent),
                    ThemeRole::TextOnAccent,
                )
            }
            GlassActionTone::Danger => {
                let err = theme.rgba(ThemeRole::Danger);
                let fg = match theme.scheme {
                    ResolvedScheme::Dark => Color::from_rgb(22, 18, 26),
                    ResolvedScheme::Light => Color::WHITE,
                };
                (
                    err.with_alpha(0.90).to_color(),
                    err.with_alpha(1.0).to_color(),
                    err.with_alpha(0.42).to_color(),
                    fg,
                    ThemeRole::TextOnAccent,
                )
            }
            GlassActionTone::Secondary => match theme.scheme {
                ResolvedScheme::Dark => (
                    Color::from_argb(24, 255, 255, 255),
                    Color::from_argb(42, 255, 255, 255),
                    Color::from_argb(36, 255, 255, 255),
                    theme.color(ThemeRole::Text),
                    ThemeRole::Text,
                ),
                ResolvedScheme::Light => (
                    Color::from_argb(18, 0, 0, 0),
                    Color::from_argb(32, 0, 0, 0),
                    Color::from_argb(28, 0, 0, 0),
                    theme.color(ThemeRole::Text),
                    ThemeRole::Text,
                ),
            },
            GlassActionTone::Ghost => (
                Color::TRANSPARENT,
                theme.color(ThemeRole::Hover),
                Color::TRANSPARENT,
                theme.color(ThemeRole::TextMuted),
                ThemeRole::TextMuted,
            ),
        };

        let bg = if self.enabled {
            fb.background(rest_bg, hover_bg, hover_bg)
        } else {
            rest_bg
        };

        let pad = if self.compact {
            Gaps::new(4.0, 10.0, 4.0, 10.0)
        } else {
            Gaps::new(6.0, 12.0, 6.0, 12.0)
        };
        let font_size = if self.compact { 12.0 } else { 12.5 };
        let on_press = self.on_press.clone();
        let enabled = self.enabled;

        let button = rect()
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(self.label.clone())
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .padding(pad)
            .corner_radius(CornerRadius::new_all(radius))
            .background(bg)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(border_color),
            )
            .opacity(if enabled { 1.0 } else { 0.45 })
            .cursor(if enabled {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(fb.on_pointer_over())
            .on_pointer_out(fb.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if enabled && let Some(handler) = &on_press {
                    handler.call(e);
                }
            })
            .child(liquid.lift(Corners::Fixed(radius)))
            .maybe_child(
                self.icon
                    .as_ref()
                    .map(|name| Icon::new(name.clone()).size(IconSize::Small).role(icon_role)),
            )
            .child(
                label()
                    .text(self.label.clone())
                    .font_size(font_size)
                    .font_weight(FontWeight::MEDIUM)
                    .color(text_color)
                    .max_lines(1),
            );

        liquid.attach(button, Some(fb))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
