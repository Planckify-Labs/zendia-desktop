/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The passkey prompt: the glass card that grows out of the address bar's passkey button while a page signs in with
//! a passkey or creates one (WebAuthn). It walks the ceremony's steps as the engine asks them: choose a passkey or
//! where to keep one, touch a security key or scan a QR code with a phone, give a PIN; and tells the user when the
//! ceremony cannot go on. Escape or Cancel ends the ceremony; a press outside folds the card into its button.

use crate::ui::chrome::address_bar::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{Icon, IconSize, PopupContent, mix_color, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::animation::*;
use freya::engine::prelude::{Color as SkColor, Paint, PaintStyle, Point as SkPoint, Rect as SkRect};
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::passkeys::{OPTIONS_SHOWN_AT_ONCE, PasskeyPrompt, PasskeyPromptAction, PasskeyStep, QrCode};

const WIDTH: f32 = 352.0;
const ROW_HEIGHT: f32 = 38.0;
const QR_SIDE: f32 = 208.0;
const QR_QUIET_ZONE: usize = 4;

#[derive(Clone, PartialEq)]
pub struct PasskeyPromptOverlay;

impl Component for PasskeyPromptOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let mut ever_opened = use_state(|| false);
        let mut card_height = use_state(|| None::<f32>);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;
        let prompt: Option<PasskeyPrompt> = {
            use crate::ui::core_view::SliceMask;
            let ov = core.read_slices(SliceMask::OVERLAYS);
            if ov.passkey_prompts.is_empty() {
                None
            } else {
                drop(ov);
                let model = core.read_slices(SliceMask::OVERLAYS | SliceMask::TABS);
                model
                    .active_tab
                    .and_then(|tab| model.passkey_prompts.get(&tab))
                    .filter(|prompt| prompt.open)
                    .cloned()
            }
        };
        if prompt.is_some() && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if prompt.is_none() && !*ever_opened.peek() {
            return rect().into_element();
        }
        let anchor = *state.passkey_anchor.read();
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let height = card_height.read().unwrap_or(200.0);
        let origin = compute_site_panel_origin(anchor, (WIDTH, height), window_size);
        let tab_id = prompt.as_ref().map(|p| p.tab_id);
        let is_message = prompt.as_ref().is_some_and(PasskeyPrompt::is_message);
        let seq = prompt.as_ref().map_or(0, |p| p.seq);

        let leave_core = core.clone();
        let leave = move || {
            leave_core.invoke_or_log(Command::PasskeyPromptAnswer {
                tab_id,
                action: PasskeyPromptAction::Leave,
            });
        };
        let leave_on_escape = leave.clone();
        let fold_core = core.clone();
        let on_outside = move || {
            // A message has nothing to come back to: a press outside closes it.
            if is_message {
                leave();
            } else {
                fold_core.invoke_or_log(Command::PasskeyPromptShow { tab_id, open: false });
            }
        };
        let card = prompt.map(|prompt| PasskeyPromptCard {
            prompt,
            pops_in: reduce_motion,
            on_height: EventHandler::new(move |h: f32| {
                if *card_height.peek() != Some(h) {
                    card_height.set(Some(h));
                }
            }),
        });
        // It morphs out of the address bar's passkey button and back (LiquidGlassMotion.md §6.5).
        crate::ui::kit::MorphPopup::new(
            card.is_some(),
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (WIDTH, height),
        )
        .animate_on_mount(true)
        .on_escape(move |_| leave_on_escape())
        .on_dismiss(move |_| on_outside())
        .content(PopupContent::new(seq).animate_on_mount(true).maybe_child(card))
        .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct PasskeyPromptCard {
    prompt: PasskeyPrompt,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    on_height: EventHandler<f32>,
}

impl Component for PasskeyPromptCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let prompt = self.prompt.clone();
        let tab_id = Some(prompt.tab_id);
        let answer = move |action: PasskeyPromptAction| {
            core.invoke_or_log(Command::PasskeyPromptAnswer { tab_id, action });
        };

        let header = {
            let body = prompt.body();
            let icon_tile = rect()
                .width(Size::px(32.0))
                .height(Size::px(32.0))
                .corner_radius(CornerRadius::new_all(9.0))
                .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
                .center()
                .child(Icon::new(prompt.icon()).size(IconSize::Regular).role(ThemeRole::Accent));
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .spacing(12.0)
                .child(icon_tile)
                .child(
                    rect()
                        .width(Size::px(WIDTH - 32.0 - 44.0))
                        .spacing(3.0)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(prompt.title())
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child((!body.is_empty()).then(|| {
                            label()
                                .width(Size::fill())
                                .text(body)
                                .font_size(12.5)
                                .color(theme.color(ThemeRole::TextMuted))
                        })),
                )
        };

        let step: Element = match &prompt.step {
            PasskeyStep::Choice { options, .. } if options.is_empty() => {
                let leave = answer.clone();
                PromptButtons {
                    seq: prompt.seq,
                    buttons: vec![("OK".to_string(), true, true)],
                    on_press: EventHandler::new(move |_| leave(PasskeyPromptAction::Leave)),
                    on_return: true,
                }
                .into_element()
            }
            PasskeyStep::Choice { .. } => PasskeyChoiceList {
                prompt: prompt.clone(),
                on_answer: EventHandler::new(answer.clone()),
            }
            .into_element(),
            PasskeyStep::SecurityKey { qr_code, .. } => {
                let leave = answer.clone();
                let status = prompt.phone_status();
                let middle: Element = match (qr_code, &status) {
                    (Some(code), None) => QrCodeView { code: code.clone() }.into_element(),
                    (Some(_), Some(status)) => label()
                        .width(Size::fill())
                        .text_align(TextAlign::Center)
                        .text(status.clone())
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::TextMuted))
                        .into_element(),
                    (None, _) => TouchIndicator.into_element(),
                };
                rect()
                    .width(Size::fill())
                    .spacing(12.0)
                    .child(rect().width(Size::fill()).center().child(middle))
                    // NB: A step with one button leaves on Return as on Escape.
                    .child(PromptButtons {
                        seq: prompt.seq,
                        buttons: vec![("Cancel".to_string(), false, true)],
                        on_press: EventHandler::new(move |_| leave(PasskeyPromptAction::Leave)),
                        on_return: true,
                    })
                    .into_element()
            }
            PasskeyStep::Pin { .. } => PasskeyPinForm {
                prompt: prompt.clone(),
                on_answer: EventHandler::new(answer.clone()),
            }
            .into_element(),
            PasskeyStep::Message { .. } => {
                let leave = answer.clone();
                PromptButtons {
                    seq: prompt.seq,
                    buttons: vec![("OK".to_string(), true, true)],
                    on_press: EventHandler::new(move |_| leave(PasskeyPromptAction::Leave)),
                    on_return: true,
                }
                .into_element()
            }
        };

        let on_height = self.on_height.clone();
        crate::ui::kit::surface_glass(16.0).pops_in(self.pops_in).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| on_height.call(e.area.height()))
                .width(Size::px(WIDTH))
                .padding(Gaps::new_all(16.0))
                .spacing(14.0)
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Passkey")
                .child(header)
                // NB: While it waits for the engine's next step, the answered step takes no more input.
                .child(
                    rect()
                        .width(Size::fill())
                        .opacity(if prompt.waiting { 0.55 } else { 1.0 })
                        .interactive(if prompt.waiting {
                            Interactive::No
                        } else {
                            Interactive::Yes
                        })
                        .child(step),
                ),
        )
    }
}

