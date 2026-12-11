/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Passwords and Autofill: the old Zendia's (Firefox's) Logins and Passwords section, its Exceptions
//! (sites set to Never save), the primary password, and autofill of addresses, cards and form history.

use crate::ui::core_view::use_core;
use crate::ui::kit::text_field::TextField;
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, section_heading_with_action, settings_group_section, subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::settings::SettingsGroupId;

#[derive(Clone, PartialEq)]
pub struct PasswordsGroup;

fn set(core: &crate::ui::core_view::CoreView, key: &str, value: bool) {
    core.invoke_or_log(Command::SettingsSet {
        key: key.to_string(),
        value: value.to_string(),
    });
}

impl Component for PasswordsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut primary_form = use_state(|| false);
        let current = use_state(String::new);
        let new_password = use_state(String::new);
        let confirm = use_state(String::new);
        let message = use_state(|| None::<(bool, String)>);
        let (settings, never_save, has_primary, locked, count) = {
            let model = core.model().read();
            (
                model.settings.clone(),
                model.logins_never_save.clone(),
                model.logins_have_primary_password,
                model.logins_locked,
                model.logins.len(),
            )
        };

        let toggle = |key: &'static str| {
            let core = core.clone();
            move |next: bool| set(&core, key, next)
        };
        let reset_core = core.clone();
        let open_core = core.clone();

        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let input = |state: State<String>, placeholder: &'static str| {
            TextField::new(state)
                .masked(true)
                .placeholder(placeholder)
                .width(Size::px(260.0))
                .background(well)
                .focus_background(well)
                .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                .corner_radius(CornerRadius::new_all(8.0))
                .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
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
            let mut rows = vec![subsection_heading(
                "Primary password",
                Some("Lock your saved logins with a password that is asked for before they fill."),
            )];
            if locked {
                let submit = unlock.clone();
                rows.push(
                    rect()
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
                let mut form = rect().spacing(8.0);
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
            } else {
                rows.push(
                    SettingsButton::new(
                        if has_primary {
                            "Change Primary Password…"
                        } else {
                            "Set a Primary Password…"
                        },
                        move |_| primary_form.set(true),
                    )
                    .into_element(),
                );
            }
            if let Some((ok, text)) = message.read().clone() {
                rows.push(
                    label()
                        .text(text)
                        .font_size(12.0)
                        .color(theme.color(if ok { ThemeRole::Success } else { ThemeRole::Danger }))
                        .into_element(),
                );
            }
            rows
        };

        let mut exception_rows: Vec<Element> = vec![subsection_heading(
            "Exceptions",
            Some("Zendia never offers to save passwords on these sites."),
        )];
        if never_save.is_empty() {
            exception_rows.push(
                label()
                    .text("No sites are set to Never save.")
                    .font_size(12.5)
                    .color(theme.color(ThemeRole::TextMuted))
                    .into_element(),
            );
        }
        for origin in never_save {
            let core = core.clone();
            let remove = origin.clone();
            exception_rows.push(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(origin)
                            .font_size(13.0)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(SettingsButton::new("Remove", move |_| {
                        core.invoke_or_log(Command::LoginNeverSaveRemove { origin: remove.clone() });
                    }))
                    .into_element(),
            );
        }

        rect()
            .width(Size::fill())
            .spacing(22.0)
            .child(section_heading_with_action(
                "Passwords and Autofill",
                Some("Saved logins, generated passwords, addresses, payment cards and form history."),
                Some(
                    SettingsButton::new("Reset defaults", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Passwords,
                        });
                    })
                    .into_element(),
                ),
            ))
            .child(settings_group_section(vec![
                subsection_heading("Logins and passwords", None),
                SettingsCheckboxRow::new(
                    "Ask to save passwords",
                    settings.passwords_remember,
                    toggle("passwords.remember"),
                )
                .into_element(),
                SettingsCheckboxRow::new(
                    "Fill usernames and passwords automatically",
                    settings.passwords_autofill,
                    toggle("passwords.autofill"),
                )
                .indent(true)
                .into_element(),
                SettingsCheckboxRow::new(
                    "Suggest and generate strong passwords",
                    settings.passwords_generate,
                    toggle("passwords.generate"),
                )
                .indent(true)
                .into_element(),
                SettingsCheckboxRow::new(
                    "Show alerts about passwords for breached websites",
                    settings.passwords_breach_alerts,
                    toggle("passwords.breach_alerts"),
                )
                .indent(true)
                .into_element(),
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .spacing(10.0)
                    .child(
                        SettingsButton::new("Saved Passwords…", move |_| {
                            open_core.invoke_or_log(Command::PasswordsOpen);
                        })
                        .icon("passwords"),
                    )
                    .child(
                        label()
                            .text(match count {
                                0 => "No saved logins".to_string(),
                                1 => "1 saved login".to_string(),
                                n => format!("{n} saved logins"),
                            })
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .into_element(),
            ]))
            .child(settings_group_section(exception_rows))
            .child(PasskeysSection)
            .child(settings_group_section(primary_rows))
            .child(settings_group_section(vec![
                subsection_heading("Autofill", None),
                SettingsCheckboxRow::new(
                    "Save and fill addresses",
                    settings.autofill_addresses,
                    toggle("autofill.addresses"),
                )
                .into_element(),
                SettingsCheckboxRow::new(
                    "Save and fill payment methods",
                    settings.autofill_cards,
                    toggle("autofill.cards"),
                )
                .into_element(),
                SettingsCheckboxRow::new(
                    "Remember search and form history",
                    settings.form_history,
                    toggle("privacy.form_history"),
                )
                .into_element(),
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
        let muted = |text: &str| {
            label()
                .text(text.to_string())
                .font_size(12.5)
                .color(theme.color(ThemeRole::TextMuted))
                .into_element()
        };
        let mut rows = vec![subsection_heading(
            "Passkeys",
            Some("Passkeys sign you in without a password. Zendia keeps them in your keyring, behind their PIN."),
        )];
        if list.loading && list.passkeys.is_empty() {
            rows.push(muted("Reading your passkeys\u{2026}"));
        } else if list.failed {
            let retry = core.clone();
            rows.push(muted(
                "Zendia could not read your passkeys. The keyring that keeps them can be locked.",
            ));
            rows.push(
                SettingsButton::new("Try Again", move |_| {
                    retry.invoke_or_log(Command::PasskeysLoad);
                })
                .into_element(),
            );
        } else if !list.available && !list.loading {
            rows.push(muted(
                "This system has no keyring (Secret Service) for Zendia to keep passkeys in.",
            ));
        } else if list.passkeys.is_empty() {
            rows.push(muted("No passkeys saved."));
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
        for passkey in list.passkeys {
            let remove_core = core.clone();
            let id = passkey.id.clone();
            let dates = passkey.dates();
            rows.push(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .spacing(10.0)
                    .child(
                        crate::ui::kit::Icon::new("passkey")
                            .size(crate::ui::kit::IconSize::Regular)
                            .role(ThemeRole::TextMuted),
                    )
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                label()
                                    .width(Size::fill())
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .text(if passkey.account.is_empty() {
                                        passkey.site.clone()
                                    } else {
                                        format!("{} \u{2014} {}", passkey.site, passkey.account)
                                    })
                                    .font_size(13.0)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .maybe_child((!dates.is_empty()).then(|| {
                                label()
                                    .text(dates)
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::TextMuted))
                            })),
                    )
                    .child(
                        SettingsButton::new("Remove", move |_| {
                            remove_core.invoke_or_log(Command::PasskeyRemove { id: id.clone() });
                        })
                        .danger(true),
                    )
                    .into_element(),
            );
        }
        settings_group_section(rows)
    }
}
