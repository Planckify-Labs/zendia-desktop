/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Privacy & Permissions: per-site notification and device permission list (synced with the Site Data Panel
//! and Ladybird's `Permissions.json`), global default policies ("block new requests"), fullscreen holding, and Do Not
//! Disturb.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::{Segment, Segmented};
use crate::ui::settings::controls::{
    SettingsButton, action_row, field_line, quiet_note, section_heading_with_action, settings_card,
    settings_group_section, subsection_heading,
};
use crate::ui::settings::tiles::{SettingTile, tile_grid, tile_row, use_page_width};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::site_info::{PermissionState, SitePermissionKind};

#[derive(Clone, PartialEq)]
pub struct PermissionsGroup;

#[derive(Clone, PartialEq)]
struct SitePermissionEntry {
    origin: String,
    host: String,
    kind: SitePermissionKind,
    state: PermissionState,
}

impl Component for PermissionsGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let width = use_page_width();
        let search = use_state(String::new);

        let (held_count, notification_sites, device_sites) = {
            let model = core.model().read();
            let mut notif_rows = Vec::new();
            let mut dev_rows = Vec::new();

            for info in model.site_info.values() {
                let host = if info.host.is_empty() {
                    info.origin.clone()
                } else {
                    info.host.clone()
                };
                let n_state = info.permission_state(SitePermissionKind::Notifications);
                if matches!(n_state, PermissionState::Allow | PermissionState::Block) {
                    notif_rows.push(SitePermissionEntry {
                        origin: info.origin.clone(),
                        host: host.clone(),
                        kind: SitePermissionKind::Notifications,
                        state: n_state,
                    });
                }
                for kind in [
                    SitePermissionKind::Location,
                    SitePermissionKind::Camera,
                    SitePermissionKind::Microphone,
                    SitePermissionKind::ScreenShare,
                ] {
                    let st = info.permission_state(kind);
                    if matches!(st, PermissionState::Allow | PermissionState::Block) {
                        dev_rows.push(SitePermissionEntry {
                            origin: info.origin.clone(),
                            host: host.clone(),
                            kind,
                            state: st,
                        });
                    }
                }
            }
            notif_rows.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.origin.cmp(&b.origin)));
            dev_rows.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.kind.label().cmp(b.kind.label())));

            (model.held_web_notifications_count, notif_rows, dev_rows)
        };

        let query = search.read().trim().to_ascii_lowercase();
        let filtered_notif: Vec<SitePermissionEntry> = notification_sites
            .iter()
            .filter(|row| {
                query.is_empty()
                    || row.host.to_ascii_lowercase().contains(&query)
                    || row.origin.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let reset_core = core.clone();
        let flush_core = core.clone();
        let held = (held_count > 0).then(|| {
            settings_card(vec![action_row(
                "do-not-disturb",
                true,
                &if held_count == 1 {
                    "1 notification is waiting".to_string()
                } else {
                    format!("{held_count} notifications are waiting")
                },
                Some("Kept back while you are in full screen or not to be disturbed."),
                vec![
                    SettingsButton::new("Show Now", move |_| {
                        flush_core.invoke_or_log(Command::NotificationsFlushHeld);
                    })
                    .into_element(),
                ],
            )])
        });

        let clear_notif_core = core.clone();
        let mut notification_card: Vec<Element> = Vec::new();
        if notification_sites.is_empty() {
            notification_card.push(quiet_note(
                "No website has an answer saved yet. Your answers to prompts and in the Site Data Panel show here.",
            ));
        } else {
            notification_card.push(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(2.0, 8.0, 4.0, 8.0))
                    .child(field_line(vec![
                        WellField::new(search, "Find a website").into_element(),
                        SettingsButton::new("Remove All", move |_| {
                            clear_notif_core.invoke_or_log(Command::SitePermissionClearAll {
                                permission: SitePermissionKind::Notifications,
                            });
                        })
                        .danger(true)
                        .into_element(),
                    ]))
                    .into_element(),
            );
            if filtered_notif.is_empty() {
                notification_card.push(quiet_note("No website matches."));
            }
            notification_card.extend(filtered_notif.into_iter().map(|entry| {
                SitePermissionRow {
                    entry,
                    show_kind_badge: false,
                }
                .into_element()
            }));
        }
        let device_card: Vec<Element> = if device_sites.is_empty() {
            vec![quiet_note("No website has an answer saved yet.")]
        } else {
            device_sites
                .into_iter()
                .map(|entry| {
                    SitePermissionRow {
                        entry,
                        show_kind_badge: true,
                    }
                    .into_element()
                })
                .collect()
        };

        let mut notifications = vec![
            subsection_heading("Notifications", None),
            tile_grid(
                width,
                vec![
                    SettingTile::new("notifications.do_not_disturb", "do-not-disturb", "Do Not Disturb")
                        .detail("Website notifications wait until you turn it off")
                        .into_element(),
                    SettingTile::new("notifications.hold_in_fullscreen", "fullscreen", "Wait in full screen")
                        .detail("They come once you leave full screen")
                        .into_element(),
                    SettingTile::new(
                        "permissions.notifications.block_new",
                        "notifications-blocked",
                        "Block new websites",
                    )
                    .detail("The ones you allowed keep notifying you")
                    .into_element(),
                    SettingTile::new(
                        "notifications.require_user_interaction",
                        "pointer",
                        "Ask only after a click",
                    )
                    .detail("A website that asks by itself gets a quiet icon in the address bar")
                    .into_element(),
                ],
            ),
        ];
        notifications.extend(held);
        notifications.push(settings_card(notification_card));

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading_with_action(
                "Permissions",
                Some("Which websites may notify you, and use your location, camera and microphone."),
                Some(
                    SettingsButton::new("Reset", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Permissions,
                        });
                    })
                    .icon("reset")
                    .into_element(),
                ),
            ))
            .child(settings_group_section(notifications))
            .child(settings_group_section(vec![
                subsection_heading(
                    "Block for new websites",
                    Some("They are refused without asking. Websites you allowed keep their access."),
                ),
                tile_row(vec![
                    SettingTile::new("permissions.location.block_new", "location", "Location").into_element(),
                    SettingTile::new("permissions.camera.block_new", "camera", "Camera").into_element(),
                    SettingTile::new("permissions.microphone.block_new", "microphone", "Microphone").into_element(),
                ]),
                settings_card(device_card),
            ]))
    }
}

#[derive(Clone, PartialEq)]
struct SitePermissionRow {
    entry: SitePermissionEntry,
    show_kind_badge: bool,
}

impl Component for SitePermissionRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let kind = self.entry.kind;
        let allowed = self.entry.state == PermissionState::Allow;
        let set = {
            let origin = self.entry.origin.clone();
            move |state: PermissionState| {
                core.invoke_or_log(Command::SitePermissionSet {
                    origin: Some(origin.clone()),
                    permission: kind,
                    state,
                });
            }
        };
        let choose = set.clone();
        action_row(
            kind.icon(),
            allowed,
            &self.entry.host,
            Some(&if self.show_kind_badge {
                format!("{} \u{00b7} {}", kind.label(), self.entry.origin)
            } else {
                self.entry.origin.clone()
            }),
            vec![
                Segmented::new(
                    vec![Segment::new("Allow", 62.0), Segment::new("Block", 62.0)],
                    usize::from(!allowed),
                    move |index: usize| {
                        choose(if index == 0 {
                            PermissionState::Allow
                        } else {
                            PermissionState::Block
                        });
                    },
                )
                .into_element(),
                SettingsButton::new("Remove", move |_| set(PermissionState::Prompt)).into_element(),
            ],
        )
    }
}