/// The options of a choice: rows to pick, the security key set apart below the passkeys, then Cancel. Up and Down
/// move the highlight and Return picks it, unless the user is typing in the page's field the choice is offered for.
#[derive(Clone, PartialEq)]
struct PasskeyChoiceList {
    prompt: PasskeyPrompt,
    on_answer: EventHandler<PasskeyPromptAction>,
}

impl Component for PasskeyChoiceList {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let options = self.prompt.options();
        let count = options.len();
        let keys = !self.prompt.leaves_keyboard_to_page();
        let mut highlighted = use_state(|| if keys { Some(0usize) } else { None });
        let mut shown_seq = use_state(|| self.prompt.seq);
        if *shown_seq.peek() != self.prompt.seq {
            shown_seq.set(self.prompt.seq);
            highlighted.set(if keys { Some(0) } else { None });
        }

        let mut rows = rect().width(Size::fill()).spacing(2.0);
        for (index, (icon, divider, text)) in options.into_iter().enumerate() {
            if divider {
                rows = rows.child(
                    rect()
                        .width(Size::fill())
                        .margin(Gaps::new(4.0, 0.0, 4.0, 0.0))
                        .height(Size::px(1.0))
                        .background(theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color()),
                );
            }
            let on_answer = self.on_answer.clone();
            rows = rows.child(PasskeyOptionRow {
                icon: icon.name(),
                text,
                highlighted: *highlighted.read() == Some(index),
                on_hover: EventHandler::new(move |_| highlighted.set(Some(index))),
                on_press: EventHandler::new(move |_| on_answer.call(PasskeyPromptAction::Choose(index as u32))),
            });
        }
        let list: Element = if count > OPTIONS_SHOWN_AT_ONCE {
            // NB: The last row that shows is cut in half, which tells the user there are more.
            ScrollView::new()
                .width(Size::fill())
                .height(Size::px(OPTIONS_SHOWN_AT_ONCE as f32 * ROW_HEIGHT + ROW_HEIGHT / 2.0))
                .child(rows)
                .into_element()
        } else {
            rows.into_element()
        };

