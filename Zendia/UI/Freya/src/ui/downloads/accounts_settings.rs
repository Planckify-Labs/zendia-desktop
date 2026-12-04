// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads -> Accounts: debrid accounts in the order links go through them, adding one (a code typed
//! on the service's page, a token, or a user name and password), and sending torrents to the first account.

use super::settings::{buttons_row, note, text_row};
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::{KitChip, Spinner};
use crate::ui::settings::controls::{
    SettingsButton, SettingsPalette, SettingsToggleRow, settings_card, subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::debrid::{SERVICES, SignInPhase, SignInWay, service_name, token_page};

/// `2026-12-04` from Unix seconds.
fn date(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

fn open_in_tab(core: &CoreView, url: &str) {
    core.invoke_or_log(Command::TabNew {
        url: Some(url.to_string()),
        after: None,
        activate: true,
    });
}

#[derive(Clone, PartialEq)]
pub(super) struct AccountsPage;

impl Component for AccountsPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut token = use_state(String::new);
        let login = use_state(String::new);
        let mut password = use_state(String::new);
        let (prefs, sign_in, location) = {
            let m = core.model().read();
            (
                m.download_prefs.accounts.clone(),
                m.debrid_sign_in.clone(),
                m.download_network.secret_location.clone(),
            )
        };
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let (c_on, p_on) = (core.clone(), prefs.clone());
        let (c_tor, p_tor) = (core.clone(), prefs.clone());
        let count = prefs.accounts.len();
        let cards: Vec<Element> = prefs
            .accounts
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let (c_up, c_down, c_rm) = (core.clone(), core.clone(), core.clone());
                let id = a.id;
                let premium = match (a.premium, a.premium_until) {
                    (_, Some(t)) => format!("Premium until {}", date(t)),
                    (Some(true), None) => "Premium".to_string(),
                    (Some(false), _) => "Not premium: links are refused".to_string(),
                    (None, _) => "The service doesn't say whether it is premium".to_string(),
                };
                let hosts = match a.hosts.len() {
                    0 => "no hosts listed yet".to_string(),
                    n => format!("{n} hosts"),
                };
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::px(22.0))
                            .font_size(12.0)
                            .color(muted)
                            .text(format!("{}.", i + 1)),
                    )
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                label()
                                    .font_size(13.0)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .color(text)
                                    .text(format!(
                                        "{} · {}",
                                        service_name(&a.service),
                                        if a.name.is_empty() { "your account" } else { &a.name }
                                    )),
                            )
                            .child(
                                label()
                                    .font_size(11.5)
                                    .color(muted)
                                    .text(format!("{premium} · {hosts}")),
                            )
                            .maybe_child(a.problem.clone().map(|p| {
                                label()
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::Danger))
                                    .text(p)
                                    .into_element()
                            })),
                    )
                    .maybe_child((i > 0).then(|| {
                        KitChip::new("Up")
                            .on_press(move |_| {
                                c_up.invoke_or_log(Command::DownloadAccountsMove { id, up: true });
                            })
                            .into_element()
                    }))
                    .maybe_child((i + 1 < count).then(|| {
                        KitChip::new("Down")
                            .on_press(move |_| {
                                c_down.invoke_or_log(Command::DownloadAccountsMove { id, up: false });
                            })
                            .into_element()
                    }))
                    .child(KitChip::new("Remove").on_press(move |_| {
                        c_rm.invoke_or_log(Command::DownloadAccountsRemove { id });
                    }))
                    .into_element()
            })
            .collect();
        let add_chips: Vec<Element> = SERVICES
            .iter()
            .map(|(id, name, _)| {
                let (c, id) = (core.clone(), id.to_string());
                KitChip::new(*name)
                    .selected(sign_in.as_ref().is_some_and(|s| s.service == id))
                    .on_press(move |_| {
                        c.invoke_or_log(Command::DownloadAccountsChoose { service: id.clone() });
                    })
                    .into_element()
            })
            .collect();
        // The sign-in sheet.
        let sheet = sign_in.map(|s| {
            let service = s.service.clone();
            let way = SERVICES.iter().find(|x| x.0 == service).map(|x| x.2).unwrap_or(SignInWay::Token);
            let c_cancel = core.clone();
            let cancel = SettingsButton::new("Cancel", move |_| {
                c_cancel.invoke_or_log(Command::DownloadAccountsCancelSignIn);
            })
            .into_element();
            let mut rows: Vec<Element> = vec![subsection_heading(
                &format!("Add a {} account", service_name(&service)),
                Some("Use only your own account: sharing one or its links breaks the services' terms."),
            )];
            match &s.phase {
                SignInPhase::Choose | SignInPhase::Failed { .. } => {
                    if let SignInPhase::Failed { message } = &s.phase {
                        rows.push(label().font_size(12.0).color(theme.color(ThemeRole::Danger)).text(message.clone()).into_element());
                    }
                    if way == SignInWay::Code {
                        let (c, sv) = (core.clone(), service.clone());
                        rows.push(buttons_row(vec![
                            SettingsButton::new("Sign in in the browser", move |_| {
                                c.invoke_or_log(Command::DownloadAccountsSignIn { service: sv.clone() });
                            })
                            .primary(true)
                            .into_element(),
                        ]));
                        rows.push(note("Or paste your API token:"));
                    }
                    if way == SignInWay::Password {
                        rows.push(text_row("User name", None, login, "", false, palette));
                        rows.push(text_row("Password", None, password, "", true, palette));
                        let (c, sv) = (core.clone(), service.clone());
                        rows.push(buttons_row(vec![
                            SettingsButton::new("Sign in", move |_| {
                                c.invoke_or_log(Command::DownloadAccountsSignInPassword {
                                    service: sv.clone(),
                                    login: login.peek().trim().to_string(),
                                    password: password.peek().clone(),
                                });
                                password.set(String::new());
                            })
                            .primary(true)
                            .into_element(),
                        ]));
                        rows.push(note("Or paste an application key (My Account → API Key at Mega-Debrid); then your password is not kept:"));
                    }
                    rows.push(text_row(
                        if way == SignInWay::Password { "Application key" } else { "API token" },
                        None,
                        token,
                        "",
                        true,
                        palette,
                    ));
                    let (c_find, page) = (core.clone(), token_page(&service));
                    let (c_use, sv) = (core.clone(), service.clone());
                    rows.push(buttons_row(vec![
                        SettingsButton::new("Find my token", move |_| open_in_tab(&c_find, page)).into_element(),
                        SettingsButton::new("Use the token", move |_| {
                            c_use.invoke_or_log(Command::DownloadAccountsAddToken {
                                service: sv.clone(),
                                token: token.peek().clone(),
                            });
                            token.set(String::new());
                        })
                        .into_element(),
                        cancel,
                    ]));
                }
                SignInPhase::Starting | SignInPhase::Checking => {
                    rows.push(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                            .child(label().font_size(12.0).color(muted).text(if matches!(s.phase, SignInPhase::Starting) {
                                "Asking for a code…"
                            } else {
                                "Checking the account…"
                            }))
                            .into_element(),
                    );
                    rows.push(buttons_row(vec![cancel]));
                }
                SignInPhase::Code { user_code, url, expires_at } => {
                    let (c, code, u) = (core.clone(), user_code.clone(), url.clone());
                    rows.push(note(format!("Type this code on {}'s page and allow Zendia:", service_name(&service))));
                    rows.push(
                        label()
                            .font_size(28.0)
                            .font_weight(FontWeight::BOLD)
                            .color(text)
                            .text(user_code.clone())
                            .into_element(),
                    );
                    rows.push(buttons_row(vec![
                        SettingsButton::new("Copy and open", move |_| {
                            let _ = freya::clipboard::Clipboard::set(code.clone());
                            open_in_tab(&c, &u);
                        })
                        .primary(true)
                        .into_element(),
                        cancel,
                    ]));
                    let left = expires_at.saturating_sub(
                        std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    );
                    rows.push(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(8.0)
                            .cross_align(Alignment::center())
                            .child(Spinner::new(14.0, theme.color(ThemeRole::Accent)))
                            .child(label().font_size(12.0).color(muted).text(format!(
                                "Waiting for you to allow Zendia ({} min left); this notices on its own",
                                left.div_ceil(60)
                            )))
                            .into_element(),
                    );
                }
            }
            settings_card(rows)
        });
        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading(
                    "Debrid accounts",
                    Some("A paid account (Real-Debrid, AllDebrid, Premiumize, TorBox, Mega-Debrid) fetches a file host's file on its servers and hands back a direct link, without the host's waits and speed caps. Zendia then downloads it like any file."),
                ),
                SettingsToggleRow::new("Download supported file-host links through these accounts", prefs.enabled, move |v: bool| {
                    c_on.invoke_or_log(Command::DownloadPrefsSetAccounts { enabled: v, torrents: p_on.torrents });
                })
                .key("acc-on")
                .into_element(),
                SettingsToggleRow::new("Let the account fetch torrents and magnet links (no peers)", prefs.torrents, move |v: bool| {
                    c_tor.invoke_or_log(Command::DownloadPrefsSetAccounts { enabled: p_tor.enabled, torrents: v });
                })
                .description("The service downloads the torrent; your computer never connects to its peers.")
                .key("acc-tor")
                .into_element(),
            ]))
            .child(settings_card({
                let mut v = vec![subsection_heading(
                    "Your accounts",
                    Some("Each link uses the earliest account in this list whose service handles its site; every service publishes the sites it handles."),
                )];
                if cards.is_empty() {
                    v.push(note("No account yet."));
                } else {
                    v.extend(cards);
                }
                let c_check = core.clone();
                v.push(buttons_row(vec![SettingsButton::new("Check accounts", move |_| {
                    c_check.invoke_or_log(Command::DownloadAccountsRefresh);
                })
                .into_element()]));
                v.push(note(format!("Sign-ins are kept in: {location}. Settings keep only a reference to them.")));
                v
            }))
            .child(settings_card(vec![
                subsection_heading("Add an account", None),
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .spacing(6.0)
                    .children(add_chips)
                    .into_element(),
            ]))
            .maybe_child(sheet)
            .into_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates_from_unix_seconds() {
        assert_eq!(super::date(0), "1970-01-01");
        assert_eq!(super::date(4_102_444_800), "2100-01-01");
        assert_eq!(super::date(1_796_256_000), "2026-12-03");
    }
}
