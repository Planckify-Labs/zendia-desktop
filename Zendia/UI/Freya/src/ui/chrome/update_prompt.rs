/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass update prompt doorhanger matching Firefox / old Zendia's `appMenuNotifications.ftl` prompts
//! (`Update available — Download`, `Update available — Update and restart`, manual download, and unsupported system).

use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::{Icon, IconButton, IconSize, surface_glass, use_last_some, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::updater::UpdatePromptKind;

const PROMPT_WIDTH: f32 = 340.0;

/// Window-root floating overlay showing [`UpdatePromptCard`] in the focused browser window whenever the updater
/// surfaces an actionable prompt (`UpdatePromptKind`).
#[derive(Clone, PartialEq)]
pub struct UpdatePromptOverlay;

impl Component for UpdatePromptOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let (prompt, focused) = {
            use crate::ui::core_view::SliceMask;
            let settings_model = core.read_slices(SliceMask::SETTINGS);
            let prompt = settings_model.updater.prompt.clone();
            if prompt.is_none() {
                (None, None)
            } else {
                drop(settings_model);
                let model = core.read_slices(SliceMask::SETTINGS | SliceMask::LAYOUT);
                (model.updater.prompt.clone(), model.focused_window())
            }
        };
        let visible_prompt = if core.window_id().is_none_or(|w| focused == Some(w)) {
            prompt
        } else {
            None
        };
        let shown = use_last_some(&visible_prompt);
        let Some(active) = visible_prompt.or(shown.filter(|_| false)) else {
            return rect().into_element();
        };

        let primary_core = core.clone();
        let dismiss_core = core.clone();
        let active_for_primary = active.clone();

        rect()
            .position(Position::new_absolute().top(54.0).right(16.0))
            .layer(Layer::Overlay)
            .child(
                UpdatePromptCard::new(active)
                    .on_primary(move |_| match &active_for_primary {
                        UpdatePromptKind::Available { .. } => {
                            primary_core.invoke_or_log(Command::AppDownloadUpdate);
                        }
                        UpdatePromptKind::ReadyForRestart { .. } => {
                            primary_core.invoke_or_log(Command::AppRestartToUpdate);
                        }
                        UpdatePromptKind::Manual { url, .. } => {
                            primary_core.invoke_or_log(Command::TabNew {
                                url: Some(url.clone()),
                                after: None,
                                activate: true,
                            });
                            primary_core.invoke_or_log(Command::AppDismissUpdatePrompt);
                        }
                        UpdatePromptKind::Unsupported { details_url } => {
                            if let Some(url) = details_url {
                                primary_core.invoke_or_log(Command::TabNew {
                                    url: Some(url.clone()),
                                    after: None,
                                    activate: true,
                                });
                            }
                            primary_core.invoke_or_log(Command::AppDismissUpdatePrompt);
                        }
                    })
                    .on_dismiss(move |_| {
                        dismiss_core.invoke_or_log(Command::AppDismissUpdatePrompt);
                    })
                    .key("update-prompt-overlay-card"),
            )
            .into_element()
    }
}

/// Reusable Liquid Glass update prompt card (rendered both in [`UpdatePromptOverlay`] and `zendia-gallery`).
#[derive(Clone, PartialEq)]
pub struct UpdatePromptCard {
    pub prompt: UpdatePromptKind,
    pub on_primary: Option<EventHandler<()>>,
    pub on_dismiss: Option<EventHandler<()>>,
    pub key: DiffKey,
}

impl KeyExt for UpdatePromptCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl UpdatePromptCard {
    pub fn new(prompt: UpdatePromptKind) -> Self {
        Self {
            prompt,
            on_primary: None,
            on_dismiss: None,
            key: DiffKey::None,
        }
    }

    pub fn on_primary(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_primary = Some(handler.into());
        self
    }

    pub fn on_dismiss(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_dismiss = Some(handler.into());
        self
    }
}