        let on_cancel = self.on_answer.clone();
        let on_key = self.on_answer.clone();
        rect()
            .width(Size::fill())
            .spacing(12.0)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if !keys || count == 0 {
                    return;
                }
                let current = highlighted.peek().unwrap_or(0);
                match e.key {
                    Key::Named(NamedKey::ArrowDown) => highlighted.set(Some((current + 1) % count)),
                    Key::Named(NamedKey::ArrowUp) => highlighted.set(Some((current + count - 1) % count)),
                    Key::Named(NamedKey::Enter) => on_key.call(PasskeyPromptAction::Choose(current as u32)),
                    _ => return,
                }
                e.stop_propagation();
            })
            .child(list)
            .child(PromptButtons {
                seq: self.prompt.seq,
                buttons: vec![("Cancel".to_string(), false, true)],
                on_press: EventHandler::new(move |_| on_cancel.call(PasskeyPromptAction::Leave)),
                on_return: false,
            })
    }
}

#[derive(Clone, PartialEq)]
struct PasskeyOptionRow {
    icon: &'static str,
    text: String,
    highlighted: bool,
    on_hover: EventHandler<()>,
    on_press: EventHandler<()>,
}

impl Component for PasskeyOptionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let rest = if self.highlighted {
            theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color()
        } else {
            Color::TRANSPARENT
        };
        let bg = fb.background(
            rest,
            theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color(),
            theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(),
        );
        let on_hover = self.on_hover.clone();
        let mut over = fb.on_pointer_over();
        let on_press = self.on_press.clone();
        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(9.0), Gaps::new(0.0, 10.0, 0.0, 10.0)))
                .width(Size::fill())
                .height(Size::px(ROW_HEIGHT - 2.0))
                .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::Center)
                .spacing(10.0)
                .corner_radius(CornerRadius::new_all(9.0))
                .background(bg)
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .a11y_focusable(true)
                .a11y_alt(self.text.clone())
                .on_pointer_over(move |e: Event<PointerEventData>| {
                    over(e);
                    on_hover.call(());
                })
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(self.icon).size(IconSize::Regular).role(ThemeRole::Text))
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(self.text.clone())
                        .font_size(13.0)
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis)
                        .color(theme.color(ThemeRole::Text)),
                ),
            Some(fb),
        )
    }
}

/// The PIN field (twice for a new PIN), the error after a wrong one, Cancel and Continue.
#[derive(Clone, PartialEq)]
struct PasskeyPinForm {
    prompt: PasskeyPrompt,
    on_answer: EventHandler<PasskeyPromptAction>,
}

