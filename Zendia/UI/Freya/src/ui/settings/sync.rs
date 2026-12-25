/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Sync: Mozilla / Firefox Account sign-in, device name editing, Sync Now + last synced status,
//! "Choose what to sync" (including Zen Spaces & unpinned tabs), connected devices list, and Disconnect / Sign Out.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::tile::detail_color;
use crate::ui::kit::{ControlTile, Icon, IconDisc, IconSize, mix_color, use_vivid};
use crate::ui::settings::controls::{
    ServiceStatusBanner, SettingsButton, SettingsToggleRow, action_row, field_line, quiet_note,
    section_heading_with_action, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::settings::tiles::{state_tag, tile_grid, use_page_width};
use crate::ui::sync::{AccountAvatar, format_relative_sync_time};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{ServiceId, ServiceStatus};
use zendia_browser_core::sync::{SyncAccountStatus, SyncDevice, is_chrome_web_store_extension};
use zendia_module_api::ui::UiTone;

/// What can be synced, each on its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Engine {
    Bookmarks,
    History,
    Passwords,
    Addons,
    Prefs,
    Tabs,
    Spaces,
    SpacesNormalTabs,
    Addresses,
    CreditCards,
}

/// Turns one engine on or off and leaves the others.
fn set_engine(engine: Engine, on: bool) -> Command {
    let only = |other: Engine| (other == engine).then_some(on);
    Command::SyncSetEngines {
        bookmarks: only(Engine::Bookmarks),
        history: only(Engine::History),
        passwords: only(Engine::Passwords),
        addons: only(Engine::Addons),
        prefs: only(Engine::Prefs),
        tabs: only(Engine::Tabs),
        spaces: only(Engine::Spaces),
        spaces_normal_tabs: only(Engine::SpacesNormalTabs),
        addresses: only(Engine::Addresses),
        creditcards: only(Engine::CreditCards),
    }
}

/// The account: its picture, what it is called and how it is doing, and what can be done with it.
fn account_card(
    avatar: Element,
    name: Element,
    details: Vec<String>,
    error: Option<&String>,
    buttons: Vec<Element>,
) -> Element {
    let theme = use_theme();
    let danger = theme.color(ThemeRole::Danger);
    let mut rows: Vec<Element> = vec![
        rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 8.0, 2.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(14.0)
            .child(avatar)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(name)
                    .children(details.into_iter().map(|detail| {
                        label()
                            .width(Size::fill())
                            .text(detail)
                            .font_size(12.5)
                            .line_height(1.35)
                            .max_lines(3)
                            .color(detail_color(&theme))
                            .into_element()
                    })),
            )
            .into_element(),
    ];
    if let Some(error) = error {
        rows.push(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(9.0, 12.0, 9.0, 12.0))
                .corner_radius(CornerRadius::new_all(13.0))
                .background(mix_color(Color::TRANSPARENT, danger, 0.14))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(Icon::new("warning").size(IconSize::Regular).color(danger))
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(error.clone())
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Text)),
                )
                .into_element(),
        );
    }
    rows.push(
        rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 8.0, 0.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::wrap())
            .spacing(8.0)
            .children(buttons.into_iter().map(|button| {
                rect()
                    .padding(Gaps::new(0.0, 0.0, 6.0, 0.0))
                    .child(button)
                    .into_element()
            }))
            .into_element(),
    );
    settings_card(rows)
}

/// The words beside the account's picture.
fn account_name(text: String, tag: Option<Element>) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .child(
            label()
                .text(text)
                .font_size(15.0)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(theme.color(ThemeRole::Text))
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis),
        )
        .maybe_child(tag)
        .into_element()
}

#[derive(Clone, PartialEq)]
pub struct SyncGroup;

