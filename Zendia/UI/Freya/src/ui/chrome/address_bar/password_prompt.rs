/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! "Save password for {host}?" and "Update password for {host}?": the glass prompt that grows out of the address
//! bar's key after a page sent a login (the old Zendia's password doorhanger). The username and password can be
//! changed before saving; a press outside or Escape folds it into the key, which opens it again.

use crate::ui::chrome::address_bar::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{Icon, IconSize, KitCheckbox, PopupContent, mix_color, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::passwords::{PasswordPrompt, PasswordPromptAction, PasswordPromptKind};

const WIDTH: f32 = 340.0;

#[derive(Clone, PartialEq)]
pub struct PasswordPromptOverlay;

impl Component for PasswordPromptOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let username = use_state(String::new);
        let password = use_state(String::new);
        let mut shown_seq = use_state(|| 0u64);
        let mut ever_opened = use_state(|| false);
        let mut card_height = use_state(|| None::<f32>);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;
        let prompt: Option<PasswordPrompt> = {
            use crate::ui::core_view::SliceMask;
            let ov = core.read_slices(SliceMask::OVERLAYS);
            if ov.password_prompts.is_empty() {
                None
            } else {
                drop(ov);
                let model = core.read_slices(SliceMask::OVERLAYS | SliceMask::TABS);
                model
                    .active_tab
                    .and_then(|tab| model.password_prompts.get(&tab))
                    .filter(|prompt| prompt.open)
                    .cloned()
            }
        };
        if let Some(prompt) = &prompt {
            if !*ever_opened.peek() {
                ever_opened.set(true);
            }
            if *shown_seq.peek() != prompt.seq {
                shown_seq.set(prompt.seq);
                let (mut u, mut p) = (username, password);
                u.set(prompt.username.clone());
                p.set(prompt.password.clone());
            }
        }
        if prompt.is_none() && !*ever_opened.peek() {
            return rect().into_element();
        }
        let anchor = *state.password_anchor.read();
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let height = card_height.read().unwrap_or(230.0);
        let origin = compute_site_panel_origin(anchor, (WIDTH, height), window_size);
        let tab_id = prompt.as_ref().map(|p| p.tab_id);

        let fold_core = core.clone();
        let fold = move || {
            fold_core.invoke_or_log(Command::PasswordPromptShow { tab_id, open: false });
        };
        let fold_escape = fold.clone();
        let card = prompt.map(|prompt| PasswordPromptCard {
            prompt,
            username,
            password,
            pops_in: reduce_motion,
            on_height: EventHandler::new(move |h: f32| {
                if *card_height.peek() != Some(h) {
                    card_height.set(Some(h));
                }
            }),
        });
        // It morphs out of the address bar's key button and back (LiquidGlassMotion.md §6.5).
        crate::ui::kit::MorphPopup::new(
            card.is_some(),
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (WIDTH, height),
        )
        .animate_on_mount(true)
        .on_escape(move |_| fold_escape())
        .on_dismiss(move |_| fold())
        .content(
            PopupContent::new(*shown_seq.read())
                .animate_on_mount(true)
                .maybe_child(card),
        )
        .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct PasswordPromptCard {
    prompt: PasswordPrompt,
    username: State<String>,
    password: State<String>,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    on_height: EventHandler<f32>,
}

impl Component for PasswordPromptCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut show_password = use_state(|| false);
        let (username, password) = (self.username, self.password);
        let tab_id = Some(self.prompt.tab_id);
        let answer = move |action: PasswordPromptAction| {
            core.invoke_or_log(Command::PasswordPromptAnswer {
                tab_id,
                action,
                username: Some(username.peek().clone()),
                password: Some(password.peek().clone()),
            });
        };
        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let input = |state: State<String>| {
            TextField::new(state)
                .width(Size::fill())
                .background(well)
                .focus_background(well)
                .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                .corner_radius(CornerRadius::new_all(8.0))
                .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
        };
        let titled = |title: &'static str, field: TextField| {
            rect()
                .width(Size::fill())
                .spacing(4.0)
                .child(
                    label()
                        .text(title)
                        .font_size(11.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(field)
        };
        let (left, primary): (
            Option<(&'static str, PasswordPromptAction)>,
            (&'static str, PasswordPromptAction),
        ) = match self.prompt.kind {
            PasswordPromptKind::Save => (
                Some(("Never save", PasswordPromptAction::Never)),
                ("Save", PasswordPromptAction::Save),
            ),
            PasswordPromptKind::Update { .. } => (
                Some(("Remove saved password", PasswordPromptAction::Remove)),
                ("Update", PasswordPromptAction::Update),
            ),
            PasswordPromptKind::AddUsername { .. } => (None, ("Update", PasswordPromptAction::Update)),
        };
        let submit = answer.clone();
        let mut buttons = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(8.0);
        buttons = match left {
            Some((label_text, action)) => {
                let answer = answer.clone();
                buttons.child(rect().width(Size::flex(1.0)).child(PromptButton {
                    label: label_text.to_string(),
                    primary: false,
                    quiet: true,
                    on_press: EventHandler::new(move |_| answer(action)),
                }))
            }
            None => buttons.child(rect().width(Size::flex(1.0))),
        };
        let not_now = answer.clone();
        buttons = buttons
            .child(PromptButton {
                label: "Not now".to_string(),
                primary: false,
                quiet: false,
                on_press: EventHandler::new(move |_| not_now(PasswordPromptAction::NotNow)),
            })
            .child(PromptButton {
                label: primary.0.to_string(),
                primary: true,
                quiet: false,
                on_press: EventHandler::new(move |_| answer(primary.1)),
            });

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
                        .child(Icon::new("passwords").size(IconSize::Regular).role(ThemeRole::Accent))
                        .child(
                            label()
                                .width(Size::px(WIDTH - 70.0))
                                .text(self.prompt.message())
                                .font_size(14.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                )
                .child(titled(
                    "Username",
                    input(username).placeholder("No username").on_submit({
                        let submit = submit.clone();
                        move |_| submit(primary.1)
                    }),
                ))
                .child(titled(
                    "Password",
                    input(password)
                        .masked(!*show_password.read())
                        .on_submit(move |_| submit(primary.1)),
                ))
                .child(
                    KitCheckbox::new(*show_password.read())
                        .label("Show password")
                        .on_toggle(move |on: bool| show_password.set(on)),
                )
                .child(buttons),
        )
    }
}

#[derive(Clone, PartialEq)]
struct PromptButton {
    label: String,
    primary: bool,
    /// A text-only button (the less wanted actions).
    quiet: bool,
    on_press: EventHandler<()>,
}

impl Component for PromptButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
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
        } else if self.quiet {
            (
                fb.background(
                    Color::TRANSPARENT,
                    theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color(),
                ),
                theme.color(ThemeRole::TextMuted),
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
