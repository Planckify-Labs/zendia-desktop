/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing Firefox Account & Sync surfaces: Account toolbar button & avatar states, Account menu
//! popover (signed out, signed in, syncing, unverified, reauth, SyncServer paused), Settings → Sync, Library → Synced
//! Tabs, and confirmation modals (Sign Out, Disconnect, Merge Warning, Zen Spaces remote-delete).

use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, gallery_sample_model, glass_backdrop, state_caption};
use crate::ui::kit::surface_glass;
use crate::ui::library::sections::synced_tabs::SyncedTabsSection;
use crate::ui::settings::SettingsView;
use crate::ui::sync::{
    AccountAvatar, AccountMenuPopoverCard, SyncDisconnectCard, SyncMergeWarningCard, SyncRemoteSpaceDeleteCard,
    SyncSignOutCard,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::model::{ServiceId, ServiceStatus};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::sync::{
    PendingRemoteSpaceDelete, SyncAccountStatus, SyncDevice, SyncDeviceType, SyncEnginesConfig, SyncMergeWarning,
    SyncState, SyncedDeviceTabs, SyncedRemoteTab,
};

#[derive(Clone)]
pub struct SyncSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for SyncSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for SyncSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SyncSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn sample_devices() -> Vec<SyncDevice> {
    vec![
        SyncDevice {
            id: "dev-linux-workstation".to_string(),
            name: "Zendia on ThinkPad".to_string(),
            device_type: SyncDeviceType::Desktop,
            is_current_device: true,
            last_access_secs: Some(1_765_000_000),
            send_tab_capable: true,
            close_tab_capable: true,
        },
        SyncDevice {
            id: "dev-pixel-9".to_string(),
            name: "Firefox on Pixel 9 Pro".to_string(),
            device_type: SyncDeviceType::Mobile,
            is_current_device: false,
            last_access_secs: Some(1_764_999_400),
            send_tab_capable: true,
            close_tab_capable: true,
        },
        SyncDevice {
            id: "dev-macbook".to_string(),
            name: "Zen on MacBook Pro".to_string(),
            device_type: SyncDeviceType::Desktop,
            is_current_device: false,
            last_access_secs: Some(1_764_980_000),
            send_tab_capable: true,
            close_tab_capable: false,
        },
    ]
}

fn sample_synced_tabs() -> Vec<SyncedDeviceTabs> {
    vec![
        SyncedDeviceTabs {
            device_id: "dev-pixel-9".to_string(),
            device_name: "Firefox on Pixel 9 Pro".to_string(),
            device_type: SyncDeviceType::Mobile,
            last_modified_secs: 1_765_000_000,
            close_tab_capable: true,
            tabs: vec![
                SyncedRemoteTab {
                    title: "Rust Async Book — Pinning and Streams".to_string(),
                    url: "https://rust-lang.github.io/async-book/04_pinning/01_chapter.html".to_string(),
                    icon: None,
                    last_used_secs: 1_765_000_000,
                    inactive: false,
                },
                SyncedRemoteTab {
                    title: "Ladybird Browser — Architecture Notes".to_string(),
                    url: "https://ladybird.org/".to_string(),
                    icon: None,
                    last_used_secs: 1_764_999_000,
                    inactive: false,
                },
                SyncedRemoteTab {
                    title: "RFC 8291: Message Encryption for Web Push".to_string(),
                    url: "https://datatracker.ietf.org/doc/html/rfc8291".to_string(),
                    icon: None,
                    last_used_secs: 1_764_995_000,
                    inactive: true,
                },
            ],
        },
        SyncedDeviceTabs {
            device_id: "dev-macbook".to_string(),
            device_name: "Zen on MacBook Pro".to_string(),
            device_type: SyncDeviceType::Desktop,
            last_modified_secs: 1_764_980_000,
            close_tab_capable: false,
            tabs: vec![
                SyncedRemoteTab {
                    title: "MDN Web Docs — WebChannel API".to_string(),
                    url: "https://developer.mozilla.org/en-US/".to_string(),
                    icon: None,
                    last_used_secs: 1_764_980_000,
                    inactive: false,
                },
                SyncedRemoteTab {
                    title: "Tokyonight Color Palette Reference".to_string(),
                    url: "https://github.com/folke/tokyonight.nvim".to_string(),
                    icon: None,
                    last_used_secs: 1_764_978_000,
                    inactive: false,
                },
            ],
        },
    ]
}

fn signed_out_sync() -> SyncState {
    SyncState {
        status: SyncAccountStatus::NotConfigured,
        sync_enabled: false,
        device_name: "Zendia on ThinkPad".to_string(),
        secret_storage_location: "the system keychain".to_string(),
        ..SyncState::default()
    }
}

fn signed_in_sync(syncing: bool) -> SyncState {
    SyncState {
        status: SyncAccountStatus::SignedIn,
        uid: Some("a1b2c3d4e5f67890".to_string()),
        email: Some("ada@zendia.example".to_string()),
        display_name: Some("Ada Lovelace".to_string()),
        avatar_url: None,
        avatar_data_url: None,
        avatar_default: true,
        verified: true,
        sync_enabled: true,
        syncing,
        last_sync_unix: Some(1_765_000_000),
        last_error: None,
        device_id: Some("dev-linux-workstation".to_string()),
        device_name: "Zendia on ThinkPad".to_string(),
        devices: sample_devices(),
        engines: SyncEnginesConfig::default(),
        synced_tabs: sample_synced_tabs(),
        secret_storage_location: "the system keychain".to_string(),
        has_ever_signed_in: true,
        pending_merge_warning: None,
        pending_remote_space_delete: None,
    }
}

fn unverified_sync() -> SyncState {
    SyncState {
        status: SyncAccountStatus::NotVerified,
        uid: Some("a1b2c3d4e5f67890".to_string()),
        email: Some("ada@zendia.example".to_string()),
        display_name: Some("Ada Lovelace".to_string()),
        verified: false,
        sync_enabled: false,
        device_name: "Zendia on ThinkPad".to_string(),
        secret_storage_location: "the system keychain".to_string(),
        ..SyncState::default()
    }
}

fn login_failed_sync() -> SyncState {
    SyncState {
        status: SyncAccountStatus::LoginFailed,
        uid: Some("a1b2c3d4e5f67890".to_string()),
        email: Some("ada@zendia.example".to_string()),
        display_name: Some("Ada Lovelace".to_string()),
        verified: true,
        sync_enabled: true,
        last_error: Some("Your Firefox Account session expired. Sign back in to resume syncing.".to_string()),
        device_name: "Zendia on ThinkPad".to_string(),
        secret_storage_location: "the system keychain".to_string(),
        ..SyncState::default()
    }
}

fn apply_sync_model(gallery_core: &GalleryCore, sync: SyncState, sync_server_status: ServiceStatus) {
    let stub = gallery_core.stub();
    let mut model = gallery_sample_model();
    model.theme = stub.model().theme.clone();
    model.sync = sync;
    for svc in &mut model.services {
        if svc.service == ServiceId::SyncServer {
            svc.status = sync_server_status.clone();
        }
    }
    stub.replace_model(model);
}

impl Component for SyncSection {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let state_id = self.state_id.as_str();
        let settings_group = use_state(|| SettingsGroupId::Sync);
        let settings_query = use_state(String::new);
        let mut applied_state = use_state(|| None::<String>);

        if applied_state.peek().as_deref() != Some(state_id) {
            applied_state.set(Some(state_id.to_string()));
            match state_id {
                "settings-signed-out" | "synced-tabs-signed-out" => {
                    apply_sync_model(&self.gallery_core, signed_out_sync(), ServiceStatus::Running);
                }
                "settings-problems" => {
                    apply_sync_model(
                        &self.gallery_core,
                        login_failed_sync(),
                        ServiceStatus::Stopped {
                            reason: Some("SyncServer exited unexpectedly".to_string()),
                        },
                    );
                }
                _ => {
                    apply_sync_model(&self.gallery_core, signed_in_sync(false), ServiceStatus::Running);
                }
            }
        }

        let content: Element = match state_id {
            "popover-states" => {
                let s_out = signed_out_sync();
                let s_in = signed_in_sync(false);
                let s_syncing = signed_in_sync(true);
                let s_unverified = unverified_sync();
                let s_err = login_failed_sync();

                demo_card(
                    "Account Toolbar Avatar & Menu Popover",
                    "Avatar badge variants (signed out, monogram, unverified warning, reauth error) and Liquid Glass account popovers.",
                    rect()
                        .width(Size::fill())
                        .spacing(16.0)
                        .child(
                            rect()
                                .width(Size::fill())
                                .padding(Gaps::new(10.0, 14.0, 10.0, 14.0))
                                .corner_radius(CornerRadius::new_all(12.0))
                                .background(theme.color(ThemeRole::Surface))
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(24.0)
                                .child(avatar_specimen("SIGNED OUT", &s_out, false))
                                .child(avatar_specimen("SIGNED IN", &s_in, false))
                                .child(avatar_specimen("UNVERIFIED", &s_unverified, false))
                                .child(avatar_specimen("REAUTH NEEDED", &s_err, false))
                                .child(avatar_specimen("SERVICE PAUSED", &s_in, true)),
                        )
                        .child(glass_backdrop(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .main_align(Alignment::center())
                                .cross_align(Alignment::start())
                                .spacing(18.0)
                                .child(
                                    rect()
                                        .spacing(8.0)
                                        .cross_align(Alignment::center())
                                        .child(state_caption("SIGNED OUT"))
                                        .child(AccountMenuPopoverCard::new(s_out).key("gal-pop-out")),
                                )
                                .child(
                                    rect()
                                        .spacing(8.0)
                                        .cross_align(Alignment::center())
                                        .child(state_caption("SIGNED IN + SEND TAB"))
                                        .child(
                                            AccountMenuPopoverCard::new(s_in)
                                                .active_tab(
                                                    Some("https://ladybird.org/".to_string()),
                                                    Some("Ladybird Browser".to_string()),
                                                )
                                                .key("gal-pop-in"),
                                        ),
                                )
                                .child(
                                    rect()
                                        .spacing(8.0)
                                        .cross_align(Alignment::center())
                                        .child(state_caption("SYNCING"))
                                        .child(AccountMenuPopoverCard::new(s_syncing).key("gal-pop-syncing")),
                                ),
                        )),
                )
            }
            "popover-problems" => {
                let s_unverified = unverified_sync();
                let s_reauth = login_failed_sync();
                let s_paused = signed_in_sync(false);
                demo_card(
                    "Account Menu Popover — Attention & Error States",
                    "Email verification prompt, expired session re-authentication, and paused SyncServer recovery.",
                    glass_backdrop(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::center())
                            .cross_align(Alignment::start())
                            .spacing(18.0)
                            .child(
                                rect()
                                    .spacing(8.0)
                                    .cross_align(Alignment::center())
                                    .child(state_caption("NOT VERIFIED"))
                                    .child(AccountMenuPopoverCard::new(s_unverified).key("gal-pop-unverified")),
                            )
                            .child(
                                rect()
                                    .spacing(8.0)
                                    .cross_align(Alignment::center())
                                    .child(state_caption("LOGIN FAILED"))
                                    .child(AccountMenuPopoverCard::new(s_reauth).key("gal-pop-reauth")),
                            )
                            .child(
                                rect()
                                    .spacing(8.0)
                                    .cross_align(Alignment::center())
                                    .child(state_caption("SYNCSERVER STOPPED"))
                                    .child(
                                        AccountMenuPopoverCard::new(s_paused)
                                            .service_stopped(true)
                                            .key("gal-pop-stopped"),
                                    ),
                            ),
                    ),
                )
            }
            "settings-signed-out" => demo_card(
                "Settings → Sync (Signed Out)",
                "Mozilla account sign-in card and credential storage location notice.",
                rect()
                    .width(Size::fill())
                    .height(Size::px(700.0))
                    .child(SettingsView::new(settings_group, settings_query).key("gal-sync-settings-out")),
            ),
            "settings-signed-in" => demo_card(
                "Settings → Sync (Signed In)",
                "Profile header, editable device name, Choose what to sync (including Zen Spaces & unpinned tabs), and connected devices.",
                rect()
                    .width(Size::fill())
                    .height(Size::px(720.0))
                    .child(SettingsView::new(settings_group, settings_query).key("gal-sync-settings-in")),
            ),
            "settings-problems" => demo_card(
                "Settings → Sync (Reauth & Service Banner)",
                "Expired session reconnect action paired with the sandboxed SyncServer status banner.",
                rect()
                    .width(Size::fill())
                    .height(Size::px(700.0))
                    .child(SettingsView::new(settings_group, settings_query).key("gal-sync-settings-prob")),
            ),
            "synced-tabs" => demo_card(
                "Library → Synced Tabs (Connected Devices)",
                "Searchable remote device groups with Open All, Copy link, and remote Close Tab on close-uri/v1 devices.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .main_align(Alignment::center())
                        .cross_align(Alignment::center())
                        .child(
                            surface_glass(16.0).child(
                                rect()
                                    .width(Size::px(380.0))
                                    .height(Size::px(580.0))
                                    .child(SyncedTabsSection),
                            ),
                        ),
                ),
            ),
            "synced-tabs-signed-out" => demo_card(
                "Library → Synced Tabs (Signed Out)",
                "Signed-out empty state inviting the user to sign in to view tabs from other devices.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .main_align(Alignment::center())
                        .cross_align(Alignment::center())
                        .child(
                            surface_glass(16.0).child(
                                rect()
                                    .width(Size::px(380.0))
                                    .height(Size::px(460.0))
                                    .child(SyncedTabsSection),
                            ),
                        ),
                ),
            ),
            "dialogs-account" => demo_card(
                "Sign Out & Disconnect Sync Dialogs",
                "Sign Out with optional local data wipe (preserving Spaces) alongside Disconnect Sync.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::center())
                        .cross_align(Alignment::start())
                        .spacing(24.0)
                        .child(
                            rect()
                                .spacing(8.0)
                                .cross_align(Alignment::center())
                                .child(state_caption("SIGN OUT"))
                                .child(
                                    SyncSignOutCard::new(Some("ada@zendia.example".to_string())).key("gal-dlg-signout"),
                                ),
                        )
                        .child(
                            rect()
                                .spacing(8.0)
                                .cross_align(Alignment::center())
                                .child(state_caption("DISCONNECT SYNC"))
                                .child(SyncDisconnectCard::new().key("gal-dlg-disconnect")),
                        ),
                ),
            ),
            "dialogs-confirm" => demo_card(
                "Merge Warning & Zen Remote Space Delete",
                "Different-account merge warning (`can_link_account`) and Zen Spaces remote-delete confirmation.",
                glass_backdrop(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::center())
                        .cross_align(Alignment::start())
                        .spacing(24.0)
                        .child(
                            rect()
                                .spacing(8.0)
                                .cross_align(Alignment::center())
                                .child(state_caption("MERGE WARNING"))
                                .child(
                                    SyncMergeWarningCard::new(SyncMergeWarning {
                                        request_id: 1,
                                        email: "grace@zendia.example".to_string(),
                                        uid: Some("uid-grace-999".to_string()),
                                        previous_email: Some("ada@zendia.example".to_string()),
                                    })
                                    .key("gal-dlg-merge"),
                                ),
                        )
                        .child(
                            rect()
                                .spacing(8.0)
                                .cross_align(Alignment::center())
                                .child(state_caption("ZEN REMOTE SPACE DELETE"))
                                .child(
                                    SyncRemoteSpaceDeleteCard::new(PendingRemoteSpaceDelete {
                                        space_uuid: "space-uuid-work".to_string(),
                                        space_name: "Research".to_string(),
                                    })
                                    .key("gal-dlg-rspace"),
                                ),
                        ),
                ),
            ),
            _ => rect().into_element(),
        };

        ScrollView::new()
            .width(Size::fill())
            .height(Size::fill())
            .child(rect().width(Size::fill()).padding(Gaps::new_all(20.0)).child(content))
    }
}

fn avatar_specimen(caption: &str, sync: &SyncState, service_stopped: bool) -> Element {
    rect()
        .spacing(6.0)
        .cross_align(Alignment::center())
        .child(state_caption(caption))
        .child(
            rect()
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(10.0)
                .child(AccountAvatar::from_sync(sync, service_stopped, 20.0))
                .child(AccountAvatar::from_sync(sync, service_stopped, 34.0)),
        )
        .into_element()
}