impl Component for SyncGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let width = use_page_width();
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

        let service_stopped = service_status.is_down();
        let show_service_banner = !matches!(service_status, ServiceStatus::Running) && !service_status.is_not_started();
        let signed_in = sync.status == SyncAccountStatus::SignedIn;
        let waiting = use_vivid().busy.to_color();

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
            Some("Your Mozilla account, your other devices, and what goes between them."),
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
        let run = |command: Command| {
            let core = core.clone();
            move |_: ()| {
                core.invoke_or_log(command.clone());
            }
        };
        let sign_out = || {
            SettingsButton::new("Sign Out\u{2026}", run(Command::SyncPromptSignOut))
                .danger(true)
                .into_element()
        };
        let account: Element = match sync.status {
            SyncAccountStatus::NotConfigured | SyncAccountStatus::SignedOut => account_card(
                IconDisc::new("account")
                    .size(46.0)
                    .icon_size(IconSize::Large)
                    .into_element(),
                account_name("Take your web with you".to_string(), None),
                vec![
                    "Your bookmarks, history, tabs, passwords, add-ons, settings and spaces, on all your devices."
                        .to_string(),
                ],
                None,
                vec![
                    SettingsButton::new(
                        "Sign in to sync\u{2026}",
                        run(Command::AccountSignIn {
                            entrypoint: Some("settings".to_string()),
                        }),
                    )
                    .icon("account")
                    .primary(true)
                    .disabled(service_stopped)
                    .into_element(),
                ],
            ),
            SyncAccountStatus::NotVerified | SyncAccountStatus::LoginFailed => {
                let signed_out = sync.status == SyncAccountStatus::LoginFailed;
                let email = sync.email.clone().unwrap_or_else(|| "your account".to_string());
                let (state, tone, detail, action) = if signed_out {
                    (
                        "Signed out",
                        UiTone::Danger,
                        "Sign back in to reconnect and start syncing your data.",
                        "Sign in",
                    )
                } else {
                    (
                        "Not confirmed",
                        UiTone::Warning,
                        "Check your inbox to confirm your account and make it official.",
                        "Verify Account",
                    )
                };
                account_card(
                    AccountAvatar::from_sync(&sync, service_stopped, 46.0).into_element(),
                    account_name(email, Some(state_tag(state, tone))),
                    vec![detail.to_string()],
                    sync.last_error.as_ref(),
                    vec![
                        // Both LoginFailed and NotVerified must enter an OAuth WebChannel flow (matching Firefox
                        // `STATUS_NOT_VERIFIED` -> `openFxAEmailFirstPage`), since `/settings` has no OAuth params and
                        // cannot complete `oauth_login`.
                        SettingsButton::new(action, run(Command::AccountReconnect))
                            .primary(true)
                            .into_element(),
                        sign_out(),
                    ],
                )
            }
            SyncAccountStatus::SignedIn => {
                let name = sync.account_label().unwrap_or("Firefox Account").to_string();
                let mut details: Vec<String> = sync.email.iter().filter(|email| **email != name).cloned().collect();
                details.push(if sync.sync_enabled {
                    format!("Last synced: {}", format_relative_sync_time(sync.last_sync_unix))
                } else {
                    "Turn on sync to get your bookmarks, passwords, history, and more on this device.".to_string()
                });
                let (state, tone) = if sync.syncing {
                    ("Syncing\u{2026}", UiTone::Warning)
                } else if sync.sync_enabled {
                    ("Sync is on", UiTone::Success)
                } else {
                    ("Sync is off", UiTone::Neutral)
                };
                let mut buttons = vec![
                    if sync.sync_enabled {
                        SettingsButton::new(
                            if sync.syncing { "Syncing\u{2026}" } else { "Sync Now" },
                            run(Command::SyncNow),
                        )
                        .disabled(sync.syncing || service_stopped)
                    } else {
                        SettingsButton::new("Turn on syncing", run(Command::SyncTurnOn)).disabled(service_stopped)
                    }
                    .icon("sync")
                    .primary(true)
                    .into_element(),
                    SettingsButton::new("Manage account", run(Command::AccountManage))
                        .icon("account")
                        .into_element(),
                ];
                if sync.sync_enabled {
                    buttons.push(
                        SettingsButton::new("Disconnect\u{2026}", run(Command::SyncPromptDisconnect))
                            .icon("sync-off")
                            .into_element(),
                    );
                }
                buttons.push(sign_out());
                account_card(
                    AccountAvatar::from_sync(&sync, service_stopped, 46.0).into_element(),
                    account_name(name, Some(state_tag(state, tone))),
                    details,
                    sync.last_error.as_ref(),
                    buttons,
                )
            }
        };
        sections.push(account);

        // --- 2. Device Name ---
        if signed_in {
            let current_name = sync.device_name.clone();
            let device_row: Element = if *editing_device_name.read() {
                let core = core.clone();
                let save = move |name: String| {
                    let name = name.trim().to_string();
                    if !name.is_empty() {
                        core.invoke_or_log(Command::SyncSetDeviceName { name });
                        editing_device_name.set(false);
                    }
                };
                let mut save_button = save.clone();
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                    .child(field_line(vec![
                        WellField::new(device_name_draft, "Name of this device")
                            .width(Size::flex(1.0))
                            .on_submit(save)
                            .into_element(),
                        SettingsButton::new("Save", move |_| {
                            let name = device_name_draft.peek().clone();
                            save_button(name);
                        })
                        .primary(true)
                        .into_element(),
                        SettingsButton::new("Cancel", move |_| editing_device_name.set(false)).into_element(),
                    ]))
                    .into_element()
            } else {
                let start_name = current_name.clone();
                action_row(
                    "device-desktop",
                    false,
                    &current_name,
                    Some("How this computer appears to your other devices."),
                    vec![
                        SettingsButton::new("Rename\u{2026}", move |_| {
                            device_name_draft.set(start_name.clone());
                            editing_device_name.set(true);
                        })
                        .into_element(),
                    ],
                )
            };
            sections.push(settings_card(vec![device_row]));
        }

        // --- 3. Choose what to sync ---
        if signed_in {
            let engines = sync.engines;
            let engines_disabled = !sync.sync_enabled || service_stopped;
            let engine_tile = |engine: Engine, icon: &'static str, title: &'static str, on: bool, detail: &str| {
                let core = core.clone();
                ControlTile::switch(icon, title, on)
                    .detail(detail)
                    .disabled(engines_disabled)
                    .on_press(move |()| {
                        core.invoke_or_log(set_engine(engine, !on));
                    })
                    .into_element()
            };

            let mut spaces_rows = vec![
                SettingsToggleRow::new("Your sidebar", engines.spaces, {
                    let core = core.clone();
                    move |on| {
                        core.invoke_or_log(set_engine(Engine::Spaces, on));
                    }
                })
                .icon("spaces")
                .description("Your spaces, pinned tabs and folders, the same on all your devices.")
                .disabled(engines_disabled)
                .key("sync-eng-spaces")
                .into_element(),
            ];
            if engines.spaces {
                spaces_rows.push(
                    SettingsToggleRow::new("Include unpinned tabs", engines.spaces_normal_tabs, {
                        let core = core.clone();
                        move |on| {
                            core.invoke_or_log(set_engine(Engine::SpacesNormalTabs, on));
                        }
                    })
                    .icon("tabs")
                    .description("Also the ordinary tabs of each space, not just its pinned tabs and folders.")
                    .disabled(engines_disabled)
                    .key("sync-eng-spaces-normal")
                    .into_element(),
                );
            }

            let mut sync_items: Vec<Element> = vec![
                subsection_heading("What syncs", Some("The same on every device that is signed in.")),
                settings_card(spaces_rows),
                tile_grid(
                    width,
                    vec![
                        engine_tile(
                            Engine::Bookmarks,
                            "bookmark",
                            "Bookmarks",
                            engines.bookmarks,
                            "With their folders and tags",
                        ),
                        engine_tile(
                            Engine::History,
                            "history",
                            "History",
                            engines.history,
                            "The pages you visited and saved form entries",
                        ),
                        engine_tile(
                            Engine::Tabs,
                            "synced-tabs",
                            "Open tabs",
                            engines.tabs,
                            "A list of what is open on each device",
                        ),
                        engine_tile(
                            Engine::Passwords,
                            "key",
                            "Passwords",
                            engines.passwords,
                            "The ones you saved, end-to-end encrypted",
                        ),
                        engine_tile(
                            Engine::Addresses,
                            "address-card",
                            "Addresses",
                            engines.addresses,
                            "Postal addresses you saved",
                        ),
                        engine_tile(
                            Engine::CreditCards,
                            "payment-card",
                            "Payment methods",
                            engines.creditcards,
                            "Names, card numbers and expiry dates",
                        ),
                        engine_tile(
                            Engine::Addons,
                            "extension",
                            "Add-ons",
                            engines.addons,
                            "From Firefox Add-ons, with what they store",
                        ),
                        engine_tile(
                            Engine::Prefs,
                            "settings",
                            "Settings",
                            engines.prefs,
                            "The Zendia and Firefox settings you changed",
                        ),
                    ],
                ),
            ];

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
                        .padding(Gaps::new(10.0, 14.0, 10.0, 14.0))
                        .corner_radius(CornerRadius::new_all(18.0))
                        .background(mix_color(Color::TRANSPARENT, waiting, 0.16))
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            Icon::new("info")
                                .size(IconSize::Regular)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(notice)
                                .font_size(12.0)
                                .line_height(1.35)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .into_element(),
                );
            }

            sections.push(settings_group_section(sync_items));
        }

        // --- 4. Connected Devices ---
        if signed_in {
            let mut device_rows: Vec<Element> = if sync.devices.is_empty() {
                vec![quiet_note("No other devices yet.")]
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
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 8.0, 0.0, 8.0))
                    .direction(Direction::Horizontal)
                    .content(Content::wrap())
                    .spacing(8.0)
                    .children(
                        [
                            SettingsButton::new("Connect another device", run(Command::SyncManageDevices))
                                .icon("device-phone"),
                            SettingsButton::new("Refresh devices", run(Command::SyncRefreshDevices))
                                .icon("sync")
                                .disabled(service_stopped),
                            SettingsButton::new("View Synced Tabs", run(Command::SyncedTabsOpen)).icon("synced-tabs"),
                        ]
                        .map(|button| {
                            rect()
                                .padding(Gaps::new(0.0, 0.0, 6.0, 0.0))
                                .child(button)
                                .into_element()
                        }),
                    )
                    .into_element(),
            );

            sections.push(settings_group_section(vec![
                subsection_heading(
                    "Connected devices",
                    Some("Signed in to your Mozilla account. Tabs can be sent to them."),
                ),
                settings_card(device_rows),
            ]));
        }

        // --- 5. Key Storage info ---
        if !sync.secret_storage_location.is_empty() {
            sections.push(quiet_note(format!(
                "Account tokens and Sync encryption keys are stored in {}. Private windows never sync.",
                sync.secret_storage_location
            )));
        }

        rect().width(Size::fill()).spacing(24.0).children(sections)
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
        let device = &self.device;
        let can = match (device.send_tab_capable, device.close_tab_capable) {
            (true, true) => Some("Tabs can be sent to it and closed on it"),
            (true, false) => Some("Tabs can be sent to it"),
            (false, true) => Some("Tabs can be closed on it"),
            (false, false) => None,
        };
        let tag = device
            .is_current_device
            .then(|| state_tag("This device", UiTone::Success));
        action_row(
            device.device_type.icon_name(),
            false,
            &device.name,
            can,
            tag.into_iter().collect(),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
