/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! "Removing Cookies and Site Data": the confirmation the site panel's "Clear cookies and site data…" and Page Info's
//! "Clear Cookies and Site Data" ask first, as the old fork's `SiteDataManager.promptSiteDataRemoval` does
//! (`07-clear-data-dialog-dark.png`). The site panel stays open behind it.

use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::{surface_glass, use_surface_theme};
use crate::ui::theme::POPUP_OVERLAY_LEVEL;
use freya::prelude::*;
use zendia_browser_core::commands::Command;

/// The site panel's copy of the prompt, shown while `clear_data_confirm` holds a base domain.
#[derive(Clone, PartialEq)]
pub struct ClearSiteDataDialog;

impl Component for ClearSiteDataDialog {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let confirm = state.clear_data_confirm;
        let Some(base_domain) = confirm.read().clone() else {
            return rect().into_element();
        };
        let remove_domain = base_domain.clone();
        ClearSiteDataPrompt {
            base_domain,
            on_remove: EventHandler::new(move |_| {
                let mut confirm = confirm;
                confirm.set(None);
                core.invoke_or_log(Command::SiteClearDataConfirm {
                    base_domain: remove_domain.clone(),
                });
            }),
            on_cancel: EventHandler::new(move |_| {
                let mut confirm = confirm;
                confirm.set(None);
            }),
        }
        .into_element()
    }
}

/// The prompt itself, over the whole window: Enter removes, Escape cancels.
#[derive(Clone, PartialEq)]
pub struct ClearSiteDataPrompt {
    pub base_domain: String,
    pub on_remove: EventHandler<()>,
    pub on_cancel: EventHandler<()>,
}

impl Component for ClearSiteDataPrompt {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let dark = theme.scheme.is_dark();
        let (_bg, text, button_bg, button_border) = if dark {
            (
                Color::from_rgb(43, 43, 43),
                Color::from_rgb(238, 238, 236),
                Color::from_rgb(54, 54, 54),
                Color::from_rgb(78, 78, 78),
            )
        } else {
            (
                Color::from_rgb(246, 245, 244),
                Color::from_rgb(46, 52, 54),
                Color::from_rgb(253, 253, 253),
                Color::from_rgb(205, 199, 194),
            )
        };
        let on_remove = self.on_remove.clone();
        let on_cancel = self.on_cancel.clone();
        let key_remove = on_remove.clone();
        let key_cancel = on_cancel.clone();
        let button = |text_label: &'static str, handler: EventHandler<()>| {
            rect()
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(text_label)
                .width(Size::px(84.0))
                .height(Size::px(24.0))
                .corner_radius(CornerRadius::new_all(4.0))
                .background(button_bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(button_border),
                )
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    handler.call(());
                })
                .child(label().text(text_label).font_size(13.333).color(text))
        };
        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 3))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .center()
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_global_key_down(move |e: Event<KeyboardEventData>| match e.key {
                Key::Named(NamedKey::Escape) => {
                    e.stop_propagation();
                    key_cancel.call(());
                }
                Key::Named(NamedKey::Enter) => {
                    e.stop_propagation();
                    key_remove.call(());
                }
                _ => {}
            })
            .child(
                surface_glass(16.0)
                    .child(
                        rect()
                        .a11y_role(AccessibilityRole::Dialog)
                        .a11y_alt("Removing Cookies and Site Data")
                        .width(Size::px(500.0))
                        .padding(Gaps::new(24.0, 21.0, 14.0, 26.0))
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .spacing(14.0)
                                .child(
                                    rect()
                                        .width(Size::px(40.0))
                                        .height(Size::px(40.0))
                                        .corner_radius(CornerRadius::new_all(999.0))
                                        .background(Color::from_rgb(145, 65, 172))
                                        .center()
                                        .child(
                                            label()
                                                .text("?")
                                                .font_size(28.0)
                                                .font_weight(FontWeight::BOLD)
                                                .color(Color::WHITE),
                                        ),
                                )
                                .child(
                                    paragraph()
                                        .width(Size::px(380.0))
                                        .font_size(13.333)
                                        .color(text)
                                        .span(Span::new(
                                            "Removing cookies and site data may log you out of websites. Are you sure you \
                                             want to remove cookies and site data for ",
                                        ))
                                        .span(Span::new(self.base_domain.clone()).font_weight(FontWeight::BOLD))
                                        .span(Span::new("?")),
                                ),
                        )
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(14.0, 0.0, 0.0, 0.0))
                                .direction(Direction::Horizontal)
                                .main_align(Alignment::End)
                                .spacing(10.0)
                                .child(button("Cancel", on_cancel))
                                .child(button("Remove", on_remove)),
                        ),
                    ),
            )
            .into_element()
    }
}
