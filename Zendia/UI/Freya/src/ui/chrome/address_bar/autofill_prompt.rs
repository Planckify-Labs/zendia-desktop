/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! "Save address?" and "Save card securely?": the glass prompt that grows out of the address bar after a form with
//! an address or a payment card was sent (the old Zendia's form autofill doorhangers). A press outside or Escape
//! folds it into its button.

use crate::ui::chrome::address_bar::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, PopupContent, mix_color, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::autofill::{AutofillPrompt, AutofillPromptAction};
use zendia_browser_core::commands::Command;

const WIDTH: f32 = 330.0;

#[derive(Clone, PartialEq)]
pub struct AutofillPromptOverlay;

impl Component for AutofillPromptOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let mut ever_opened = use_state(|| false);
        let mut card_height = use_state(|| None::<f32>);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;
        let prompt: Option<AutofillPrompt> = {
            use crate::ui::core_view::SliceMask;
            let ov = core.read_slices(SliceMask::OVERLAYS);
            if ov.autofill_prompts.is_empty() {
                None
            } else {
                drop(ov);
                let model = core.read_slices(SliceMask::OVERLAYS | SliceMask::TABS);
                model
                    .active_tab
                    // NB: A password prompt from the same form comes first; this one waits for it.
                    .filter(|tab| !model.password_prompts.contains_key(tab))
                    .and_then(|tab| model.autofill_prompts.get(&tab))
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
        let anchor = *state.password_anchor.read();
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let height = card_height.read().unwrap_or(220.0);
        let origin = compute_site_panel_origin(anchor, (WIDTH, height), window_size);
        let seq = prompt.as_ref().map_or(0, |p| p.seq);
        let tab_id = prompt.as_ref().map(|p| p.tab_id);
        let fold_core = core.clone();
        let fold = move || {
            fold_core.invoke_or_log(Command::AutofillPromptShow { tab_id, open: false });
        };
        let fold_escape = fold.clone();
        let card = prompt.map(|prompt| AutofillPromptCard {
            prompt,
            pops_in: reduce_motion,
            on_height: EventHandler::new(move |h: f32| {
                if *card_height.peek() != Some(h) {
                    card_height.set(Some(h));
                }
            }),
        });
        // It morphs out of the address bar's card button and back (LiquidGlassMotion.md §6.5).
        crate::ui::kit::MorphPopup::new(
            card.is_some(),
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (WIDTH, height),
        )
        .animate_on_mount(true)
        .on_escape(move |_| fold_escape())
        .on_dismiss(move |_| fold())
        .content(PopupContent::new(seq).animate_on_mount(true).maybe_child(card))
        .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct AutofillPromptCard {
    prompt: AutofillPrompt,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    on_height: EventHandler<f32>,
}

impl Component for AutofillPromptCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let tab_id = Some(self.prompt.tab_id);
        let answer = move |action: AutofillPromptAction| {
            core.invoke_or_log(Command::AutofillPromptAnswer { tab_id, action });
        };
        let is_card = self.prompt.card.is_some();
        let lines: Vec<String> = match (&self.prompt.address, &self.prompt.card) {
            (_, Some(card)) => vec![
                format!("{} {}", card.network(), card.masked()),
                [
                    card.name.clone(),
                    card.value_for(zendia_browser_core::autofill::FieldKind::CcExp),
                ]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" · "),
            ],
            (Some(address), None) => [
                address.name.clone(),
                address.organization.clone(),
                address.street_address.replace('\n', ", "),
                [
                    address.address_level2.clone(),
                    address.address_level1.clone(),
                    address.postal_code.clone(),
                ]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
                address.country.clone(),
                address.email.clone(),
                address.tel.clone(),
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect(),
            (None, None) => Vec::new(),
        };
        let mut summary = rect()
            .width(Size::fill())
            .padding(Gaps::new_all(10.0))
            .spacing(2.0)
            .corner_radius(CornerRadius::new_all(10.0))
            .background(theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color());
        for line in lines {
            summary = summary.child(
                label()
                    .width(Size::fill())
                    .text(line)
                    .font_size(12.5)
                    .max_lines(2)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::Text)),
            );
        }
        let (never, not_now, save) = (answer.clone(), answer.clone(), answer);
        let on_height = self.on_height.clone();
        crate::ui::kit::surface_glass(16.0).pops_in(self.pops_in).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| on_height.call(e.area.height()))
                .width(Size::px(WIDTH))
                .padding(Gaps::new_all(16.0))
                .spacing(12.0)
                .a11y_role(AccessibilityRole::Dialog)
                .child(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::Center)
                        .spacing(10.0)
                        .child(
                            Icon::new(if is_card { "payment-card" } else { "address-card" })
                                .size(IconSize::Regular)
                                .role(ThemeRole::Accent),
                        )
                        .child(
                            label()
                                .text(self.prompt.message())
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                )
                .child(summary)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::Center)
                        .spacing(8.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(Button {
                                label: if is_card {
                                    "Never save cards"
                                } else {
                                    "Never save addresses"
                                }
                                .to_string(),
                                kind: ButtonKind::Quiet,
                                on_press: EventHandler::new(move |_| never(AutofillPromptAction::Never)),
                            }),
                        )
                        .child(Button {
                            label: "Not now".to_string(),
                            kind: ButtonKind::Plain,
                            on_press: EventHandler::new(move |_| not_now(AutofillPromptAction::NotNow)),
                        })
                        .child(Button {
                            label: if self.prompt.update.is_some() { "Update" } else { "Save" }.to_string(),
                            kind: ButtonKind::Primary,
                            on_press: EventHandler::new(move |_| save(AutofillPromptAction::Save)),
                        }),
                ),
        )
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ButtonKind {
    Primary,
    Plain,
    Quiet,
}

#[derive(Clone, PartialEq)]
struct Button {
    label: String,
    kind: ButtonKind,
    on_press: EventHandler<()>,
}

impl Component for Button {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let accent = theme.color(ThemeRole::Accent);
        let text = theme.rgba(ThemeRole::Text);
        let (bg, fg) = match self.kind {
            ButtonKind::Primary => (
                fb.background(
                    accent,
                    mix_color(accent, theme.color(ThemeRole::Text), 0.14),
                    mix_color(accent, Color::BLACK, 0.12),
                ),
                theme.color(ThemeRole::TextOnAccent),
            ),
            ButtonKind::Plain => (
                fb.background(
                    text.with_alpha(0.08).to_color(),
                    text.with_alpha(0.15).to_color(),
                    text.with_alpha(0.22).to_color(),
                ),
                theme.color(ThemeRole::Text),
            ),
            ButtonKind::Quiet => (
                fb.background(
                    Color::TRANSPARENT,
                    text.with_alpha(0.08).to_color(),
                    text.with_alpha(0.14).to_color(),
                ),
                text.with_alpha(0.7).to_color(),
            ),
        };
        let on_press = self.on_press.clone();
        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(9.0), Gaps::new(6.0, 12.0, 6.0, 12.0)))
                .padding(Gaps::new(6.0, 12.0, 6.0, 12.0))
                .corner_radius(CornerRadius::new_all(9.0))
                .background(bg)
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.5)
                        .max_lines(1)
                        .font_weight(if self.kind == ButtonKind::Primary {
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
