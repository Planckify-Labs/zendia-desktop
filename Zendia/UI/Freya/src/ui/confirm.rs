/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The question a command asks before it does what cannot be undone (`ViewRequest::Confirm`): deleting a space that has
//! tabs, clearing history, forgetting a site. Enter or `y` goes ahead; Escape, `n`, `q` or a click outside does not.

use crate::ui::core_view::use_core;
use crate::ui::kit::{ConfirmationCard, surface_glass};
use crate::ui::theme::POPUP_OVERLAY_LEVEL;
use freya::prelude::*;
use zendia_browser_core::events::ConfirmPrompt;

/// The question on screen in this window, if any.
#[derive(Clone, Copy, PartialEq)]
pub struct ConfirmState {
    prompt: State<Option<ConfirmPrompt>>,
}

impl ConfirmState {
    pub fn ask(&self, prompt: ConfirmPrompt) {
        let mut state = self.prompt;
        state.set(Some(prompt));
    }

    pub fn is_open(&self) -> bool {
        self.prompt.peek().is_some()
    }

    fn close(&self) {
        let mut state = self.prompt;
        state.set_if_modified(None);
    }
}

pub fn use_provide_confirm_state() -> ConfirmState {
    let prompt = use_state(|| None::<ConfirmPrompt>);
    use_provide_context(|| ConfirmState { prompt })
}

#[derive(Clone, PartialEq)]
pub struct ConfirmOverlay;

impl Component for ConfirmOverlay {
    fn render(&self) -> impl IntoElement {
        let state = use_consume::<ConfirmState>();
        let core = use_core();
        let Some(prompt) = state.prompt.read().clone() else {
            return rect().into_element();
        };
        let command = prompt.command.clone();
        let accept: EventHandler<()> = EventHandler::new(move |_| {
            state.close();
            core.invoke_or_log(command.clone());
        });
        let key_accept = accept.clone();

        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 3))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .background(Color::from_argb(120, 0, 0, 0))
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .on_mouse_down(move |e: Event<MouseEventData>| {
                e.stop_propagation();
                state.close();
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                e.stop_propagation();
                match &e.key {
                    Key::Named(NamedKey::Enter) => {
                        e.prevent_default();
                        key_accept.call(());
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("y") => {
                        e.prevent_default();
                        key_accept.call(());
                    }
                    Key::Named(NamedKey::Escape) => {
                        e.prevent_default();
                        state.close();
                    }
                    Key::Character(ch) if ch.eq_ignore_ascii_case("n") || ch == "q" => {
                        e.prevent_default();
                        state.close();
                    }
                    _ => {}
                }
            })
            .child(
                surface_glass(16.0).child(
                    rect()
                        .a11y_role(AccessibilityRole::AlertDialog)
                        .a11y_alt(prompt.title.clone())
                        .width(Size::px(380.0))
                        .padding(Gaps::new_all(6.0))
                        .corner_radius(CornerRadius::new_all(14.0))
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            ConfirmationCard::new(prompt.title, prompt.body)
                                .confirm_label(prompt.accept)
                                .cancel_label("Cancel")
                                .danger(true)
                                .icon("delete")
                                .on_confirm(move |_| accept.call(()))
                                .on_cancel(move |_| state.close()),
                        ),
                ),
            )
            .into_element()
    }
}
