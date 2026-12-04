// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The sheet that asks before links a page sent with Click'n'Load go into the grabber.

use crate::ui::core_view::use_core;
use crate::ui::kit::{GlassPanel, PopupPresence, use_last_some};
use crate::ui::settings::controls::SettingsButton;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;

#[derive(Clone, PartialEq)]
pub struct ClickNLoadLayer;

impl Component for ClickNLoadLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let offer = core.model().read().grabber.offers.first().cloned();
        let is_open = offer.is_some();
        let shown = use_last_some(&offer);
        let Some(o) = shown else {
            return rect().into_element();
        };
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let id = o.id;
        let (yes, no, esc) = (core.clone(), core.clone(), core.clone());
        let p = &o.package;
        let preview: Vec<Element> = p
            .links
            .iter()
            .take(6)
            .map(|l| {
                label()
                    .width(Size::fill())
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .font_size(11.5)
                    .color(muted)
                    .text(l.clone())
                    .into_element()
            })
            .collect();
        let more = p.links.len().saturating_sub(6);
        let card = GlassPanel::new()
            .width(Size::px(460.0))
            .padding(Gaps::new_all(20.0))
            .spacing(12.0)
            .child(
                label()
                    .font_size(15.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text)
                    .text("Links sent with Click'n'Load"),
            )
            .child(label().width(Size::fill()).font_size(12.5).color(text).text(format!(
                "{} sent {} link{}{}. Nothing is added unless you say so.",
                p.source,
                p.links.len(),
                if p.links.len() == 1 { "" } else { "s" },
                if p.name.is_empty() {
                    String::new()
                } else {
                    format!(" as \"{}\"", p.name)
                }
            )))
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new_all(10.0))
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.color(ThemeRole::Hover))
                    .spacing(2.0)
                    .children(preview)
                    .maybe_child((more > 0).then(|| {
                        label()
                            .font_size(11.5)
                            .color(muted)
                            .text(format!("and {more} more"))
                            .into_element()
                    })),
            )
            .maybe_child((!p.passwords.is_empty()).then(|| {
                label()
                    .font_size(11.5)
                    .color(muted)
                    .text(format!(
                        "With {} archive password{}, kept in the secret store when you download.",
                        p.passwords.len(),
                        if p.passwords.len() == 1 { "" } else { "s" }
                    ))
                    .into_element()
            }))
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .main_align(Alignment::End)
                    .spacing(8.0)
                    .child(SettingsButton::new("Refuse", move |_| {
                        no.invoke_or_log(Command::DownloadClickNLoadAnswer { id, accept: false });
                    }))
                    .child(
                        SettingsButton::new("Add to grabber", move |_| {
                            yes.invoke_or_log(Command::DownloadClickNLoadAnswer { id, accept: true });
                        })
                        .primary(true),
                    ),
            );
        PopupPresence::centered(is_open)
            .open_seq(id)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(70, 0, 0, 0))
            .on_backdrop_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_escape(move |_| {
                esc.invoke_or_log(Command::DownloadClickNLoadAnswer { id, accept: false });
            })
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Click'n'Load")
                    .max_width(Size::percent(92.0))
                    .child(card),
            )
            .into_element()
    }
}
