/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Sync: Mozilla / Firefox Account sign-in, device name editing, Sync Now + last synced status,
//! "Choose what to sync" (including Zen Spaces & unpinned tabs), connected devices list, and Disconnect / Sign Out.

use crate::ui::core_view::use_core;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{AnimatedIcon, Icon, IconSize, mix_color};
use crate::ui::settings::controls::{
    ServiceStatusBanner, SettingsButton, SettingsCheckboxRow, SettingsPalette, SettingsToggleRow,
    section_heading_with_action, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::sync::{AccountAvatar, format_relative_sync_time};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{ServiceId, ServiceStatus};
use zendia_browser_core::sync::{
    SyncAccountStatus, SyncDevice, SyncEnginesConfig, is_chrome_web_store_extension,
};

#[derive(Clone, PartialEq)]
pub struct SyncGroup;

impl Component for SyncGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut editing_device_name = use_state(|| false);
        let mut device_name_draft = use_state(String::new);

        let (sync, service_status, chrome_extension_count) = {
            let model = core.model().read();
            let svc = model
                .services
                .iter()
                .find(|s| s.service == ServiceId::SyncServer)
                .map(|s| s.status.clone())
                .unwrap_or(ServiceStatus::Running);
            let chrome_exts = model
                .extensions
                .iter()
                .filter(|ext| is_chrome_web_store_extension(ext))
                .count();
            (model.sync.clone(), svc, chrome_exts)
        };

        let service_stopped = matches!(service_status, ServiceStatus::Stopped { .. });
        let show_service_banner = !matches!(service_status, ServiceStatus::Running);
        let signed_in = sync.status == SyncAccountStatus::SignedIn;
        let text_color = theme.color(ThemeRole::Text);
        let muted_color = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);
        let danger = theme.color(ThemeRole::Danger);
        let warning = theme.color(ThemeRole::Warning);

        let heading_action: Option<Element> = if signed_in && sync.sync_enabled {
            let sync_core = core.clone();
            Some(
                SettingsButton::new(if sync.syncing { "Syncing\u{2026}" } else { "Sync Now" }, move |_| {
                    sync_core.invoke_or_log(Command::SyncNow);
                })
                .icon("sync")
                .disabled(sync.syncing || service_stopped)
                .into_element(),
            )
        } else {
            None
        };

        let mut sections: Vec<Element> = vec![section_heading_with_action(
            "Sync",
            Some("Mozilla account, connected devices, and what syncs across your browsers."),
            heading_action,
        )];

        if show_service_banner {
            let restart_core = core.clone();
            sections.push(
                ServiceStatusBanner {
                    service: ServiceId::SyncServer,
                    status: service_status.clone(),
                    on_restart: EventHandler::new(move |_| {
                        restart_core.invoke_or_log(Command::SyncRestartService);
                    }),
                }
                .into_element(),
            );
        }

        // --- 1. Account section ---
        let account_card: Element = match sync.status {
            SyncAccountStatus::NotConfigured | SyncAccountStatus::SignedOut => {
                let signin_core = core.clone();
                settings_card(vec![
                    rect()
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(14.0)
                        .child(AccountAvatar::from_sync(&sync, service_stopped, 44.0))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(4.0)
                                .child(
                                    label()
                                        .text("Take Your Web With You")
                                        .font_size(15.0)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(text_color),
                                )
                                .child(
                                    label()
                                        .width(Size::fill())
                                        .text("Synchronize your bookmarks, history, tabs, passwords, add-ons, settings, and spaces across all your devices.")
                                        .font_size(12.5)
                                        .line_height(1.4)
                                        .color(muted_color),
                                ),
                        )
                        .into_element(),
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(
                            SettingsButton::new("Sign in to sync\u{2026}", move |_| {
                                signin_core.invoke_or_log(Command::AccountSignIn {
                                    entrypoint: Some("settings".to_string()),
                                });
                            })
                            .icon("account")
                            .primary(true)
                            .disabled(service_stopped),
                        )
                        .into_element(),
                ])
            }
            SyncAccountStatus::NotVerified | SyncAccountStatus::LoginFailed => {
                let is_reauth = sync.status == SyncAccountStatus::LoginFailed;
                let email = sync.email.clone().unwrap_or_else(|| "your account".to_string());
                let badge_color = if is_reauth { danger } else { warning };
                let heading = if is_reauth {
                    format!("You\u{2019}re signed out of {email}")
                } else {
                    format!("{email} isn\u{2019}t confirmed yet")
                };
                let desc = if is_reauth {
                    "Sign back in to reconnect and start syncing your data."
                } else {
                    "Check your inbox to confirm your account and make it official."
                };
                let primary_label = if is_reauth { "Sign in" } else { "Verify Account" };
                let cta_core = core.clone();
                let signout_core = core.clone();

                let mut card_rows: Vec<Element> = vec![
                    rect()
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(14.0)
                        .child(AccountAvatar::from_sync(&sync, service_stopped, 44.0))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(3.0)
                                .child(
                                    label()
                                        .text(heading)
                                        .font_size(14.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(badge_color),
                                )
                                .child(
                                    label()
                                        .width(Size::fill())
                                        .text(desc)
                                        .font_size(12.5)
                                        .line_height(1.4)
                                        .color(muted_color),
                                ),
                        )
                        .into_element(),
                ];

                if let Some(err) = &sync.last_error {
                    card_rows.push(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(mix_color(Color::TRANSPARENT, danger, 0.14))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(Icon::new("warning").size(IconSize::Regular).color(danger))
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .text(err.clone())
                                    .font_size(12.0)
                                    .color(danger),
                            )
                            .into_element(),
                    );
                }

                card_rows.push(
                    rect()
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(
                            SettingsButton::new(primary_label, move |_| {
                                // Both LoginFailed and NotVerified must enter an OAuth WebChannel flow
                                // (matching Firefox `STATUS_NOT_VERIFIED` -> `openFxAEmailFirstPage`),
                                // since `/settings` has no OAuth params and cannot complete `oauth_login`.
                                cta_core.invoke_or_log(Command::AccountReconnect);
                            })
                            .primary(true),
                        )
                        .child(
                            SettingsButton::new("Sign Out\u{2026}", move |_| {
                                signout_core.invoke_or_log(Command::SyncPromptSignOut);
                            })
                            .danger(true),
                        )
                        .into_element(),
                );

                settings_card(card_rows)
            }
            SyncAccountStatus::SignedIn => {
                let primary_name = sync.account_label().unwrap_or("Firefox Account").to_string();
                let show_email = sync.email.as_deref().filter(|e| *e != primary_name).map(str::to_string);
                let status_pill_text = if sync.syncing {
                    "Syncing\u{2026}"
                } else if sync.sync_enabled {
                    "Syncing is ON"
                } else {
                    "Syncing is OFF"
                };
                let status_pill_color = if sync.sync_enabled { accent } else { muted_color };
                let last_sync_text = if sync.sync_enabled {
                    format!("Last synced: {}", format_relative_sync_time(sync.last_sync_unix))
                } else {
                    "Turn on sync to get your bookmarks, passwords, history, and more on this device.".to_string()
                };

                let sync_core = core.clone();
                let manage_core = core.clone();
                let disconnect_core = core.clone();
                let signout_core = core.clone();
                let sync_enabled = sync.sync_enabled;

                let mut card_rows: Vec<Element> = vec![
                    rect()
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(14.0)
                        .child(AccountAvatar::from_sync(&sync, service_stopped, 46.0))
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(3.0)
                                .child(
                                    rect()
                                        .direction(Direction::Horizontal)
                                        .cross_align(Alignment::center())
                                        .spacing(8.0)
                                        .child(
                                            label()
                                                .text(primary_name)
                                                .font_size(15.0)
                                                .font_weight(FontWeight::SEMI_BOLD)
                                                .color(text_color)
                                                .max_lines(1),
                                        )
                                        .child(
                                            rect()
                                                .padding(Gaps::new(2.0, 8.0, 2.0, 8.0))
                                                .corner_radius(CornerRadius::new_all(999.0))
                                                .background(mix_color(Color::TRANSPARENT, status_pill_color, 0.18))
                                                .direction(Direction::Horizontal)
                                                .cross_align(Alignment::center())
                                                .spacing(5.0)
                                                .maybe_child(sync.syncing.then(|| {
                                                    AnimatedIcon::new("sync")
                                                        .size(IconSize::Small)
                                                        .color(status_pill_color)
                                                        .active(true)
                                                }))
                                                .child(
                                                    label()
                                                        .text(status_pill_text)
                                                        .font_size(11.0)
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .color(status_pill_color),
                                                ),
                                        ),
                                )
                                .maybe_child(
                                    show_email
                                        .map(|em| label().text(em).font_size(12.5).color(muted_color).max_lines(1)),
                                )
                                .child(
                                    label()
                                        .text(last_sync_text)
                                        .font_size(12.0)
                                        .color(muted_color)
                                        .max_lines(2),
                                ),
                        )
                        .into_element(),
                ];

                if let Some(err) = &sync.last_error {
                    card_rows.push(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                            .corner_radius(CornerRadius::new_all(8.0))
                            .background(mix_color(Color::TRANSPARENT, danger, 0.14))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(Icon::new("warning").size(IconSize::Regular).color(danger))
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .text(err.clone())
                                    .font_size(12.0)
                                    .color(danger),
                            )
                            .into_element(),
                    );
                }

                card_rows.push(
                    rect()
                        .direction(Direction::Horizontal)
                        .content(Content::wrap())
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .margin(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .child(if sync_enabled {
                            SettingsButton::new(if sync.syncing { "Syncing\u{2026}" } else { "Sync Now" }, move |_| {
                                sync_core.invoke_or_log(Command::SyncNow);
                            })
                            .icon("sync")
                            .primary(true)
                            .disabled(sync.syncing || service_stopped)
                        } else {
                            SettingsButton::new("Turn on syncing", move |_| {
                                sync_core.invoke_or_log(Command::SyncTurnOn);
                            })
                            .icon("sync")
                            .primary(true)
                            .disabled(service_stopped)
                        })
                        .child(
                            SettingsButton::new("Manage account", move |_| {
                                manage_core.invoke_or_log(Command::AccountManage);
                            })
                            .icon("account"),
                        )
                        .maybe_child(sync_enabled.then(|| {
                            SettingsButton::new("Disconnect\u{2026}", move |_| {
                                disconnect_core.invoke_or_log(Command::SyncPromptDisconnect);
                            })
                            .icon("sync-off")
                        }))
                        .child(
                            SettingsButton::new("Sign Out\u{2026}", move |_| {
                                signout_core.invoke_or_log(Command::SyncPromptSignOut);
                            })
                            .danger(true),
                        )
                        .into_element(),
                );

                settings_card(card_rows)
            }
        };

        sections.push(settings_group_section(vec![
            subsection_heading("Account", None),
            account_card,
        ]));

        // --- 2. Device Name ---
        if signed_in {
            let is_editing = *editing_device_name.read();
            let current_name = sync.device_name.clone();
            let device_row: Element = if is_editing {
                let save_core = core.clone();
                let save_core_submit = core.clone();
                settings_card(vec![
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(
                            TextField::new(device_name_draft)
                                .placeholder("Device Name")
                                .width(Size::flex(1.0))
                                .background(palette.input_bg)
                                .focus_background(palette.input_bg)
                                .border(palette.input_border, 1.0)
                                .focus_border(accent, 1.5)
                                .corner_radius(CornerRadius::new_all(8.0))
                                .padding(Gaps::new(7.0, 10.0, 7.0, 10.0))
                                .on_submit(move |next_name: String| {
                                    let trimmed = next_name.trim().to_string();
                                    if !trimmed.is_empty() {
                                        save_core_submit.invoke_or_log(Command::SyncSetDeviceName { name: trimmed });
                                        editing_device_name.set(false);
                                    }
                                }),
                        )
                        .child(
                            SettingsButton::new("Save", move |_| {
                                let trimmed = device_name_draft.peek().trim().to_string();
                                if !trimmed.is_empty() {
                                    save_core.invoke_or_log(Command::SyncSetDeviceName { name: trimmed });
                                    editing_device_name.set(false);
                                }
                            })
                            .primary(true),
                        )
                        .child(SettingsButton::new("Cancel", move |_| {
                            editing_device_name.set(false);
                        }))
                        .into_element(),
                ])
            } else {
                let start_name = current_name.clone();
                settings_card(vec![
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .main_align(Alignment::SpaceBetween)
                        .spacing(12.0)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(10.0)
                                .child(Icon::new("device-desktop").size(IconSize::Regular).color(muted_color))
                                .child(
                                    label()
                                        .text(current_name)
                                        .font_size(13.5)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(text_color)
                                        .max_lines(1),
                                ),
                        )
                        .child(SettingsButton::new("Change Device Name\u{2026}", move |_| {
                            device_name_draft.set(start_name.clone());
                            editing_device_name.set(true);
                        }))
                        .into_element(),
                ])
            };

            sections.push(settings_group_section(vec![
                subsection_heading(
                    "Device Name",
                    Some("How this computer appears to your other connected devices."),
                ),
                device_row,
            ]));
        }

        // --- 3. Choose what to sync ---
        if signed_in {
            let eng: SyncEnginesConfig = sync.engines;
            let engines_disabled = !sync.sync_enabled || service_stopped;

            let set_engine = |patch: fn(bool) -> Command| {
                let core = core.clone();
                move |next: bool| {
                    core.invoke_or_log(patch(next));
                }
            };

            let mut sync_items: Vec<Element> = vec![
                subsection_heading(
                    "Data syncing on this device",
                    Some("You are syncing these items across all your connected devices:"),
                ),
                settings_card({
                    let mut spaces_rows = vec![
                        SettingsToggleRow::new(
                            "Sync your sidebar across devices",
                            eng.spaces,
                            set_engine(|v| Command::SyncSetEngines {
                                bookmarks: None,
                                history: None,
                                passwords: None,
                                addons: None,
                                prefs: None,
                                tabs: None,
                                spaces: Some(v),
                                spaces_normal_tabs: None,
                                addresses: None,
                                creditcards: None,
                            }),
                        )
                        .description("Keep your workspaces, pinned tabs and folders in sync on all your devices through your Mozilla account.")
                        .disabled(engines_disabled)
                        .key("sync-eng-spaces")
                        .into_element(),
                    ];
                    if eng.spaces {
                        spaces_rows.push(
                            SettingsCheckboxRow::new(
                                "Include unpinned tabs",
                                eng.spaces_normal_tabs,
                                set_engine(|v| Command::SyncSetEngines {
                                    bookmarks: None,
                                    history: None,
                                    passwords: None,
                                    addons: None,
                                    prefs: None,
                                    tabs: None,
                                    spaces: None,
                                    spaces_normal_tabs: Some(v),
                                    addresses: None,
                                    creditcards: None,
                                }),
                            )
                            .description(
                                "Also sync the regular tabs of each space, not just your pinned tabs and folders.",
                            )
                            .indent(true)
                            .disabled(engines_disabled)
                            .key("sync-eng-spaces-normal")
                            .into_element(),
                        );
                    }
                    spaces_rows
                }),
            ];

            sync_items.push(settings_card(vec![
                SettingsCheckboxRow::new(
                    "Bookmarks",
                    eng.bookmarks,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: Some(v),
                        history: None,
                        passwords: None,
                        addons: None,
                        prefs: None,
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: None,
                    }),
                )
                .disabled(engines_disabled)
                .key("sync-eng-bookmarks")
                .into_element(),
                SettingsCheckboxRow::new(
                    "History",
                    eng.history,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: Some(v),
                        passwords: None,
                        addons: None,
                        prefs: None,
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: None,
                    }),
                )
                .description("Browsing history and saved form history.")
                .disabled(engines_disabled)
                .key("sync-eng-history")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Open tabs",
                    eng.tabs,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: None,
                        passwords: None,
                        addons: None,
                        prefs: None,
                        tabs: Some(v),
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: None,
                    }),
                )
                .description("A list of what\u{2019}s open on all synced devices.")
                .disabled(engines_disabled)
                .key("sync-eng-tabs")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Passwords",
                    eng.passwords,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: None,
                        passwords: Some(v),
                        addons: None,
                        prefs: None,
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: None,
                    }),
                )
                .description("Passwords you\u{2019}ve saved, end-to-end encrypted.")
                .disabled(engines_disabled)
                .key("sync-eng-passwords")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Addresses",
                    eng.addresses,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: None,
                        passwords: None,
                        addons: None,
                        prefs: None,
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: Some(v),
                        creditcards: None,
                    }),
                )
                .description("Postal addresses you\u{2019}ve saved.")
                .disabled(engines_disabled)
                .key("sync-eng-addresses")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Payment methods",
                    eng.creditcards,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: None,
                        passwords: None,
                        addons: None,
                        prefs: None,
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: Some(v),
                    }),
                )
                .description("Names, card numbers, and expiry dates.")
                .disabled(engines_disabled)
                .key("sync-eng-creditcards")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Add-ons",
                    eng.addons,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: None,
                        passwords: None,
                        addons: Some(v),
                        prefs: None,
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: None,
                    }),
                )
                .description(
                    "Firefox Add-ons (addons.mozilla.org) and extension storage. Extensions installed from the Chrome Web Store will not be synced.",
                )
                .disabled(engines_disabled)
                .key("sync-eng-addons")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Settings",
                    eng.prefs,
                    set_engine(|v| Command::SyncSetEngines {
                        bookmarks: None,
                        history: None,
                        passwords: None,
                        addons: None,
                        prefs: Some(v),
                        tabs: None,
                        spaces: None,
                        spaces_normal_tabs: None,
                        addresses: None,
                        creditcards: None,
                    }),
                )
                .description("Zendia and Firefox-compatible settings you\u{2019}ve changed.")
                .disabled(engines_disabled)
                .key("sync-eng-prefs")
                .into_element(),
            ]));

            if chrome_extension_count > 0 {
                let notice = if chrome_extension_count == 1 {
                    "1 extension installed from the Chrome Web Store on this device will not be synced. Only Firefox Add-ons from addons.mozilla.org sync across devices."
                        .to_string()
                } else {
                    format!(
                        "{chrome_extension_count} extensions installed from the Chrome Web Store on this device will not be synced. Only Firefox Add-ons from addons.mozilla.org sync across devices."
                    )
                };
                sync_items.push(
                    rect()
                        .key("sync-chrome-ext-notice")
                        .width(Size::fill())
                        .padding(Gaps::new(9.0, 12.0, 9.0, 12.0))
                        .corner_radius(CornerRadius::new_all(10.0))
                        .background(mix_color(Color::TRANSPARENT, warning, 0.14))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(Icon::new("info").size(IconSize::Regular).color(warning))
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(notice)
                                .font_size(12.0)
                                .line_height(1.35)
                                .color(text_color),
                        )
                        .into_element(),
                );
            }

            sections.push(settings_group_section(sync_items));
        }

        // --- 4. Connected Devices ---
        if signed_in {
            let refresh_core = core.clone();
            let manage_dev_core = core.clone();
            let synced_tabs_core = core.clone();

            let mut device_rows: Vec<Element> = if sync.devices.is_empty() {
                vec![
                    label()
                        .text("No connected devices reported yet.")
                        .font_size(12.5)
                        .color(muted_color)
                        .into_element(),
                ]
            } else {
                sync.devices
                    .iter()
                    .map(|dev| {
                        SyncDeviceSettingsRow {
                            device: dev.clone(),
                            key: DiffKey::from(&format!("sync-dev-{}", dev.id)),
                        }
                        .into_element()
                    })
                    .collect()
            };

            device_rows.push(
                rect()
                    .direction(Direction::Horizontal)
                    .content(Content::wrap())
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .margin(Gaps::new(6.0, 0.0, 0.0, 0.0))
                    .child(
                        SettingsButton::new("Connect another device", move |_| {
                            manage_dev_core.invoke_or_log(Command::SyncManageDevices);
                        })
                        .icon("device-phone"),
                    )
                    .child(
                        SettingsButton::new("Refresh devices", move |_| {
                            refresh_core.invoke_or_log(Command::SyncRefreshDevices);
                        })
                        .icon("sync")
                        .disabled(service_stopped),
                    )
                    .child(
                        SettingsButton::new("View Synced Tabs", move |_| {
                            synced_tabs_core.invoke_or_log(Command::SyncedTabsOpen);
                        })
                        .icon("synced-tabs"),
                    )
                    .into_element(),
            );

            sections.push(settings_group_section(vec![
                subsection_heading(
                    "Connected devices",
                    Some("Devices signed in to your Mozilla account and available for Send Tab."),
                ),
                settings_card(device_rows),
            ]));
        }

        // --- 5. Key Storage info ---
        if !sync.secret_storage_location.is_empty() {
            sections.push(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .padding(Gaps::new(2.0, 4.0, 2.0, 4.0))
                    .child(Icon::new("lock").size(IconSize::Small).color(muted_color))
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(format!(
                                "Account tokens and Sync encryption keys are stored in {}. Private windows never sync.",
                                sync.secret_storage_location
                            ))
                            .font_size(11.5)
                            .line_height(1.35)
                            .color(muted_color),
                    )
                    .into_element(),
            );
        }

        rect().width(Size::fill()).spacing(22.0).children(sections)
    }
}

