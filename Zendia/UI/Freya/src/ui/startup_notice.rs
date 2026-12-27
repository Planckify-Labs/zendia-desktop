/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The one window of a launch that has no browser window to show: Zendia is running but stuck, could not start, or
//! stopped on an error.

use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, mix_color, surface_glass, use_interactive_feedback, use_surface_theme};
use crate::ui::liquid_glass::{Corners, GlassTokens, use_provide_glass_tokens};
use crate::ui::theme::{ResolvedTheme, ThemeRole, use_provide_theme_state, use_theme};
use freya::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zendia_browser_core::model::ThemeSettings;

const CARD_WIDTH: f32 = 432.0;
const WINDOW_SIZE: (f64, f64) = (480.0, 256.0);
/// Errors come from anywhere, and the window does not grow with them.
const MAXIMUM_BODY_LENGTH: usize = 320;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupNotice {
    pub title: String,
    pub body: String,
    /// Closes the notice and changes nothing.
    pub dismiss: String,
    /// What the notice offers to do.
    pub confirm: Option<String>,
}

impl StartupNotice {
    /// Another Zendia has the profile and does not answer.
    pub fn unresponsive() -> Self {
        Self {
            title: "Zendia is already running, but it is not responding".into(),
            body: "To open Zendia, the one that is running must be closed first. What its pages have not saved will \
                   be lost."
                .into(),
            dismiss: "Cancel".into(),
            confirm: Some("Close and Reopen".into()),
        }
    }

    pub fn failed_to_start(error: &str) -> Self {
        Self {
            title: "Zendia could not start".into(),
            body: shortened(error),
            dismiss: "Close".into(),
            confirm: None,
        }
    }

    pub fn crashed(error: &str) -> Self {
        Self {
            title: "Zendia stopped because of an error".into(),
            body: shortened(error),
            dismiss: "Close".into(),
            confirm: Some("Reopen Zendia".into()),
        }
    }
}

fn shortened(text: &str) -> String {
    let text = text.trim();
    match text.char_indices().nth(MAXIMUM_BODY_LENGTH) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_string(),
    }
}

/// Whether there is a screen to show a notice on.
pub fn can_show() -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        return true;
    }
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// Shows `notice` in a window of its own until the user answers. Returns whether the user confirmed. The notice also
/// goes away, unconfirmed, once `is_settled` says that there is nothing left to ask.
///
/// This takes the process's only event loop, so the process cannot open a browser window afterwards.
pub fn show(notice: StartupNotice, is_settled: impl Fn() -> bool + Send + 'static) -> bool {
    let confirmed = Arc::new(AtomicBool::new(false));
    let window = crate::ui::identity::window_config(StartupNoticeApp {
        notice,
        confirmed: Arc::clone(&confirmed),
        is_settled: Arc::new(Mutex::new(Box::new(is_settled))),
    })
    .with_title("Zendia")
    .with_size(WINDOW_SIZE.0, WINDOW_SIZE.1)
    .with_resizable(false)
    .with_transparency(false)
    .with_background(Color::from_rgb(0x1e, 0x20, 0x30))
    .with_on_close(|_, _| CloseDecision::Close);

    // NB: A panic here must not lead to another notice.
    launch(
        LaunchConfig::new()
            .with_window(window)
            .with_panic_handler(|error| eprintln!("zendia: could not show a notice: {error}")),
    );
    confirmed.load(Ordering::Relaxed)
}

struct StartupNoticeApp {
    notice: StartupNotice,
    confirmed: Arc<AtomicBool>,
    is_settled: Arc<Mutex<Box<dyn Fn() -> bool + Send>>>,
}

impl App for StartupNoticeApp {
    fn render(&self) -> impl IntoElement {
        let preferred = Platform::get().current_window().preferred_theme;
        let theme = use_state(|| {
            let system_is_dark = matches!(*preferred.peek(), PreferredTheme::Dark);
            ResolvedTheme::resolve(&ThemeSettings::default(), system_is_dark)
        });
        use_provide_theme_state(theme);
        let resolved = theme.read().clone();
        let is_dark = resolved.scheme.is_dark();
        use_provide_glass_tokens(if is_dark { GlassTokens::DARK } else { GlassTokens::LIGHT });

        let is_settled = Arc::clone(&self.is_settled);
        use_hook(move || {
            spawn(async move {
                loop {
                    timer(Duration::from_millis(250)).await;
                    if (is_settled.lock().unwrap_or_else(|error| error.into_inner()))() {
                        Platform::get().exit();
                        break;
                    }
                }
            });
        });

        let glow = |color: Color, size: f32| {
            rect()
                .width(Size::px(size))
                .height(Size::px(size))
                .corner_radius(CornerRadius::new_all(size / 2.0))
                .background(color)
        };
        let accent = resolved
            .rgba(ThemeRole::Accent)
            .with_alpha(if is_dark { 0.14 } else { 0.12 });
        let purple = resolved.palette.purple.with_alpha(if is_dark { 0.14 } else { 0.10 });
        let confirmed = Arc::clone(&self.confirmed);
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .background(resolved.color(ThemeRole::Surface))
            .child(glow(accent.to_color(), 260.0).position(Position::new_absolute().left(-80.0).top(-90.0)))
            .child(glow(purple.to_color(), 280.0).position(Position::new_absolute().right(-70.0).bottom(-110.0)))
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::fill())
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .child(StartupNoticeCard::new(self.notice.clone()).on_answer(move |answer| {
                        confirmed.store(answer, Ordering::Relaxed);
                        Platform::get().exit();
                    })),
            )
    }
}

