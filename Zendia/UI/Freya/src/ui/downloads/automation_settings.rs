// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads -> Automation: agents managing downloads, the aria2 RPC (on this computer only, off by
//! default: its port, secret token and the web pages allowed to call it), and the command line.

use super::settings::{buttons_row, note, text_row};
use crate::ui::core_view::use_core;
use crate::ui::settings::controls::{
    SettingsButton, SettingsPalette, SettingsToggleRow, settings_card, subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::download_prefs::OutsidePrefs;

#[derive(Clone, PartialEq)]
pub(super) struct AutomationPage;

impl Component for AutomationPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (prefs, running) = {
            let m = core.model().read();
            (m.download_prefs.outside.clone(), m.aria2.clone())
        };
        let mut port = use_state(String::new);
        let mut origins = use_state(String::new);
        let mut synced = use_state(|| None::<OutsidePrefs>);
        if synced.peek().as_ref() != Some(&prefs) {
            synced.set(Some(prefs.clone()));
            port.set(prefs.aria2_port.to_string());
            origins.set(prefs.aria2_origins.join(" "));
        }
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let save = {
            let core = core.clone();
            move |p: OutsidePrefs| {
                core.invoke_or_log(Command::DownloadPrefsSetOutside { prefs: Box::new(p) });
            }
        };
        let (s1, p1) = (save.clone(), prefs.clone());
        let (s2, p2) = (save.clone(), prefs.clone());
        let (s3, p3) = (save.clone(), prefs.clone());
        let c_new = core.clone();
        let rpc_rows: Vec<Element> = match &running {
            Some((p, secret)) => {
                let (copy_url, copy_secret) = (format!("http://127.0.0.1:{p}/jsonrpc"), secret.clone());
                vec![
                    label()
                        .font_size(12.5)
                        .color(text)
                        .text(format!(
                            "Listening on http://127.0.0.1:{p}/jsonrpc (and ws:// for notifications)"
                        ))
                        .into_element(),
                    label()
                        .font_size(12.5)
                        .color(muted)
                        .text(format!("Secret token: {secret}"))
                        .into_element(),
                    buttons_row(vec![
                        SettingsButton::new("Copy address", move |_| {
                            let _ = freya::clipboard::Clipboard::set(copy_url.clone());
                        })
                        .into_element(),
                        SettingsButton::new("Copy secret", move |_| {
                            let _ = freya::clipboard::Clipboard::set(copy_secret.clone());
                        })
                        .into_element(),
                        SettingsButton::new("New secret", move |_| {
                            c_new.invoke_or_log(Command::DownloadAria2NewSecret);
                        })
                        .into_element(),
                    ]),
                ]
            }
            None if prefs.aria2 => vec![note("Starting…")],
            None => Vec::new(),
        };
        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Agents", None),
                SettingsToggleRow::new("Let agents list, add and control downloads", prefs.agents, move |v: bool| {
                    s1(OutsidePrefs { agents: v, ..p1.clone() });
                })
                .description("Zendia's agents, and AI assistants connected to them over MCP. Removing a download asks you first.")
                .key("out-agents")
                .into_element(),
            ]))
            .child(settings_card({
                let mut v = vec![
                    subsection_heading(
                        "aria2 RPC",
                        Some("Programs made to send downloads to aria2 (AriaNg, browser add-ons, scripts) send them to Zendia instead. On this computer only."),
                    ),
                    SettingsToggleRow::new("Answer aria2's JSON-RPC", prefs.aria2, move |v: bool| {
                        s2(OutsidePrefs { aria2: v, ..p2.clone() });
                    })
                    .key("out-aria2")
                    .into_element(),
                ];
                v.extend(rpc_rows);
                v.push(text_row("Port", None, port, "6800", false, palette));
                v.push(text_row(
                    "Web pages allowed",
                    Some("Origins of web front ends allowed to call it, separated by spaces (like https://ariang.example). Pages from elsewhere are refused."),
                    origins,
                    "",
                    false,
                    palette,
                ));
                v.push(buttons_row(vec![SettingsButton::new("Save", move |_| {
                    let port = port.peek().trim().parse().unwrap_or(p3.aria2_port);
                    let origins = origins.peek().split_whitespace().map(str::to_string).collect();
                    s3(OutsidePrefs {
                        aria2_port: port,
                        aria2_origins: origins,
                        ..p3.clone()
                    });
                })
                .into_element()]));
                v
            }))
            .child(settings_card(vec![
                subsection_heading("Command line", None),
                note("zendia --download <address> [--folder F] [--queue Q] [--later] adds a download to the running Zendia (or starts one)."),
                note("zendia-download-cli get <address> downloads without a window; --json prints its progress as JSON lines."),
            ]))
            .into_element()
    }
}
