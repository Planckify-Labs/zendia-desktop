/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section showcasing application updates (the update prompts, the About dialog's states, Settings → General
//! with updates and profiles, and the notification in the sidebar after an update).

use super::profiles::seed_profiles;
use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, glass_backdrop, state_caption};
use crate::ui::chrome::about::AboutDialogCard;
use crate::ui::chrome::menus::AppMenuInteractive;
use crate::ui::chrome::sidebar::notification::SidebarNotificationCard;
use crate::ui::chrome::update_prompt::UpdatePromptCard;
use crate::ui::core_view::use_core;
use crate::ui::settings::SettingsView;
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::Command;
use zendia_browser_core::menus::{AboutUpdateStatus, build_app_menu};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::updater::{UpdatePromptKind, UpdaterState, build_update_complete_notification};

#[derive(Clone)]
pub struct ProfilesUpdatesSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for ProfilesUpdatesSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for ProfilesUpdatesSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ProfilesUpdatesSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

impl Component for ProfilesUpdatesSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let gallery_core = Arc::clone(&self.gallery_core);
        let state_id = self.state_id.as_str();

        let settings_group = use_state(|| SettingsGroupId::General);
        let settings_query = use_state(String::new);

        // Seed Settings → General & Post-Update gallery showcase ONCE on mount (never unconditionally in `render()`,
        // because `replace_model` publishes `ModelReplaced` which would otherwise trigger an infinite re-render loop).
        let seed_on_mount = state_id == "settings-general" || state_id == "post-update-banner";
        let seed_core = Arc::clone(&gallery_core);
        use_hook(move || {
            if seed_on_mount {
                let mut model = seed_core.model();
                model.about_update_status = AboutUpdateStatus::Available {
                    version: "0.2.0".to_string(),
                };
                model.updater = UpdaterState {
                    install_kind_label: "Local install".to_string(),
                    managed_by_os: false,
                    current_version: "0.1.0".to_string(),
                    available_version: Some("0.2.0".to_string()),
                    release_notes_url: Some(
                        "https://github.com/Planckify-Labs/zendia-desktop/releases/tag/v0.2.0".to_string(),
                    ),
                    manual_download_url: "https://github.com/Planckify-Labs/zendia-desktop/releases".to_string(),
                    last_checked_unix: Some(1_765_000_000),
                    prompt: Some(UpdatePromptKind::Available {
                        version: "0.2.0".to_string(),
                    }),
                };
                seed_core.stub().replace_model(model);
                seed_profiles(&seed_core, &["Work", "School"]);
            }
        });

        match state_id {
            "update-prompts" => {
                let c1 = core.clone();
                let c2 = core.clone();
                let c3 = core.clone();
                demo_card(
                    "Floating Update Prompts",
                    "Liquid Glass prompts matching Firefox / old Zendia appMenuNotifications wording.",
                    glass_backdrop(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::center())
                            .cross_align(Alignment::start())
                            .spacing(16.0)
                            .child(
                                rect().spacing(8.0).child(state_caption("UPDATE AVAILABLE")).child(
                                    UpdatePromptCard::new(UpdatePromptKind::Available {
                                        version: "0.2.0".to_string(),
                                    })
                                    .on_primary(move |_| {
                                        c1.invoke_or_log(Command::AppDownloadUpdate);
                                    })
                                    .on_dismiss(|_| {})
                                    .key("gal-upd-avail"),
                                ),
                            )
                            .child(
                                rect().spacing(8.0).child(state_caption("READY TO RESTART")).child(
                                    UpdatePromptCard::new(UpdatePromptKind::ReadyForRestart {
                                        version: "0.2.0".to_string(),
                                    })
                                    .on_primary(move |_| {
                                        c2.invoke_or_log(Command::AppRestartToUpdate);
                                    })
                                    .on_dismiss(|_| {})
                                    .key("gal-upd-restart"),
                                ),
                            )
                            .child(
                                rect().spacing(8.0).child(state_caption("MANUAL DOWNLOAD")).child(
                                    UpdatePromptCard::new(UpdatePromptKind::Manual {
                                        version: "0.2.0".to_string(),
                                        url: "https://github.com/Planckify-Labs/zendia-desktop/releases".to_string(),
                                    })
                                    .on_primary(move |_| {
                                        c3.invoke_or_log(Command::HelpReleaseNotes);
                                    })
                                    .on_dismiss(|_| {})
                                    .key("gal-upd-manual"),
                                ),
                            ),
                    ),
                )
            }
            "about-update-states" => demo_card(
                "About Zendia — Updater States",
                "Uses dedicated `update` and `restart` interface icons and dispatches real download/restart commands.",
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
                                .child(state_caption("AVAILABLE"))
                                .child(
                                    AboutDialogCard::new()
                                        .update_status_override(Some(AboutUpdateStatus::Available {
                                            version: "0.2.0".to_string(),
                                        }))
                                        .key("gal-about-avail"),
                                ),
                        )
                        .child(
                            rect()
                                .spacing(8.0)
                                .cross_align(Alignment::center())
                                .child(state_caption("DOWNLOADING"))
                                .child(
                                    AboutDialogCard::new()
                                        .update_status_override(Some(AboutUpdateStatus::Downloading {
                                            transfer: "24.8 of 64.0 MB".to_string(),
                                        }))
                                        .key("gal-about-dl"),
                                ),
                        )
                        .child(
                            rect()
                                .spacing(8.0)
                                .cross_align(Alignment::center())
                                .child(state_caption("READY FOR RESTART"))
                                .child(
                                    AboutDialogCard::new()
                                        .update_status_override(Some(AboutUpdateStatus::ReadyForRestart))
                                        .key("gal-about-ready"),
                                ),
                        ),
                ),
            ),
            "settings-general" => demo_card(
                "Settings → General (Profiles & Zendia Updates)",
                "Whether Zendia asks for a profile, which one is the default, and the updates.",
                rect()
                    .width(Size::fill())
                    .height(Size::px(700.0))
                    .child(SettingsView::new(settings_group, settings_query).key("gal-settings-general")),
            ),
            "post-update-banner" => {
                let model = core.model().read().clone();
                let key_table = zendia_browser_core::shortcuts::standard_key_table(&model.shortcut_overrides);
                let items = build_app_menu(&model, Some(&key_table));
                let notif = build_update_complete_notification(
                    "https://github.com/Planckify-Labs/zendia-desktop/releases/tag/v0.2.0",
                );
                demo_card(
                    "Post-Update Notification & App Menu Update Banner",
                    "Sidebar \"Update Complete!\" notice (ZenUpdates.mjs) alongside App Menu update banner.",
                    glass_backdrop(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .main_align(Alignment::center())
                            .cross_align(Alignment::start())
                            .spacing(28.0)
                            .child(
                                rect()
                                    .width(Size::px(280.0))
                                    .spacing(8.0)
                                    .child(state_caption("SIDEBAR UPDATE COMPLETE"))
                                    .child(SidebarNotificationCard::new(notif).key("gal-post-update-notif")),
                            )
                            .child(
                                rect()
                                    .spacing(8.0)
                                    .child(state_caption("APP MENU UPDATE BANNER"))
                                    .child(
                                        AppMenuInteractive::new(items, 1.0)
                                            .capture_global_keys(false)
                                            .key("gal-app-menu-upd"),
                                    ),
                            ),
                    ),
                )
            }
            _ => rect().into_element(),
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