impl Component for PasskeyPinForm {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut pin = use_state(String::new);
        let mut confirmation = use_state(String::new);
        let mut shown_seq = use_state(|| self.prompt.seq);
        // NB: A PIN stays in the field no longer than the step that asked for it.
        if *shown_seq.peek() != self.prompt.seq {
            shown_seq.set(self.prompt.seq);
            pin.set(String::new());
            confirmation.set(String::new());
        }
        let prompt = self.prompt.clone();
        let can_submit = prompt.can_submit_pin(&pin.read(), &confirmation.read());
        let on_answer = self.on_answer.clone();
        let mut submit = move || {
            let value = pin.peek().clone();
            if prompt.can_submit_pin(&value, &confirmation.peek()) {
                pin.set(String::new());
                confirmation.set(String::new());
                on_answer.call(PasskeyPromptAction::Pin(value));
            }
        };
        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let field = |state: State<String>, placeholder: &'static str, focus: bool| {
            TextField::new(state)
                .width(Size::fill())
                .masked(true)
                .placeholder(placeholder)
                .auto_focus(focus)
                .select_all_seq(self.prompt.seq)
                .background(well)
                .focus_background(well)
                .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                .corner_radius(CornerRadius::new_all(8.0))
                .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
        };
        let mut first_submit = submit.clone();
        let mut second_submit = submit.clone();
        let confirm_field = self
            .prompt
            .pin_needs_confirmation()
            .then(|| field(confirmation, "PIN again", false).on_submit(move |_| second_submit()));
        let error = self.prompt.pin_error().map(|text| {
            label()
                .width(Size::fill())
                .text(text)
                .font_size(12.0)
                .color(theme.color(ThemeRole::Danger))
        });
        let on_cancel = self.on_answer.clone();
        rect()
            .width(Size::fill())
            .spacing(8.0)
            .font_size(13.0)
            .a11y_alt(self.prompt.pin_field_name())
            .child(field(pin, "PIN", true).on_submit(move |_| first_submit()))
            .maybe_child(confirm_field)
            .maybe_child(error)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .spacing(8.0)
                    .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                    .child(rect().width(Size::flex(1.0)).child(PromptButton {
                        label: "Cancel".to_string(),
                        primary: false,
                        enabled: true,
                        fill: true,
                        on_press: EventHandler::new(move |_| on_cancel.call(PasskeyPromptAction::Leave)),
                    }))
                    .child(rect().width(Size::flex(1.0)).child(PromptButton {
                        label: "Continue".to_string(),
                        primary: true,
                        enabled: can_submit,
                        fill: true,
                        on_press: EventHandler::new(move |_| submit()),
                    })),
            )
    }
}

/// One full-width button (or a row of them); Return presses the primary one (or the only one) when `on_return`.
#[derive(Clone, PartialEq)]
struct PromptButtons {
    seq: u64,
    /// Label, primary, enabled.
    buttons: Vec<(String, bool, bool)>,
    on_press: EventHandler<usize>,
    on_return: bool,
}

impl Component for PromptButtons {
    fn render(&self) -> impl IntoElement {
        let on_return = self.on_return;
        let on_key = self.on_press.clone();
        let primary = self
            .buttons
            .iter()
            .position(|(_, primary, _)| *primary)
            .or((self.buttons.len() == 1).then_some(0));
        let mut row = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(8.0)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if on_return
                    && e.key == Key::Named(NamedKey::Enter)
                    && let Some(index) = primary
                {
                    e.stop_propagation();
                    on_key.call(index);
                }
            });
        for (index, (label_text, primary, enabled)) in self.buttons.iter().cloned().enumerate() {
            let on_press = self.on_press.clone();
            row = row.child(rect().width(Size::flex(1.0)).child(PromptButton {
                label: label_text,
                primary,
                enabled,
                fill: true,
                on_press: EventHandler::new(move |_| on_press.call(index)),
            }));
        }
        row
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::U64(self.seq)
    }
}

#[derive(Clone, PartialEq)]
struct PromptButton {
    label: String,
    primary: bool,
    enabled: bool,
    fill: bool,
    on_press: EventHandler<()>,
}

impl Component for PromptButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(self.enabled);
        let press = use_liquid_press(self.enabled);
        let accent = theme.color(ThemeRole::Accent);
        let (bg, fg) = if self.primary {
            (
                fb.background(
                    accent,
                    mix_color(accent, theme.color(ThemeRole::Text), 0.14),
                    mix_color(accent, Color::BLACK, 0.12),
                ),
                theme.color(ThemeRole::TextOnAccent),
            )
        } else {
            (
                fb.background(
                    theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.15).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color(),
                ),
                theme.color(ThemeRole::Text),
            )
        };
        let enabled = self.enabled;
        let on_press = self.on_press.clone();
        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(9.0), Gaps::new(7.0, 12.0, 7.0, 12.0)))
                .width(if self.fill { Size::fill() } else { Size::auto() })
                .padding(Gaps::new(7.0, 12.0, 7.0, 12.0))
                .corner_radius(CornerRadius::new_all(9.0))
                .background(bg)
                .opacity(if enabled { 1.0 } else { 0.45 })
                .main_align(Alignment::Center)
                .cross_align(Alignment::Center)
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled {
                        on_press.call(());
                    }
                })
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.5)
                        .max_lines(1)
                        .font_weight(if self.primary {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(fg),
                ),
            Some(fb),
        )
    }
}

