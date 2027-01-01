/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Passwords and Autofill: the old Zendia's (Firefox's) Logins and Passwords section, its Exceptions
//! (sites set to Never save), the primary password, and autofill of addresses, cards and form history.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::settings::controls::{
    SettingsButton, action_row, quiet_note, section_heading_with_action, settings_card, settings_group_section,
    site_line, subsection_heading,
};
use crate::ui::settings::tiles::{SettingTile, tile_grid, use_page_width};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::settings::SettingsGroupId;

#[derive(Clone, PartialEq)]
pub struct PasswordsGroup;

impl Component for PasswordsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let width = use_page_width();
        let mut primary_form = use_state(|| false);
        let current = use_state(String::new);
        let new_password = use_state(String::new);
        let confirm = use_state(String::new);
        let message = use_state(|| None::<(bool, String)>);
        let (never_save, has_primary, locked, count) = {
            let model = core.model().read();
            (
                model.logins_never_save.clone(),
                model.logins_have_primary_password,
                model.logins_locked,
                model.logins.len(),
            )
        };

        let reset_core = core.clone();
        let open_core = core.clone();

        let input = |state: State<String>, placeholder: &'static str| {
            WellField::new(state, placeholder).masked(true).width(Size::px(260.0))
        };

        let primary_core = core.clone();
        let submit_primary = move |remove: bool| {
            let (mut message, mut primary_form) = (message, primary_form);
            let (cur, new, again) = (
                current.peek().clone(),
                new_password.peek().clone(),
                confirm.peek().clone(),
            );
            if !remove && new != again {
                message.set(Some((false, "The passwords don't match.".to_string())));
                return;
            }
            if !remove && new.is_empty() {
                message.set(Some((false, "Enter a new primary password.".to_string())));
                return;
            }
            let result = primary_core.invoke(Command::PasswordsSetPrimary {
                current: (!cur.is_empty()).then_some(cur),
                new: (!remove).then_some(new),
            });
            match result {
                Ok(()) => {
                    let (mut a, mut b, mut c) = (current, new_password, confirm);
                    a.set(String::new());
                    b.set(String::new());
                    c.set(String::new());
                    primary_form.set(false);
                    message.set(Some((
                        true,
                        if remove {
                            "Primary password removed.".to_string()
                        } else {
                            "Primary password changed.".to_string()
                        },
                    )));
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
        };
        let unlock_core = core.clone();
        let unlock = move |_| {
            let mut message = message;
            let password = current.peek().clone();
            match unlock_core.invoke(Command::PasswordsUnlock { password }) {
                Ok(()) => {
                    let mut c = current;
                    c.set(String::new());
                    message.set(Some((true, "Saved passwords unlocked.".to_string())));
                }
                Err(error) => message.set(Some((false, error.to_string()))),
            }
        };

        let primary_rows: Vec<Element> = {
            let mut rows = vec![action_row(
                "lock",
                has_primary,
                "Primary password",
                Some(if locked {
                    "Your saved logins are locked."
                } else if has_primary {
                    "Asked for before your saved logins fill in."
                } else {
                    "One password that locks all the others."
                }),
                if locked || *primary_form.read() {
                    Vec::new()
                } else {
                    vec![
                        SettingsButton::new(if has_primary { "Change…" } else { "Set…" }, move |_| {
                            primary_form.set(true);
                        })
                        .into_element(),
                    ]
                },
            )];
            if locked {
                let submit = unlock.clone();
                rows.push(
                    rect()
                        .padding(Gaps::new(2.0, 8.0, 6.0, 56.0))
                        .direction(Direction::Horizontal)
                        .spacing(8.0)
                        .cross_align(Alignment::Center)
                        .child(input(current, "Primary password").on_submit(submit.clone()))
                        .child(SettingsButton::new("Unlock", move |_| submit(String::new())).primary(true))
                        .into_element(),
                );
            } else if *primary_form.read() {
                let change = submit_primary.clone();
                let remove = submit_primary.clone();
                let mut form = rect().padding(Gaps::new(2.0, 8.0, 6.0, 56.0)).spacing(8.0);
                if has_primary {
                    form = form.child(input(current, "Current password"));
                }
                form = form
                    .child(input(new_password, "New password"))
                    .child(input(confirm, "New password again"))
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .spacing(8.0)
                            .child(SettingsButton::new("Cancel", move |_| primary_form.set(false)))
                            .maybe_child(
                                has_primary.then(|| SettingsButton::new("Remove", move |_| remove(true)).danger(true)),
                            )
                            .child(SettingsButton::new("Save", move |_| change(false)).primary(true)),
                    );
                rows.push(form.into_element());
            }
            if let Some((ok, text)) = message.read().clone() {
                rows.push(
                    rect()
                        .padding(Gaps::new(0.0, 8.0, 4.0, 56.0))
                        .child(label().text(text).font_size(12.0).color(theme.color(if ok {
                            ThemeRole::Success
                        } else {
                            ThemeRole::Danger
                        })))
                        .into_element(),
                );
            }
            rows
        };

        let mut exception_rows: Vec<Element> = vec![action_row(
            "block",
            false,
            "Never saved",
            Some(if never_save.is_empty() {
                "Websites where you choose Never show here."
            } else {
                "Zendia does not offer to save passwords on these websites."
            }),
            Vec::new(),
        )];
        for origin in never_save {
            let core = core.clone();
            let remove = origin.clone();
            exception_rows.push(site_line(
                &theme,
                format!("never-{origin}"),
                origin,
                vec![
                    SettingsButton::new("Remove", move |_| {
                        core.invoke_or_log(Command::LoginNeverSaveRemove { origin: remove.clone() });
                    })
                    .into_element(),
                ],
            ));
        }

        let tile =
            |setting, icon, title, detail: &str| SettingTile::new(setting, icon, title).detail(detail).into_element();
        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading_with_action(
                "Passwords and Autofill",
                Some("What Zendia remembers and fills in for you."),
                Some(
                    SettingsButton::new("Reset", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Passwords,
                        });
                    })
                    .icon("reset")
                    .into_element(),
                ),
            ))
            .child(settings_group_section(vec![
                subsection_heading("Logins", None),
                settings_card(vec![action_row(
                    "key",
                    false,
                    &match count {
                        0 => "No saved logins".to_string(),
                        1 => "1 saved login".to_string(),
                        n => format!("{n} saved logins"),
                    },
                    Some("To look up, change or remove."),
                    vec![
                        SettingsButton::new("Saved Passwords…", move |_| {
                            open_core.invoke_or_log(Command::PasswordsOpen);
                        })
                        .into_element(),
                    ],
                )]),
                tile_grid(
                    width,
                    vec![
                        tile(
                            "passwords.remember",
                            "save",
                            "Ask to save",
                            "After you sign in somewhere new",
                        ),
                        tile(
                            "passwords.autofill",
                            "text-cursor",
                            "Fill in by itself",
                            "Usernames and passwords, where you have been before",
                        ),
                        tile(
                            "passwords.generate",
                            "sparkles",
                            "Suggest strong passwords",
                            "Long ones, made for each website",
                        ),
                        tile(
                            "passwords.breach_alerts",
                            "warning",
                            "Warn about breaches",
                            "When a website you use has lost passwords",
                        ),
                    ],
                ),
                settings_card(primary_rows),
                settings_card(exception_rows),
            ]))
            .child(PasskeysSection)
            .child(settings_group_section(vec![
                subsection_heading("Forms", None),
                tile_grid(
                    width,
                    vec![
                        tile(
                            "autofill.addresses",
                            "address-card",
                            "Addresses",
                            "Save them, and fill them in",
                        ),
                        tile(
                            "autofill.cards",
                            "payment-card",
                            "Payment cards",
                            "Save them, and fill them in",
                        ),
                        tile(
                            "privacy.form_history",
                            "history",
                            "What you typed before",
                            "Offered again in search fields and forms",
                        ),
                    ],
                ),
            ]))
    }
}