/// The notice itself, which the gallery shows too. Answers whether the user confirmed.
#[derive(Clone, PartialEq)]
pub struct StartupNoticeCard {
    notice: StartupNotice,
    on_answer: Option<EventHandler<bool>>,
}

impl StartupNoticeCard {
    pub fn new(notice: StartupNotice) -> Self {
        Self {
            notice,
            on_answer: None,
        }
    }

    pub fn on_answer(mut self, handler: impl Into<EventHandler<bool>>) -> Self {
        self.on_answer = Some(handler.into());
        self
    }
}

impl Component for StartupNoticeCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let button = |label: &str, is_primary: bool, answer: bool| NoticeButton {
            label: label.to_string(),
            is_primary,
            // NB: Within the glass, the accent is an ink that reads on it, and not a fill.
            accent: theme.color(ThemeRole::Accent),
            text_on_accent: theme.color(ThemeRole::TextOnAccent),
            answer,
            on_answer: self.on_answer.clone(),
        };
        let badge = rect()
            .width(Size::px(34.0))
            .height(Size::px(34.0))
            .corner_radius(CornerRadius::new_all(10.0))
            .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.rgba(ThemeRole::Accent).with_alpha(0.30).to_color()),
            )
            .center()
            .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Accent));
        let text = rect()
            .width(Size::flex(1.0))
            .spacing(5.0)
            .child(
                label()
                    .text(self.notice.title.clone())
                    .font_size(15.5)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                label()
                    .text(self.notice.body.clone())
                    .font_size(13.0)
                    .line_height(1.42)
                    .max_lines(6)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::TextMuted)),
            );
        let buttons = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(button(&self.notice.dismiss, self.notice.confirm.is_none(), false))
            .maybe_child(self.notice.confirm.as_deref().map(|label| button(label, true, true)));

        surface_glass(16.0)
            .clarity(1.0)
            .width(Size::px(CARD_WIDTH))
            .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(18.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::Start)
                            .spacing(12.0)
                            .child(badge)
                            .child(text),
                    )
                    .child(buttons),
            )
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct NoticeButton {
    label: String,
    is_primary: bool,
    accent: Color,
    text_on_accent: Color,
    answer: bool,
    on_answer: Option<EventHandler<bool>>,
}

impl Component for NoticeButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let neutral = |alpha: f32| theme.rgba(ThemeRole::Text).with_alpha(alpha).to_color();
        let accent = self.accent;
        let (background, text_color, weight, border) = if self.is_primary {
            (
                feedback.background(
                    accent,
                    mix_color(accent, Color::WHITE, 0.10),
                    mix_color(accent, Color::BLACK, 0.12),
                ),
                self.text_on_accent,
                FontWeight::SEMI_BOLD,
                Color::TRANSPARENT,
            )
        } else {
            (
                feedback.background(neutral(0.08), neutral(0.14), neutral(0.20)),
                theme.color(ThemeRole::Text),
                FontWeight::MEDIUM,
                neutral(0.14),
            )
        };
        let (answer, on_answer) = (self.answer, self.on_answer.clone());
        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(10.0), Gaps::new(0.0, 0.0, 0.0, 0.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
                .background(background)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |event: Event<PressEventData>| {
                    event.stop_propagation();
                    if let Some(on_answer) = &on_answer {
                        on_answer.call(answer);
                    }
                })
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(13.0)
                        .font_weight(weight)
                        .color(text_color),
                ),
            Some(feedback),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_errors_are_cut_between_characters() {
        assert_eq!(shortened("  short \n"), "short");
        let long = "é".repeat(MAXIMUM_BODY_LENGTH + 5);
        let cut = shortened(&long);
        assert_eq!(cut.chars().count(), MAXIMUM_BODY_LENGTH + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn only_notices_with_something_to_do_offer_it() {
        assert!(StartupNotice::unresponsive().confirm.is_some());
        assert!(StartupNotice::crashed("error").confirm.is_some());
        assert!(StartupNotice::failed_to_start("error").confirm.is_none());
    }
}