#[derive(Clone, PartialEq)]
struct SyncDeviceSettingsRow {
    device: SyncDevice,
    key: DiffKey,
}

impl KeyExt for SyncDeviceSettingsRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SyncDeviceSettingsRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let muted = theme.color(ThemeRole::TextMuted);
        let accent = theme.color(ThemeRole::Accent);

        let cap_text = match (self.device.send_tab_capable, self.device.close_tab_capable) {
            (true, true) => Some("Send & Close Tab"),
            (true, false) => Some("Send Tab"),
            (false, true) => Some("Close Tab"),
            (false, false) => None,
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 4.0, 6.0, 4.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(10.0)
            .child(
                Icon::new(self.device.device_type.icon_name())
                    .size(IconSize::Regular)
                    .color(muted),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.0)
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(
                                label()
                                    .text(self.device.name.clone())
                                    .font_size(13.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(text)
                                    .max_lines(1),
                            )
                            .maybe_child(self.device.is_current_device.then(|| {
                                rect()
                                    .padding(Gaps::new(1.5, 6.0, 1.5, 6.0))
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .background(mix_color(Color::TRANSPARENT, accent, 0.18))
                                    .child(
                                        label()
                                            .text("This device")
                                            .font_size(10.5)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(accent),
                                    )
                            })),
                    )
                    .maybe_child(cap_text.map(|c| label().text(c).font_size(11.5).color(muted))),
            )
    }
}