impl Component for UpdatePromptCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let is_dark = theme.scheme == ResolvedScheme::Dark;

        let primary_fb = use_interactive_feedback(true);
        let dismiss_fb = use_interactive_feedback(true);
        let primary_press = use_liquid_press(true);
        let dismiss_press = use_liquid_press(true);

        let title_fg = theme.color(ThemeRole::Text);
        let muted_fg = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);

        let (icon_name, icon_role, title, body, primary_label): (
            &'static str,
            ThemeRole,
            &'static str,
            String,
            Option<&'static str>,
        ) = match &self.prompt {
            UpdatePromptKind::Available { version } => (
                "update",
                ThemeRole::Accent,
                "Update available",
                format!("Download the latest version of Zendia ({version})."),
                Some("Download"),
            ),
            UpdatePromptKind::ReadyForRestart { version } => (
                "restart",
                ThemeRole::Accent,
                "Update available",
                format!("Get the latest version of Zendia ({version}). Open tabs and windows will be restored."),
                Some("Update and restart"),
            ),
            UpdatePromptKind::Manual { version, .. } => (
                "update",
                ThemeRole::Warning,
                "Update available",
                format!("A new version of Zendia ({version}) is available on the download page."),
                Some("Download"),
            ),
            UpdatePromptKind::Unsupported { details_url } => (
                "warning",
                ThemeRole::Warning,
                "Updates unavailable",
                "You cannot perform further updates on this system.".to_string(),
                details_url.as_ref().map(|_| "Learn more"),
            ),
        };
        let icon_color = theme.color(icon_role);
        let icon_tile_bg = theme.rgba(icon_role).with_alpha(0.16).to_color();

        let on_dismiss_icon = self.on_dismiss.clone();
        let on_dismiss_btn = self.on_dismiss.clone();
        let on_primary_btn = self.on_primary.clone();

        // Hover and press fade on the kit's feedback (`motion::HOVER`), as every other button does.
        let primary_hover = theme.rgba(ThemeRole::Accent).with_alpha(0.88).to_color();
        let primary_bg = primary_fb.background(accent, primary_hover, primary_hover);
        let (dismiss_rest, dismiss_hover) = if is_dark {
            (
                Rgba::from_rgb_alpha(255, 255, 255, 0.08).to_color(),
                Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color(),
            )
        } else {
            (
                Rgba::from_rgb_alpha(0, 0, 0, 0.045).to_color(),
                Rgba::from_rgb_alpha(0, 0, 0, 0.08).to_color(),
            )
        };
        let dismiss_bg = dismiss_fb.background(dismiss_rest, dismiss_hover, dismiss_hover);
        let dismiss_border = if is_dark {
            Rgba::from_rgb_alpha(255, 255, 255, 0.12).to_color()
        } else {
            Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color()
        };

        let btn_pad = Gaps::new(6.0, 12.0, 6.0, 12.0);
        let dismiss_button = dismiss_press.attach(
            rect()
                .child(dismiss_press.lift_in(Corners::Fixed(8.0), btn_pad))
                .padding(btn_pad)
                .corner_radius(CornerRadius::new_all(8.0))
                .background(dismiss_bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(dismiss_border),
                )
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(dismiss_fb.on_pointer_over())
                .on_pointer_out(dismiss_fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if let Some(cb) = &on_dismiss_btn {
                        cb.call(());
                    }
                })
                .child(
                    label()
                        .text("Dismiss")
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(title_fg),
                ),
            Some(dismiss_fb),
        );

        let primary_button = primary_label.map(|lbl| {
            primary_press.attach(
                rect()
                    .child(primary_press.lift_in(Corners::Fixed(8.0), btn_pad))
                    .padding(btn_pad)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(primary_bg)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(primary_fb.on_pointer_over())
                    .on_pointer_out(primary_fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if let Some(cb) = &on_primary_btn {
                            cb.call(());
                        }
                    })
                    .child(
                        label()
                            .text(lbl)
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::TextOnAccent)),
                    ),
                Some(primary_fb),
            )
        });

        surface_glass(16.0).child(
            rect()
                .a11y_role(AccessibilityRole::Alert)
                .a11y_alt(title)
                .width(Size::px(PROMPT_WIDTH))
                .padding(Gaps::new(14.0, 16.0, 14.0, 16.0))
                .spacing(12.0)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::start())
                        .spacing(10.0)
                        .child(
                            rect()
                                .width(Size::px(32.0))
                                .height(Size::px(32.0))
                                .corner_radius(CornerRadius::new_all(9.0))
                                .background(icon_tile_bg)
                                .center()
                                .child(Icon::new(icon_name).size(IconSize::Regular).color(icon_color)),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(3.0)
                                .child(
                                    label()
                                        .text(title)
                                        .font_size(13.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(title_fg),
                                )
                                .child(label().text(body).font_size(12.0).color(muted_fg)),
                        )
                        .child(
                            IconButton::new("close", "Dismiss")
                                .tooltip("Dismiss")
                                .on_press(move |_| {
                                    if let Some(cb) = &on_dismiss_icon {
                                        cb.call(());
                                    }
                                })
                                .key("update-prompt-close-icon"),
                        ),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .spacing(8.0)
                        .child(dismiss_button)
                        .maybe_child(primary_button),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