/// The QR code a phone scans to be the ceremony's authenticator: dark on white in every theme, with the light
/// modules around it that a reader needs.
#[derive(Clone, PartialEq)]
struct QrCodeView {
    code: QrCode,
}

impl Component for QrCodeView {
    fn render(&self) -> impl IntoElement {
        let code = self.code.clone();
        let paint_code = RenderCallback::new(move |ctx| {
            let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                return;
            };
            let side = ctx.size.width.min(ctx.size.height);
            let module = side / (code.size + 2 * QR_QUIET_ZONE) as f32;
            let mut paint = Paint::default();
            paint.set_anti_alias(false);
            paint.set_style(PaintStyle::Fill);
            paint.set_color(SkColor::BLACK);
            // NB: Each module ends where the next one starts, so no light line shows between two dark modules.
            let edge = |index: usize| ((index + QR_QUIET_ZONE) as f32 * module).round();
            for y in 0..code.size {
                for x in 0..code.size {
                    if code.is_dark(x, y) {
                        canvas.draw_rect(SkRect::new(edge(x), edge(y), edge(x + 1), edge(y + 1)), &paint);
                    }
                }
            }
        });
        rect()
            .width(Size::px(QR_SIDE))
            .height(Size::px(QR_SIDE))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(Color::WHITE)
            .a11y_role(AccessibilityRole::Image)
            .a11y_alt("QR code to scan with your phone")
            .child(
                rect()
                    .width(Size::px(QR_SIDE))
                    .height(Size::px(QR_SIDE))
                    .background(Fill::Callback(paint_code)),
            )
    }
}

/// A security key with rings that spread out from it, while the browser waits for the user to touch theirs.
#[derive(Clone, PartialEq)]
struct TouchIndicator;

impl Component for TouchIndicator {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;
        let rings = use_animation_with_dependencies(&reduce_motion, move |conf, reduce| {
            if *reduce {
                conf.on_creation(OnCreation::Finish);
                conf.on_change(OnChange::Finish);
            } else {
                conf.on_creation(OnCreation::Run);
                conf.on_change(OnChange::Rerun);
                conf.on_finish(OnFinish::restart());
            }
            AnimNum::new(0.0, 1.0)
                .duration(Duration::from_millis(1800))
                .ease(Ease::Out)
        });
        let progress = if reduce_motion { 0.4 } else { rings.get().value() };
        let accent = theme.rgba(ThemeRole::Accent);
        let ring_color = SkColor::from_argb(255, accent.r, accent.g, accent.b);
        const DISC: f32 = 24.0;
        const TRAVEL: f32 = 14.0;
        let paint_rings = RenderCallback::new(move |ctx| {
            let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
                return;
            };
            let center = SkPoint::new(ctx.size.width / 2.0, ctx.size.height / 2.0);
            let mut paint = Paint::default();
            paint.set_anti_alias(true);
            paint.set_style(PaintStyle::Stroke);
            paint.set_stroke_width(1.5);
            let mut ring = |travel: f32| {
                paint.set_color(ring_color.with_a((0.45 * (1.0 - travel) * 255.0) as u8));
                canvas.draw_circle(center, DISC + TRAVEL * travel, &paint);
            };
            if reduce_motion {
                ring(progress);
            } else {
                // Two rings, half a turn apart.
                ring(progress);
                ring(if progress < 0.5 { progress + 0.5 } else { progress - 0.5 });
            }
        });
        rect()
            .width(Size::px(2.0 * (DISC + TRAVEL) + 8.0))
            .height(Size::px(2.0 * (DISC + TRAVEL) + 8.0))
            .background(Fill::Callback(paint_rings))
            .center()
            .child(
                rect()
                    .width(Size::px(2.0 * DISC))
                    .height(Size::px(2.0 * DISC))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
                    .center()
                    .child(
                        Icon::new("security-key")
                            .size(IconSize::Regular)
                            .role(ThemeRole::Accent),
                    ),
            )
    }
}
