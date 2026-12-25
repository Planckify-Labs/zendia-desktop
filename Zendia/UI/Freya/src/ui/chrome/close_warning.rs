/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Liquid Glass confirmation dialog for closing multiple tabs, closing multiple windows, or quitting with `Ctrl+Q`
//! (`browser.tabs.warnOnClose`, `browser.warnOnQuitShortcut`).

use crate::ui::core_view::try_use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{
    Icon, IconSize, KitCheckbox, PopupPresence, mix_color, surface_glass, use_interactive_feedback, use_last_some,
};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, use_glass_appearance};
use crate::ui::theme::{ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::windows::{CloseWarningAction, CloseWarningPrompt};

const CARD_WIDTH: f32 = 432.0;

fn sheet_glass() -> crate::ui::liquid_glass::Glass {
    surface_glass(16.0)
        .clarity(1.0)
        .tune(crate::ui::liquid_glass::GlassTune {
            blur: Some(22.0),
            saturate: Some(1.6),
            rim_shine: Some(0.5),
            ..Default::default()
        })
}

/// Window-level overlay hosting [`CloseWarningCard`] whenever `model.close_warning` targets this window.
#[derive(Clone, PartialEq)]
pub struct CloseWarningOverlay;

impl Component for CloseWarningOverlay {
    fn render(&self) -> impl IntoElement {
        let core = try_use_core();
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;

        let prompt = core.as_ref().and_then(|c| {
            let model = c.read_slices(crate::ui::core_view::SliceMask::OVERLAYS);
            let warning = model.close_warning.clone()?;
            let matches_window = match c.window_id() {
                Some(wid) => warning.window_id == wid,
                None => true,
            };
            matches_window.then_some(warning)
        });
        let shown = use_last_some(&prompt);

        let mut scrim = use_spring_spec(if prompt.is_some() { 1.0 } else { 0.0 }, glass_motion::MORPH_OPEN);
        let mut scrim_target = use_state(|| prompt.is_some());
        if *scrim_target.peek() != prompt.is_some() {
            scrim_target.set(prompt.is_some());
            let spec = if prompt.is_some() {
                glass_motion::MORPH_OPEN
            } else {
                glass_motion::MORPH_CLOSE
            };
            scrim.spec(spec.motion(reduce_motion));
            scrim.set(if prompt.is_some() { 1.0 } else { 0.0 }, false, None);
        }
        let scrim_strength = scrim.value().clamp(0.0, 1.0);

        if shown.is_none() && scrim_strength <= 0.01 {
            return rect().into_element();
        }

        let scrim_alpha = match theme.scheme {
            ResolvedScheme::Dark => 0.48,
            ResolvedScheme::Light => 0.24,
        } * scrim_strength;
        let open = prompt.is_some();

        let card = shown.map(|p| {
            let core_answer = core.clone();
            let card_key = format!("close-warning-{}-{:?}", p.window_id.0, p.kind);
            PopupPresence::centered(open).child(
                CloseWarningCard {
                    prompt: p.clone(),
                    on_answer: Some(EventHandler::new(move |(action, ask_again)| {
                        if let Some(c) = &core_answer {
                            c.invoke_or_log(Command::CloseWarningAnswer { action, ask_again });
                        }
                    })),
                    key: DiffKey::None,
                }
                .key(card_key),
            )
        });

        let core_backdrop = core.clone();
        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .layer(Layer::Overlay)
            .interactive(if open { Interactive::Yes } else { Interactive::No })
            .background(Color::from_argb((scrim_alpha * 255.0).round() as u8, 0, 0, 0))
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .on_mouse_down(move |e: Event<MouseEventData>| {
                e.stop_propagation();
                if open && let Some(c) = &core_backdrop {
                    c.invoke_or_log(Command::CloseWarningAnswer {
                        action: CloseWarningAction::Cancel,
                        ask_again: true,
                    });
                }
            })
            .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
            .on_wheel(|e: Event<WheelEventData>| e.stop_propagation())
            .maybe_child(card)
            .into_element()
    }
}

/// Standalone Liquid Glass card for close-tabs / quit confirmation (also rendered directly in `zendia-gallery`).
#[derive(Clone, PartialEq)]
pub struct CloseWarningCard {
    pub prompt: CloseWarningPrompt,
    pub on_answer: Option<EventHandler<(CloseWarningAction, bool)>>,
    pub key: DiffKey,
}

impl KeyExt for CloseWarningCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl CloseWarningCard {
    pub fn new(prompt: CloseWarningPrompt) -> Self {
        Self {
            prompt,
            on_answer: None,
            key: DiffKey::None,
        }
    }

    pub fn on_answer(mut self, handler: impl Into<EventHandler<(CloseWarningAction, bool)>>) -> Self {
        self.on_answer = Some(handler.into());
        self
    }
}

impl Component for CloseWarningCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut keep_warning = use_state(|| true);
        let cancel_fb = use_interactive_feedback(true);
        let cancel_liquid = use_liquid_press(true);
        let secondary_fb = use_interactive_feedback(true);
        let secondary_liquid = use_liquid_press(true);
        let confirm_fb = use_interactive_feedback(true);
        let confirm_liquid = use_liquid_press(true);

        let title = self.prompt.title();
        let body = match self.prompt.kind {
            zendia_browser_core::windows::CloseWarningKind::CloseWindowTabs { tab_count } => {
                format!("You are about to close {tab_count} open tabs in this window.")
            }
            zendia_browser_core::windows::CloseWarningKind::QuitWindows { window_count } => {
                format!("You are about to close {window_count} open windows and quit Zendia.")
            }
            zendia_browser_core::windows::CloseWarningKind::QuitShortcutSingle => {
                "Confirm quitting Zendia with the keyboard shortcut.".to_string()
            }
            zendia_browser_core::windows::CloseWarningKind::QuitShortcutOrCloseTab => {
                "Choose whether to quit all open windows or close only the current tab.".to_string()
            }
        };
        let checkbox_label = self.prompt.checkbox_label();
        let cancel_label = self.prompt.cancel_button();
        let secondary_label = self.prompt.secondary_button();
        let confirm_label = self.prompt.primary_button();

        let text_color = theme.color(ThemeRole::Text);
        let muted_color = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);
        let accent_hover = mix_color(accent, Color::WHITE, 0.10);
        let accent_active = mix_color(accent, Color::BLACK, 0.12);
        let accent_fg = theme.color(ThemeRole::TextOnAccent);

        let neutral_bg = theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color();
        let neutral_hover = theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color();
        let neutral_active = theme.rgba(ThemeRole::Text).with_alpha(0.20).to_color();
        let neutral_border = theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color();

        let badge_bg = theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color();
        let badge_border = theme.rgba(ThemeRole::Accent).with_alpha(0.30).to_color();

        let on_cancel = self.on_answer.clone();
        let on_secondary = self.on_answer.clone();
        let on_confirm = self.on_answer.clone();

        let cancel_btn = cancel_liquid.attach(
            rect()
                .child(cancel_liquid.lift_in(Corners::Fixed(10.0), Gaps::new(0.0, 0.0, 0.0, 0.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Cancel")
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(neutral_border),
                )
                .background(cancel_fb.background(neutral_bg, neutral_hover, neutral_active))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(cancel_fb.on_pointer_over())
                .on_pointer_out(cancel_fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if let Some(cb) = &on_cancel {
                        cb.call((CloseWarningAction::Cancel, *keep_warning.peek()));
                    }
                })
                .child(
                    label()
                        .text(cancel_label)
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(text_color),
                ),
            Some(cancel_fb),
        );

        let secondary_btn = secondary_label.map(|sec_label| {
            secondary_liquid.attach(
                rect()
                    .child(secondary_liquid.lift_in(Corners::Fixed(10.0), Gaps::new(0.0, 0.0, 0.0, 0.0)))
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(sec_label)
                    .height(Size::px(32.0))
                    .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
                    .corner_radius(CornerRadius::new_all(10.0))
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(neutral_border),
                    )
                    .background(secondary_fb.background(neutral_bg, neutral_hover, neutral_active))
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(secondary_fb.on_pointer_over())
                    .on_pointer_out(secondary_fb.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if let Some(cb) = &on_secondary {
                            cb.call((CloseWarningAction::CloseCurrentTab, *keep_warning.peek()));
                        }
                    })
                    .child(
                        label()
                            .text(sec_label)
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(text_color),
                    ),
                Some(secondary_fb),
            )
        });

        let confirm_btn = confirm_liquid.attach(
            rect()
                .child(confirm_liquid.lift_in(Corners::Fixed(10.0), Gaps::new(0.0, 0.0, 0.0, 0.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(confirm_label.clone())
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 16.0, 0.0, 16.0))
                .corner_radius(CornerRadius::new_all(10.0))
                .background(confirm_fb.background(accent, accent_hover, accent_active))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(confirm_fb.on_pointer_over())
                .on_pointer_out(confirm_fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if let Some(cb) = &on_confirm {
                        cb.call((CloseWarningAction::Confirm, *keep_warning.peek()));
                    }
                })
                .child(
                    label()
                        .text(confirm_label)
                        .font_size(13.0)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(accent_fg),
                ),
            Some(confirm_fb),
        );

        let checkbox_row = rect().width(Size::fill()).padding(Gaps::new(2.0, 0.0, 2.0, 0.0)).child(
            KitCheckbox::new(*keep_warning.read())
                .label(checkbox_label)
                .on_toggle(move |checked| {
                    keep_warning.set(checked);
                }),
        );

        sheet_glass()
            .width(Size::px(CARD_WIDTH))
            .padding(Gaps::new(20.0, 22.0, 18.0, 22.0))
            .child(
                rect()
                    .width(Size::fill())
                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                    .spacing(14.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::Start)
                            .spacing(12.0)
                            .child(
                                rect()
                                    .width(Size::px(34.0))
                                    .height(Size::px(34.0))
                                    .corner_radius(CornerRadius::new_all(10.0))
                                    .background(badge_bg)
                                    .border(
                                        Border::new()
                                            .width(1.0)
                                            .alignment(BorderAlignment::Inner)
                                            .fill(badge_border),
                                    )
                                    .center()
                                    .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Accent)),
                            )
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(5.0)
                                    .child(
                                        label()
                                            .text(title)
                                            .font_size(15.5)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(text_color),
                                    )
                                    .child(label().text(body).font_size(13.0).line_height(1.42).color(muted_color)),
                            ),
                    )
                    .child(checkbox_row)
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(4.0, 0.0, 0.0, 0.0))
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::End)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(cancel_btn)
                            .maybe_child(secondary_btn)
                            .child(confirm_btn),
                    ),
            )
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
