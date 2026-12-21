/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Privacy & Permissions: per-site notification and device permission list (synced with the Site Data Panel
//! and Ladybird's `Permissions.json`), global default policies ("block new requests"), fullscreen holding, and Do Not
//! Disturb.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::Pressable;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{Icon, IconSize};
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, section_heading_with_action, settings_card, settings_group_section,
    subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::site_info::{PermissionState, SitePermissionKind};

#[derive(Clone, PartialEq)]
pub struct PermissionsGroup;

fn set_bool(core: &CoreView, key: &str, value: bool) {
    core.invoke_or_log(Command::SettingsSet {
        key: key.to_string(),
        value: value.to_string(),
    });
}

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
        let theme = use_theme();
        let search = use_state(String::new);

        let (settings, defaults, held_count, notification_sites, device_sites) = {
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

            (
                model.settings.clone(),
                model.permission_defaults,
                model.held_web_notifications_count,
                notif_rows,
                dev_rows,
            )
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
        let toggle_setting = |key: &'static str| {
            let core = core.clone();
            move |next: bool| set_bool(&core, key, next)
        };
        let toggle_policy = |permission: SitePermissionKind| {
            let core = core.clone();
            move |block_new: bool| {
                core.invoke_or_log(Command::SitePermissionPolicySet { permission, block_new });
            }
        };

        let flush_core = core.clone();
        let dnd_banner = (held_count > 0).then(|| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(8.0, 12.0, 8.0, 12.0))
                .spacing(10.0)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .corner_radius(CornerRadius::new_all(10.0))
                .background(theme.rgba(ThemeRole::Accent).with_alpha(0.12).to_color())
                .child(
                    Icon::new("do-not-disturb")
                        .size(IconSize::Regular)
                        .role(ThemeRole::Accent),
                )
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(if held_count == 1 {
                            "1 website notification is currently held.".to_string()
                        } else {
                            format!("{held_count} website notifications are currently held.")
                        })
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(SettingsButton::new("Show held now", move |_| {
                    flush_core.invoke_or_log(Command::NotificationsFlushHeld);
                }))
                .into_element()
        });

        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let clear_notif_core = core.clone();
        let notif_toolbar = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(10.0)
            .child(
                TextField::new(search)
                    .placeholder("Search Website")
                    .width(Size::flex(1.0))
                    .background(well)
                    .focus_background(well)
                    .border(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color(), 1.0)
                    .focus_border(theme.color(ThemeRole::Accent), 1.5)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0)),
            )
            .maybe_child((!notification_sites.is_empty()).then(|| {
                SettingsButton::new("Remove all websites", move |_| {
                    clear_notif_core.invoke_or_log(Command::SitePermissionClearAll {
                        permission: SitePermissionKind::Notifications,
                    });
                })
                .danger(true)
            }))
            .into_element();

        let notif_list: Element = if filtered_notif.is_empty() {
            let msg = if notification_sites.is_empty() {
                "No websites have saved notification permissions yet. Decisions made from prompts or the Site Data Panel appear here."
            } else {
                "No websites match your search."
            };
            rect()
                .width(Size::fill())
                .padding(Gaps::new(10.0, 4.0, 10.0, 4.0))
                .child(
                    label()
                        .width(Size::fill())
                        .text(msg)
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else {
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .children(filtered_notif.into_iter().map(|entry| {
                    SitePermissionRow {
                        entry,
                        show_kind_badge: false,
                    }
                    .into_element()
                }))
                .into_element()
        };

        let mut notif_card_children: Vec<Element> = vec![
            SettingsCheckboxRow::new(
                "Block new requests asking to allow notifications",
                defaults.block_new_notifications,
                toggle_policy(SitePermissionKind::Notifications),
            )
            .description("Sites you already allowed will still be able to send notifications.")
            .into_element(),
            SettingsCheckboxRow::new(
                "Hold website notifications while in full screen",
                settings.notifications_hold_in_fullscreen,
                toggle_setting("notifications.hold_in_fullscreen"),
            )
            .description("Deliver held notifications automatically after leaving full screen.")
            .into_element(),
            SettingsCheckboxRow::new(
                "Do Not Disturb",
                settings.notifications_do_not_disturb,
                toggle_setting("notifications.do_not_disturb"),
            )
            .description("Pause website notifications until you turn Do Not Disturb off.")
            .into_element(),
            SettingsCheckboxRow::new(
                "Require user interaction before showing notification prompts",
                settings.notifications_require_user_interaction,
                toggle_setting("notifications.require_user_interaction"),
            )
            .description("Quietly show a waiting icon in the address bar when a site asks without a click or keypress.")
            .into_element(),
        ];
        if let Some(banner) = dnd_banner {
            notif_card_children.push(banner);
        }

        let device_list: Element = if device_sites.is_empty() {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(8.0, 4.0, 8.0, 4.0))
                .child(
                    label()
                        .width(Size::fill())
                        .text("No websites have saved location, camera, or microphone permissions yet.")
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else {
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .children(device_sites.into_iter().map(|entry| {
                    SitePermissionRow {
                        entry,
                        show_kind_badge: true,
                    }
                    .into_element()
                }))
                .into_element()
        };

        settings_group_section(vec![
            section_heading_with_action(
                "Privacy & Permissions",
                Some("Control website notifications, location, camera, and microphone access across sites."),
                Some(
                    SettingsButton::new("Reset defaults", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Permissions,
                        });
                    })
                    .into_element(),
                ),
            ),
            subsection_heading(
                "Notifications",
                Some(
                    "Manage notification delivery, quiet prompts, and websites allowed or blocked from notifying you.",
                ),
            ),
            settings_card(notif_card_children),
            subsection_heading(
                "Websites with Notification Permissions",
                Some("Changes here stay in sync with the address bar Site Data Panel."),
            ),
            settings_card(vec![notif_toolbar, notif_list]),
            subsection_heading(
                "Location, Camera & Microphone",
                Some("Choose default policies and manage remembered site decisions."),
            ),
            settings_card(vec![
                SettingsCheckboxRow::new(
                    "Block new requests asking to access your location",
                    defaults.block_new_location,
                    toggle_policy(SitePermissionKind::Location),
                )
                .description("Websites without a saved exception will be denied location access automatically.")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Block new requests asking to access your microphone",
                    defaults.block_new_microphone,
                    toggle_policy(SitePermissionKind::Microphone),
                )
                .description("Websites without a saved exception will be denied microphone access automatically.")
                .into_element(),
                SettingsCheckboxRow::new(
                    "Block new requests asking to access your camera",
                    defaults.block_new_camera,
                    toggle_policy(SitePermissionKind::Camera),
                )
                .description("Websites without a saved exception will be denied camera access automatically.")
                .into_element(),
                device_list,
            ]),
        ])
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
        let theme = use_theme();

        let origin = self.entry.origin.clone();
        let kind = self.entry.kind;
        let is_allowed = self.entry.state == PermissionState::Allow;

        let allow_core = core.clone();
        let allow_origin = origin.clone();
        let block_core = core.clone();
        let block_origin = origin.clone();
        let remove_core = core.clone();
        let remove_origin = origin;

        let status_pill = |label_text: &'static str, selected: bool, danger: bool, on_press: EventHandler<()>| {
            let bg = if selected {
                if danger {
                    theme.rgba(ThemeRole::Danger).with_alpha(0.20).to_color()
                } else {
                    theme.rgba(ThemeRole::Accent).with_alpha(0.20).to_color()
                }
            } else {
                theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color()
            };
            let fg = if selected {
                if danger {
                    theme.color(ThemeRole::Danger)
                } else {
                    theme.color(ThemeRole::Accent)
                }
            } else {
                theme.color(ThemeRole::TextMuted)
            };
            Pressable::new(999.0).child(
                rect()
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .height(Size::px(24.0))
                    .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on_press.call(());
                    })
                    .child(
                        label()
                            .text(label_text)
                            .font_size(11.5)
                            .font_weight(if selected {
                                FontWeight::SEMI_BOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .color(fg),
                    ),
            )
        };

        rect()
            .width(Size::fill())
            .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
            .spacing(10.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .corner_radius(CornerRadius::new_all(10.0))
            .background(theme.rgba(ThemeRole::Text).with_alpha(0.05).to_color())
            .child(Icon::new(kind.icon()).size(IconSize::Regular).role(if is_allowed {
                ThemeRole::Accent
            } else {
                ThemeRole::TextMuted
            }))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(1.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(self.entry.host.clone())
                            .font_size(13.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        label()
                            .width(Size::fill())
                            .text(if self.show_kind_badge {
                                format!("{} \u{00b7} {}", kind.label(), self.entry.origin)
                            } else {
                                self.entry.origin.clone()
                            })
                            .font_size(11.0)
                            .color(theme.color(ThemeRole::TextMuted))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    ),
            )
            .child(status_pill(
                "Allow",
                is_allowed,
                false,
                EventHandler::new(move |_| {
                    allow_core.invoke_or_log(Command::SitePermissionSet {
                        origin: Some(allow_origin.clone()),
                        permission: kind,
                        state: PermissionState::Allow,
                    });
                }),
            ))
            .child(status_pill(
                "Block",
                !is_allowed,
                true,
                EventHandler::new(move |_| {
                    block_core.invoke_or_log(Command::SitePermissionSet {
                        origin: Some(block_origin.clone()),
                        permission: kind,
                        state: PermissionState::Block,
                    });
                }),
            ))
            .child(SettingsButton::new("Remove", move |_| {
                remove_core.invoke_or_log(Command::SitePermissionSet {
                    origin: Some(remove_origin.clone()),
                    permission: kind,
                    state: PermissionState::Prompt,
                });
            }))
    }
}