/// The passkeys Zendia keeps (the engine's built-in authenticator, in the keyring), each with Remove. Removing them
/// all is also how a forgotten passkey PIN is replaced: with none kept, the next passkey asks for a new PIN.
#[derive(Clone, PartialEq)]
struct PasskeysSection;

impl Component for PasskeysSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        // NB: Opening the group reads them; the keyring can ask the user to unlock it.
        let load_core = core.clone();
        use_hook(move || load_core.invoke_or_log(Command::PasskeysLoad));
        let list = core.model().read().stored_passkeys.clone().unwrap_or_default();
        let retry = core.clone();
        let mut rows: Vec<Element> = vec![action_row(
            "passkey",
            false,
            &match list.passkeys.len() {
                0 => "No passkeys saved".to_string(),
                1 => "1 passkey".to_string(),
                n => format!("{n} passkeys"),
            },
            Some("They sign you in without a password. Zendia keeps them in your keyring, behind their PIN."),
            if list.failed {
                vec![
                    SettingsButton::new("Try Again", move |_| {
                        retry.invoke_or_log(Command::PasskeysLoad);
                    })
                    .into_element(),
                ]
            } else {
                Vec::new()
            },
        )];
        if list.loading && list.passkeys.is_empty() {
            rows.push(quiet_note("Reading your passkeys\u{2026}"));
        } else if list.failed {
            rows.push(quiet_note(
                "Zendia could not read your passkeys. The keyring that keeps them can be locked.",
            ));
        } else if !list.available && !list.loading {
            rows.push(quiet_note(
                "This system has no keyring (Secret Service) for Zendia to keep passkeys in.",
            ));
        }
        if list.remove_failed {
            rows.push(
                label()
                    .text("That passkey could not be removed.")
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
                    .into_element(),
            );
        }
        let tz = zendia_browser_core::downloads::scheduler::system_time_zone();
        for passkey in list.passkeys {
            let remove_core = core.clone();
            let id = passkey.id.clone();
            let dates = passkey.dates(&tz);
            let name = if passkey.account.is_empty() {
                passkey.site.clone()
            } else {
                format!("{}, {}", passkey.site, passkey.account)
            };
            let name = if dates.is_empty() {
                name
            } else {
                format!("{name} \u{00b7} {dates}")
            };
            rows.push(site_line(
                &theme,
                format!("passkey-{}", passkey.id),
                name,
                vec![
                    SettingsButton::new("Remove", move |_| {
                        remove_core.invoke_or_log(Command::PasskeyRemove { id: id.clone() });
                    })
                    .danger(true)
                    .into_element(),
                ],
            ));
        }
        settings_group_section(vec![subsection_heading("Passkeys", None), settings_card(rows)])
    }
}
