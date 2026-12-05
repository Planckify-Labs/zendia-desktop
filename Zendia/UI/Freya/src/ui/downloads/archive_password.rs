// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The sheet that asks for an archive's password, opened from the row or its menu.

use crate::ui::core_view::use_core;
use crate::ui::kit::{GlassPanel, IconButton, IconSize, PopupPresence, TextField, use_last_some};
use crate::ui::settings::controls::{SettingsButton, SettingsToggleRow};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::archives::ArchivePhase;
use zendia_browser_core::model::DownloadId;

/// Which download's archive password is being asked for; window view state.
#[derive(Clone, Copy, PartialEq)]
pub struct ArchivePasswordState(pub State<Option<DownloadId>>);

pub fn use_provide_archive_password_state() -> ArchivePasswordState {
    let open = use_state(|| None::<DownloadId>);
    use_provide_context(|| ArchivePasswordState(open))
}

#[derive(Clone, PartialEq)]
pub struct ArchivePasswordLayer;

impl Component for ArchivePasswordLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let state = try_consume_context::<ArchivePasswordState>();
        let open_id = state.and_then(|s| *s.0.read());
        let row = {
            let model = core.model().read();
            open_id.and_then(|id| model.downloads.iter().find(|d| d.id == id).cloned())
        };
        let is_open = row.is_some();
        let shown = use_last_some(&row);
        let mut password = use_state(String::new);
        let mut remember = use_state(|| true);
        let mut for_id = use_state(|| None::<DownloadId>);

        let Some(d) = shown else {
            return rect().into_element();
        };
        if *for_id.peek() != Some(d.id) {
            for_id.set(Some(d.id));
            password.set(String::new());
            remember.set(true);
        }
        let close = move || {
            if let Some(s) = state {
                let mut open = s.0;
                open.set(None);
            }
        };
        let wrong = matches!(
            d.archive.as_ref().map(|a| &a.phase),
            Some(ArchivePhase::NeedPassword { wrong: true })
        );
        let submit_core = core.clone();
        let id = d.id;
        let submit = move || {
            let pw = password.peek().clone();
            if pw.is_empty() {
                return;
            }
            submit_core.invoke_or_log(Command::DownloadArchivePassword {
                download_id: id,
                password: pw,
                remember: *remember.peek(),
            });
            close();
        };
        let submit_enter = submit.clone();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);

        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text("Archive Password")
                    .font_size(15.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(text),
            )
            .child(
                IconButton::new("close", "Close")
                    .size(26.0)
                    .icon_size(IconSize::Regular)
                    .on_press(move |_| close()),
            );
        let explain = label()
            .width(Size::fill())
            .font_size(12.5)
            .color(if wrong { theme.color(ThemeRole::Danger) } else { muted })
            .text(if wrong {
                format!("The passwords tried did not open {}. Try another.", d.filename)
            } else {
                format!("{} is locked with a password.", d.filename)
            });
        let field = rect()
            .width(Size::fill())
            .height(Size::px(34.0))
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(theme.color(ThemeRole::Hover))
            .main_align(Alignment::center())
            .font_size(13.0)
            .child(
                TextField::new(password)
                    .masked(true)
                    .auto_focus(true)
                    .placeholder("Password".to_string())
                    .width(Size::fill())
                    .background(Color::TRANSPARENT)
                    .focus_background(Color::TRANSPARENT)
                    .color(text)
                    .placeholder_color(muted)
                    .on_submit(move |_: String| submit_enter()),
            );
        let footer = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .spacing(8.0)
            .child(SettingsButton::new("Cancel", move |_| close()))
            .child(SettingsButton::new("Open", move |_| submit()).primary(true));
        let card = GlassPanel::new()
            .width(Size::px(420.0))
            .padding(Gaps::new_all(20.0))
            .spacing(14.0)
            .child(header)
            .child(explain)
            .child(field)
            .child(
                SettingsToggleRow::new("Remember it for other archives", *remember.read(), move |v: bool| {
                    remember.set(v)
                })
                .key("archive-remember"),
            )
            .child(footer);

        PopupPresence::centered(is_open)
            .open_seq(d.id.0)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .backdrop_color(Color::from_argb(70, 0, 0, 0))
            .on_backdrop_mouse_down(move |_| close())
            .on_escape(move |_| close())
            .child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Archive password")
                    .max_width(Size::percent(92.0))
                    .child(card),
            )
            .into_element()
    }
}
