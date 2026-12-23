/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings → Privacy & Security:
//! - Enhanced Tracking Protection (Ladybird Engine Content Blocker + Zendia Shield / uBlock Origin + exceptions)
//! - Website Privacy Preferences (Global Privacy Control, Do Not Track removal notice)
//! - Cookies and Site Data (live disk usage, Clear Data…, Clear on Exit, Manage Exceptions…)
//! - History (Remember / Never remember / Custom, Clear History…, Clear on Shutdown Settings…)
//! - Permissions (Location, Camera, Microphone, Notifications, Autoplay, Pop-ups & third-party redirects, others)
//! - HTTPS-Only Mode (All windows / Private windows only / Off + exceptions)
//! - DNS over HTTPS (Default / Increased / Max / Off, Cloudflare / NextDNS / Quad9 / Custom, DNSSEC, exceptions)
//! - Certificates (read-only Linux system root CA viewer)

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::{ControlTile, Pill};
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsToggleRow, action_row, field_line, opened,
    quiet_note, section_heading_with_action, settings_card, settings_group_section, site_line, subsection_heading,
    websites,
};
use crate::ui::settings::tiles::{PickSetting, SettingTile, tile_grid, use_page_width};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::privacy::{
    ClearDataDialogMode, CookieException, CookieExceptionPolicy, DohMode, DohProvider, EngineDnsType, HistoryMode,
    HttpsOnlyMode, format_data_size,
};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::site_info::{PermissionState, SitePermissionKind};
use zendia_module_api::ui::UiTone;

#[derive(Clone, PartialEq)]
pub struct PrivacyGroup;

fn set_bool(core: &CoreView, key: &str, value: bool) {
    core.invoke_or_log(Command::SettingsSet {
        key: key.to_string(),
        value: value.to_string(),
    });
}

#[derive(Clone, PartialEq)]
struct PermSiteRow {
    origin: String,
    host: String,
    kind: SitePermissionKind,
    state: PermissionState,
}

impl Component for PrivacyGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let width = use_page_width();

        // Pull live engine settings and disk usage estimate once when entering Privacy & Security.
        let mount_core = core.clone();
        use_hook(move || {
            mount_core.invoke_or_log(Command::PrivacyRefreshEngineSettings);
        });

        let (settings, privacy, shield_enabled, defaults, site_perms) = {
            let model = core.model().read();
            let mut perms: Vec<PermSiteRow> = Vec::new();
            for info in model.site_info.values() {
                let host = if info.host.is_empty() {
                    info.origin.clone()
                } else {
                    info.host.clone()
                };
                for perm in &info.permissions {
                    if perm.state != PermissionState::Prompt {
                        perms.push(PermSiteRow {
                            origin: info.origin.clone(),
                            host: host.clone(),
                            kind: perm.kind,
                            state: perm.state,
                        });
                    }
                }
            }
            perms.sort_by(|a, b| a.host.cmp(&b.host).then_with(|| a.origin.cmp(&b.origin)));
            (
                model.settings.clone(),
                model.privacy.clone(),
                model.shield_enabled,
                model.permission_defaults,
                perms,
            )
        };

        let reset_core = core.clone();
        let cb_toggle_core = core.clone();
        let shield_toggle_core = core.clone();
        let gpc_core = core.clone();
        let clear_site_data_core = core.clone();
        let history_mode_core = core.clone();
        let clear_history_core = core.clone();
        let clear_on_close_core = core.clone();
        let shutdown_settings_core = core.clone();
        let doh_provider_core = core.clone();
        let doh_dnssec_core = core.clone();
        let certs_core = core.clone();

        // -------------------------------------------------------------------------------------------------------------
        // 1. Enhanced Tracking Protection
        // -------------------------------------------------------------------------------------------------------------
        let cb_exceptions = privacy.content_blocker_disabled_sites.clone();
        let cb_add_core = core.clone();
        let cb_rem_core = core.clone();
        let cb_clear_core = core.clone();

        let blocker_on = privacy.content_blocker_enabled;
        let tracking_tiles = tile_grid(
            width,
            vec![
                ControlTile::switch("tracking-protection", "Content blocker", blocker_on)
                    .detail("Ladybird's own lists of trackers and ads")
                    .on_press(move |()| {
                        cb_toggle_core.invoke_or_log(Command::PrivacySetContentBlockerEnabled { enabled: !blocker_on });
                    })
                    .into_element(),
                ControlTile::switch("filter", "Zendia Shield", shield_enabled)
                    .detail("uBlock Origin: more lists, hidden page parts, and its element zapper")
                    .on_press(move |()| {
                        shield_toggle_core.invoke_or_log(Command::ShieldSetEnabled {
                            enabled: !shield_enabled,
                        });
                    })
                    .into_element(),
            ],
        );
        let tracking_card = settings_card(vec![
            SimpleExceptionsBlock {
                icon: "tracking-protection-off",
                title: "Websites without it".to_string(),
                description: "The content blocker is off there.".to_string(),
                placeholder: "example.com".to_string(),
                empty_text: "No websites have content blocking turned off.".to_string(),
                hosts: cb_exceptions,
                on_add: EventHandler::new(move |site| {
                    cb_add_core.invoke_or_log(Command::PrivacySetContentBlockerForSite { site, enabled: false });
                }),
                on_remove: EventHandler::new(move |site| {
                    cb_rem_core.invoke_or_log(Command::PrivacySetContentBlockerForSite { site, enabled: true });
                }),
                on_clear_all: Some(EventHandler::new(move |_| {
                    cb_clear_core.invoke_or_log(Command::PrivacyContentBlockerClearExceptions);
                })),
                key: DiffKey::from(&"privacy-cb-exceptions"),
            }
            .into_element(),
        ]);

        // -------------------------------------------------------------------------------------------------------------
        // 2. Website Privacy Preferences
        // -------------------------------------------------------------------------------------------------------------
        let gpc_on = settings.global_privacy_control;
        let privacy_prefs = ControlTile::switch("privacy", "Do not sell or share my data", gpc_on)
            .detail("Tells every website so with the Global Privacy Control signal, which replaced Do Not Track")
            .on_press(move |()| {
                gpc_core.invoke_or_log(Command::PrivacySetGlobalPrivacyControl { enabled: !gpc_on });
            })
            .into_element();

        // -------------------------------------------------------------------------------------------------------------
        // 3. Cookies and Site Data
        // -------------------------------------------------------------------------------------------------------------
        let (usage, usage_detail) = if privacy.estimating_total {
            (
                "Cookies and site data".to_string(),
                "Measuring what is stored…".to_string(),
            )
        } else if let Some(sizes) = privacy.total_sizes {
            (
                format!("{} stored", format_data_size(sizes.total_disk_bytes())),
                format!(
                    "{} in cookies and site data, {} in cached pages",
                    format_data_size(sizes.total_site_data_size),
                    format_data_size(sizes.total_cache_size)
                ),
            )
        } else {
            (
                "Cookies and site data".to_string(),
                "How much is stored shows once the browser engine answers.".to_string(),
            )
        };

        let cookies_tile = SettingTile::new("privacy.delete_cookies_on_close", "clean", "Delete when Zendia closes")
            .detail("Cookies and site data go at every exit, but for the websites you allow below")
            .into_element();
        let cookies_card = settings_card(vec![
            action_row(
                "cookies",
                false,
                &usage,
                Some(&usage_detail),
                vec![
                    SettingsButton::new("Clear Data…", move |_| {
                        clear_site_data_core.invoke_or_log(Command::ClearDataDialogOpen {
                            mode: ClearDataDialogMode::ClearSiteData,
                            from_settings: true,
                        });
                    })
                    .into_element(),
                ],
            ),
            CookieExceptionsBlock {
                exceptions: settings.cookie_exceptions.clone(),
                key: DiffKey::from(&"privacy-cookie-exceptions"),
            }
            .into_element(),
        ]);

        // -------------------------------------------------------------------------------------------------------------
        // 4. History
        // -------------------------------------------------------------------------------------------------------------
        let history_choice = PickSetting {
            options: HistoryMode::ALL
                .iter()
                .map(|mode| {
                    let (icon, label, detail) = match mode {
                        HistoryMode::Remember => ("history", "Remember", "Pages, files, searches"),
                        HistoryMode::NeverRemember => ("private-window", "Never", "As in a private window"),
                        HistoryMode::Custom => ("sliders", "Custom", "Choose what is kept"),
                    };
                    (mode.as_str().to_string(), icon, label.to_string(), detail.to_string())
                })
                .collect(),
            selected: settings.history_mode.as_str().to_string(),
            on_select: EventHandler::new(move |value| {
                history_mode_core.invoke_or_log(Command::SettingsSet {
                    key: "privacy.history_mode".to_string(),
                    value,
                });
            }),
        }
        .into_element();
        let mut history_children: Vec<Element> = vec![history_choice];
        if settings.history_mode == HistoryMode::Custom {
            history_children.push(tile_grid(
                width,
                vec![
                    SettingTile::new("privacy.remember_browsing_history", "globe", "Pages and downloads")
                        .detail("Keep the pages you visit and the files you download")
                        .into_element(),
                    SettingTile::new("privacy.form_history", "search", "Searches and forms")
                        .detail("Keep what you type in search fields and forms")
                        .into_element(),
                ],
            ));
            history_children.push(settings_card(vec![
                SettingsToggleRow::new(
                    "Clear when Zendia closes",
                    settings.clear_history_on_close,
                    move |checked| set_bool(&clear_on_close_core, "privacy.clear_history_on_close", checked),
                )
                .icon("clean")
                .into_element(),
                action_row(
                    "sliders",
                    false,
                    "What is cleared then",
                    None,
                    vec![
                        SettingsButton::new("Choose…", move |_| {
                            shutdown_settings_core.invoke_or_log(Command::ClearDataDialogOpen {
                                mode: ClearDataDialogMode::ClearOnShutdown,
                                from_settings: true,
                            });
                        })
                        .disabled(!settings.clear_history_on_close)
                        .into_element(),
                    ],
                ),
            ]));
        }
        history_children.push(settings_card(vec![action_row(
            "last-hour",
            false,
            "Clear what is there now",
            Some("Recent visits, cookies, cache, form entries or site settings."),
            vec![
                SettingsButton::new("Clear History…", move |_| {
                    clear_history_core.invoke_or_log(Command::ClearDataDialogOpen {
                        mode: ClearDataDialogMode::ClearHistory,
                        from_settings: true,
                    });
                })
                .into_element(),
            ],
        )]));

        // -------------------------------------------------------------------------------------------------------------
        // 5. Permissions
        // -------------------------------------------------------------------------------------------------------------
        let rows_for = |kind: SitePermissionKind| -> Vec<PermSiteRow> {
            site_perms.iter().filter(|r| r.kind == kind).cloned().collect()
        };
        let other_perm_rows: Vec<PermSiteRow> = site_perms
            .iter()
            .filter(|r| {
                !matches!(
                    r.kind,
                    SitePermissionKind::Location
                        | SitePermissionKind::Camera
                        | SitePermissionKind::Microphone
                        | SitePermissionKind::Notifications
                        | SitePermissionKind::Autoplay
                        | SitePermissionKind::Popups
                )
            })
            .cloned()
            .collect();

        let mut perm_children: Vec<Element> = vec![
            PermissionCategorySection {
                kind: SitePermissionKind::Location,
                title: "Location".to_string(),
                icon: "location".to_string(),
                block_new_label: Some("Block every new request for your location".to_string()),
                block_new_checked: defaults.block_new_location,
                rows: rows_for(SitePermissionKind::Location),
                key: DiffKey::from(&"perm-sec-location"),
            }
            .into_element(),
            PermissionCategorySection {
                kind: SitePermissionKind::Camera,
                title: "Camera".to_string(),
                icon: "camera".to_string(),
                block_new_label: Some("Block every new request for your camera".to_string()),
                block_new_checked: defaults.block_new_camera,
                rows: rows_for(SitePermissionKind::Camera),
                key: DiffKey::from(&"perm-sec-camera"),
            }
            .into_element(),
            PermissionCategorySection {
                kind: SitePermissionKind::Microphone,
                title: "Microphone".to_string(),
                icon: "microphone".to_string(),
                block_new_label: Some("Block every new request for your microphone".to_string()),
                block_new_checked: defaults.block_new_microphone,
                rows: rows_for(SitePermissionKind::Microphone),
                key: DiffKey::from(&"perm-sec-microphone"),
            }
            .into_element(),
            PermissionCategorySection {
                kind: SitePermissionKind::Notifications,
                title: "Notifications".to_string(),
                icon: "notifications".to_string(),
                block_new_label: Some("Block every new request to notify you".to_string()),
                block_new_checked: defaults.block_new_notifications,
                rows: rows_for(SitePermissionKind::Notifications),
                key: DiffKey::from(&"perm-sec-notifications"),
            }
            .into_element(),
            PermissionCategorySection {
                kind: SitePermissionKind::Autoplay,
                title: "Autoplay".to_string(),
                icon: "autoplay".to_string(),
                block_new_label: Some("Block sound that plays by itself on new websites".to_string()),
                block_new_checked: defaults.block_new_autoplay,
                rows: rows_for(SitePermissionKind::Autoplay),
                key: DiffKey::from(&"perm-sec-autoplay"),
            }
            .into_element(),
            PermissionCategorySection {
                kind: SitePermissionKind::Popups,
                title: "Pop-ups".to_string(),
                icon: "popups".to_string(),
                block_new_label: None,
                block_new_checked: false,
                rows: rows_for(SitePermissionKind::Popups),
                key: DiffKey::from(&"perm-sec-popups"),
            }
            .into_element(),
        ];

        if !other_perm_rows.is_empty() {
            perm_children.push(
                OtherPermissionsSection {
                    rows: other_perm_rows,
                    key: DiffKey::from(&"perm-sec-other"),
                }
                .into_element(),
            );
        }

        let permissions_card = settings_card(perm_children);
        let popups_tile = SettingTile::new("privacy.block_popups", "popups-blocked", "Block pop-ups and redirects")
            .detail("Windows and jumps to another website that you did not ask for")
            .into_element();

        // -------------------------------------------------------------------------------------------------------------
        // 6. HTTPS-Only Mode
        // -------------------------------------------------------------------------------------------------------------
        let https_core = core.clone();
        let https_choice = PickSetting {
            options: HttpsOnlyMode::ALL
                .iter()
                .map(|mode| {
                    let (icon, label, detail) = match mode {
                        HttpsOnlyMode::AllWindows => ("lock", "Every window", "Always HTTPS"),
                        HttpsOnlyMode::PrivateOnly => ("private-window", "Private windows", "HTTPS there only"),
                        HttpsOnlyMode::Off => ("not-secure", "Off", "HTTP stays HTTP"),
                    };
                    (mode.as_str().to_string(), icon, label.to_string(), detail.to_string())
                })
                .collect(),
            selected: settings.https_only_mode.as_str().to_string(),
            on_select: EventHandler::new(move |value: String| {
                if let Some(mode) = HttpsOnlyMode::parse(&value) {
                    https_core.invoke_or_log(Command::PrivacySetHttpsOnly { mode });
                }
            }),
        }
        .into_element();

        let https_add_core = core.clone();
        let https_rem_core = core.clone();
        let https_card = settings_card(vec![
            SimpleExceptionsBlock {
                icon: "not-secure",
                title: "Websites left on HTTP".to_string(),
                description: "For old sites that have no HTTPS.".to_string(),
                placeholder: "legacy.example.org".to_string(),
                empty_text: "No HTTPS-Only Mode exceptions saved.".to_string(),
                hosts: settings.https_only_exceptions.clone(),
                on_add: EventHandler::new(move |host| {
                    https_add_core.invoke_or_log(Command::PrivacyHttpsOnlyExceptionAdd { host });
                }),
                on_remove: EventHandler::new(move |host| {
                    https_rem_core.invoke_or_log(Command::PrivacyHttpsOnlyExceptionRemove { host });
                }),
                on_clear_all: None,
                key: DiffKey::from(&"privacy-https-exceptions"),
            }
            .into_element(),
        ]);
        let https_note = quiet_note(
            "Applies to addresses you type and to bookmarks, history and new tabs. This computer's own addresses are left \
             alone.",
        );

        // -------------------------------------------------------------------------------------------------------------
        // 7. DNS over HTTPS (mapped onto Ladybird's DNS-over-TLS / UDP dnsSettings)
        // -------------------------------------------------------------------------------------------------------------
        let doh_active =
            privacy.dns.forcibly_enabled || (privacy.dns.custom && settings.doh_mode.uses_provider_picker());
        let doh_status = if privacy.dns.forcibly_enabled {
            "On, set by the engine's launch flags"
        } else if doh_active {
            "On"
        } else if settings.doh_mode == DohMode::Off {
            "Off"
        } else {
            "Using the system's DNS"
        };

        let active_provider_summary = if privacy.dns.custom && !privacy.dns.server.is_empty() {
            format!(
                "{} ({}:{} via {})",
                DohProvider::from_engine_server(&privacy.dns.server).display_name(),
                privacy.dns.server,
                privacy.dns.port,
                privacy.dns.dns_type.as_str().to_ascii_uppercase()
            )
        } else {
            "System default resolver".to_string()
        };

        let doh_mode_core = core.clone();
        let doh_choice = PickSetting {
            options: DohMode::ALL
                .iter()
                .map(|mode| {
                    let (icon, label, detail) = match mode {
                        DohMode::Default => ("sparkles", "Default", "Zendia decides"),
                        DohMode::Increased => ("tracking-protection", "Increased", "Your provider"),
                        DohMode::Max => ("lock", "Max", "Never the system's"),
                        DohMode::Off => ("tracking-protection-off", "Off", "The system's DNS"),
                    };
                    (mode.as_str().to_string(), icon, label.to_string(), detail.to_string())
                })
                .collect(),
            selected: settings.doh_mode.as_str().to_string(),
            on_select: EventHandler::new(move |value: String| {
                doh_mode_core.invoke_or_log(Command::PrivacySetDoh {
                    mode: DohMode::parse(&value),
                    provider: None,
                    custom_uri: None,
                    custom_type: None,
                    dnssec: None,
                });
            }),
        }
        .into_element();
        let mut doh_children: Vec<Element> = vec![action_row(
            "local-network",
            doh_active,
            doh_status,
            Some(&active_provider_summary),
            Vec::new(),
        )];
        if let Some(proxy_server) = privacy.dns.proxy_server.as_ref() {
            doh_children.push(quiet_note(format!(
                "A proxy ({proxy_server}) is in use; it may look addresses up itself."
            )));
        }

        if settings.doh_mode.uses_provider_picker() {
            let provider_options: Vec<(String, String)> = DohProvider::ALL
                .iter()
                .map(|p| (p.as_str().to_string(), p.label().to_string()))
                .collect();
            doh_children.push(
                SettingsDropdownRow::new(
                    "Provider",
                    settings.doh_provider.as_str(),
                    provider_options,
                    move |val: String| {
                        if let Some(provider) = DohProvider::parse(&val) {
                            doh_provider_core.invoke_or_log(Command::PrivacySetDoh {
                                mode: None,
                                provider: Some(provider),
                                custom_uri: None,
                                custom_type: None,
                                dnssec: None,
                            });
                        }
                    },
                )
                .description(if settings.doh_provider == DohProvider::Custom {
                    "Enter a custom DNS-over-TLS or UDP resolver hostname or IP address."
                } else {
                    settings.doh_provider.doh_uri()
                })
                .into_element(),
            );

            if settings.doh_provider == DohProvider::Custom {
                doh_children.push(
                    DohCustomEditor {
                        initial_uri: settings.doh_custom_uri.clone(),
                        dns_type: settings.doh_custom_type,
                        error: privacy.doh_error.clone(),
                        key: DiffKey::from(&"privacy-doh-custom"),
                    }
                    .into_element(),
                );
            }

            doh_children.push(
                SettingsToggleRow::new("Check answers with DNSSEC", settings.doh_dnssec, move |checked| {
                    doh_dnssec_core.invoke_or_log(Command::PrivacySetDoh {
                        mode: None,
                        provider: None,
                        custom_uri: None,
                        custom_type: None,
                        dnssec: Some(checked),
                    });
                })
                .description("Where the provider supports it.")
                .into_element(),
            );
        }

        let doh_exc_add_core = core.clone();
        let doh_exc_rem_core = core.clone();
        doh_children.push(
            SimpleExceptionsBlock {
                icon: "globe",
                title: "Domains left out".to_string(),
                description: "Saved for when the engine can look them up another way.".to_string(),
                placeholder: "intranet.local".to_string(),
                empty_text: "No DNS protection exceptions saved.".to_string(),
                hosts: settings.doh_exceptions.clone(),
                on_add: EventHandler::new(move |host| {
                    doh_exc_add_core.invoke_or_log(Command::PrivacyDohExceptionAdd { host });
                }),
                on_remove: EventHandler::new(move |host| {
                    doh_exc_rem_core.invoke_or_log(Command::PrivacyDohExceptionRemove { host });
                }),
                on_clear_all: None,
                key: DiffKey::from(&"privacy-doh-exceptions"),
            }
            .into_element(),
        );
        let doh_card = settings_card(doh_children);
        let doh_note = quiet_note(
            "Increased and Max ask your provider over DNS over TLS (port 853), which is what the engine supports today.",
        );

        // -------------------------------------------------------------------------------------------------------------
        // 8. Certificates
        // -------------------------------------------------------------------------------------------------------------
        let certs_card = settings_card(vec![action_row(
            "lock",
            false,
            "Trusted certificate authorities",
            Some("The ones your system trusts, to look at."),
            vec![
                SettingsButton::new("View Certificates…", move |_| {
                    certs_core.invoke_or_log(Command::PrivacyCertificatesOpen);
                })
                .into_element(),
            ],
        )]);

        // -------------------------------------------------------------------------------------------------------------
        // Assemble Privacy & Security page
        // -------------------------------------------------------------------------------------------------------------
        let section = |title: &str, detail: Option<&str>, children: Vec<Element>| {
            let mut all = vec![subsection_heading(title, detail)];
            all.extend(children);
            settings_group_section(all)
        };
        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading_with_action(
                "Privacy & Security",
                Some("What websites may learn, keep and use, and how your connections are protected."),
                Some(
                    SettingsButton::new("Reset", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Privacy,
                        });
                    })
                    .icon("reset")
                    .into_element(),
                ),
            ))
            .child(section(
                "Tracking protection",
                None,
                vec![tracking_tiles, tracking_card, privacy_prefs],
            ))
            .child(section("Cookies and site data", None, vec![cookies_card, cookies_tile]))
            .child(section("History", None, history_children))
            .child(section(
                "Permissions",
                Some("What websites may use, for each website and for new ones."),
                vec![popups_tile, permissions_card],
            ))
            .child(section("HTTPS only", None, vec![https_choice, https_card, https_note]))
            .child(section("Secure DNS", None, vec![doh_choice, doh_card, doh_note]))
            .child(section("Certificates", None, vec![certs_card]))
    }
}

// =====================================================================================================================
// Helper views & stateful sub-components (each hook lives in its own Component with a stable DiffKey)
// =====================================================================================================================

/// Collapsible inline host-list editor for Content Blocker, HTTPS-Only, and DoH exceptions.
#[derive(Clone, PartialEq)]
struct SimpleExceptionsBlock {
    icon: &'static str,
    title: String,
    description: String,
    placeholder: String,
    empty_text: String,
    hosts: Vec<String>,
    on_add: EventHandler<String>,
    on_remove: EventHandler<String>,
    on_clear_all: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for SimpleExceptionsBlock {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SimpleExceptionsBlock {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut expanded = use_state(|| false);
        let mut draft = use_state(String::new);
        let is_expanded = *expanded.read();
        let count = self.hosts.len();

        let row = action_row(
            self.icon,
            false,
            &self.title,
            Some(&if count == 0 {
                self.description.clone()
            } else {
                format!("{}. {}", websites(count), self.description)
            }),
            vec![
                SettingsButton::new(if is_expanded { "Done" } else { "Manage…" }, move |_| {
                    let next = !*expanded.peek();
                    expanded.set(next);
                })
                .into_element(),
            ],
        );
        let inner = is_expanded.then(|| {
            let on_add = self.on_add.clone();
            let mut add = move || {
                let host = draft.peek().trim().to_string();
                if !host.is_empty() {
                    on_add.call(host);
                    draft.set(String::new());
                }
            };
            let mut submit = add.clone();
            let mut field = vec![
                WellField::new(draft, self.placeholder.clone())
                    .on_submit(move |_: String| submit())
                    .into_element(),
                SettingsButton::new("Add", move |_| add()).into_element(),
            ];
            if let Some(clear) = self.on_clear_all.clone().filter(|_| count > 0) {
                field.push(
                    SettingsButton::new("Remove All", move |_| clear.call(()))
                        .danger(true)
                        .into_element(),
                );
            }
            let mut children = vec![field_line(field)];
            children.extend(self.hosts.iter().map(|host| {
                let on_remove = self.on_remove.clone();
                let removed = host.clone();
                site_line(
                    &theme,
                    format!("exc-{host}"),
                    host.clone(),
                    vec![
                        SettingsButton::new("Remove", move |_| on_remove.call(removed.clone()))
                            .danger(true)
                            .into_element(),
                    ],
                )
            }));
            if self.hosts.is_empty() {
                children.push(quiet_note(self.empty_text.clone()));
            }
            opened(children)
        });
        rect().width(Size::fill()).child(row).maybe_child(inner)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Collapsible Cookies and Site Data exceptions editor (Allow vs Block per host).
#[derive(Clone, PartialEq)]
struct CookieExceptionsBlock {
    exceptions: Vec<CookieException>,
    key: DiffKey,
}

impl KeyExt for CookieExceptionsBlock {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for CookieExceptionsBlock {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut expanded = use_state(|| false);
        let mut draft = use_state(String::new);
        let is_expanded = *expanded.read();
        let count = self.exceptions.len();
        let detail = "Cookies always kept, or never taken.";

        let row = action_row(
            "globe",
            false,
            "Websites of your choice",
            Some(&if count == 0 {
                detail.to_string()
            } else {
                format!("{}. {detail}", websites(count))
            }),
            vec![
                SettingsButton::new(if is_expanded { "Done" } else { "Manage…" }, move |_| {
                    let next = !*expanded.peek();
                    expanded.set(next);
                })
                .into_element(),
            ],
        );
        let inner = is_expanded.then(|| {
            let set = |policy: CookieExceptionPolicy, label: &str| {
                let core = core.clone();
                SettingsButton::new(label, move |_| {
                    let host = draft.peek().trim().to_string();
                    if !host.is_empty() {
                        core.invoke_or_log(Command::PrivacyCookieExceptionSet { host, policy });
                        draft.set(String::new());
                    }
                })
                .into_element()
            };
            let mut field = vec![
                WellField::new(draft, "example.com").into_element(),
                set(CookieExceptionPolicy::Allow, "Allow"),
                set(CookieExceptionPolicy::Block, "Block"),
            ];
            if count > 0 {
                let core = core.clone();
                field.push(
                    SettingsButton::new("Remove All", move |_| {
                        core.invoke_or_log(Command::PrivacyCookieExceptionsClear);
                    })
                    .danger(true)
                    .into_element(),
                );
            }
            let mut children = vec![field_line(field)];
            children.extend(self.exceptions.iter().map(|exception| {
                let core = core.clone();
                let host = exception.host.clone();
                site_line(
                    &theme,
                    format!("cookie-exc-{host}"),
                    host.clone(),
                    vec![
                        Pill::new(exception.policy.label())
                            .tone(match exception.policy {
                                CookieExceptionPolicy::Allow => UiTone::Success,
                                CookieExceptionPolicy::Block => UiTone::Danger,
                            })
                            .into_element(),
                        SettingsButton::new("Remove", move |_| {
                            core.invoke_or_log(Command::PrivacyCookieExceptionRemove { host: host.clone() });
                        })
                        .danger(true)
                        .into_element(),
                    ],
                )
            }));
            if self.exceptions.is_empty() {
                children.push(quiet_note("No websites yet."));
            }
            opened(children)
        });
        rect().width(Size::fill()).child(row).maybe_child(inner)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Expandable per-permission manager row (Location, Camera, Microphone, Notifications, Autoplay, Pop-ups).
#[derive(Clone, PartialEq)]
struct PermissionCategorySection {
    kind: SitePermissionKind,
    title: String,
    icon: String,
    block_new_label: Option<String>,
    block_new_checked: bool,
    rows: Vec<PermSiteRow>,
    key: DiffKey,
}

impl KeyExt for PermissionCategorySection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PermissionCategorySection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut expanded = use_state(|| false);
        let search = use_state(String::new);

        let is_expanded = *expanded.read();
        let count = self.rows.len();
        let summary = match (count, self.block_new_checked) {
            (0, false) => "Websites ask first".to_string(),
            (0, true) => "Blocked for new websites".to_string(),
            (_, false) => websites(count),
            (_, true) => format!("{}. Blocked for new ones", websites(count)),
        };

        let query = search.read().trim().to_ascii_lowercase();
        let filtered: Vec<PermSiteRow> = self
            .rows
            .iter()
            .filter(|row| {
                query.is_empty()
                    || row.host.to_ascii_lowercase().contains(&query)
                    || row.origin.to_ascii_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let kind = self.kind;
        let policy_core = core.clone();
        let clear_core = core.clone();

        let site_rows: Vec<Element> = filtered
            .into_iter()
            .map(|row| {
                let c_toggle = core.clone();
                let c_remove = core.clone();
                let origin_t = row.origin.clone();
                let origin_r = row.origin.clone();
                let is_allow = row.state == PermissionState::Allow;
                let next_state = if is_allow {
                    PermissionState::Block
                } else {
                    PermissionState::Allow
                };
                let (pill_label, pill_tone) = match row.state {
                    PermissionState::Allow => ("Allow", UiTone::Success),
                    PermissionState::AllowSession => ("Allow for this session", UiTone::Success),
                    PermissionState::Block => ("Block", UiTone::Danger),
                    PermissionState::BlockAll => ("Block All", UiTone::Danger),
                    PermissionState::Prompt => ("Ask", UiTone::Neutral),
                };
                site_line(
                    &theme,
                    format!("perm-row-{}-{}", row.kind.as_str(), row.origin),
                    row.host,
                    vec![
                        Pill::new(pill_label).tone(pill_tone).into_element(),
                        SettingsButton::new(if is_allow { "Block" } else { "Allow" }, move |_| {
                            c_toggle.invoke_or_log(Command::SitePermissionSet {
                                origin: Some(origin_t.clone()),
                                permission: kind,
                                state: next_state,
                            });
                        })
                        .into_element(),
                        SettingsButton::new("Remove", move |_| {
                            c_remove.invoke_or_log(Command::SitePermissionSet {
                                origin: Some(origin_r.clone()),
                                permission: kind,
                                state: PermissionState::Prompt,
                            });
                        })
                        .danger(true)
                        .into_element(),
                    ],
                )
            })
            .collect();

        let row = action_row(
            &self.icon,
            false,
            &self.title,
            Some(&summary),
            vec![
                SettingsButton::new(if is_expanded { "Done" } else { "Manage…" }, move |_| {
                    let next = !*expanded.peek();
                    expanded.set(next);
                })
                .into_element(),
            ],
        );
        let inner = is_expanded.then(|| {
            let mut children: Vec<Element> = Vec::new();
            if count > 0 {
                children.push(field_line(vec![
                    WellField::new(search, "Find a website").into_element(),
                    SettingsButton::new("Remove All", move |_| {
                        clear_core.invoke_or_log(Command::SitePermissionClearAll { permission: kind });
                    })
                    .danger(true)
                    .into_element(),
                ]));
            }
            if site_rows.is_empty() {
                children.push(quiet_note(if count == 0 {
                    "No website has an answer saved yet."
                } else {
                    "No website matches."
                }));
            } else {
                children.extend(site_rows);
            }
            let block_new = self.block_new_label.as_ref().map(|label| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, 0.0, 0.0, 48.0))
                    .child(SettingsToggleRow::new(
                        label.clone(),
                        self.block_new_checked,
                        move |block_new| {
                            policy_core.invoke_or_log(Command::SitePermissionPolicySet {
                                permission: kind,
                                block_new,
                            });
                        },
                    ))
            });
            rect()
                .width(Size::fill())
                .maybe_child(block_new)
                .child(opened(children))
        });
        rect().width(Size::fill()).child(row).maybe_child(inner)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Lists any remaining non-primary saved `SitePermissionKind`s (Screen Share, Clipboard, MIDI, JavaScript, Images).
#[derive(Clone, PartialEq)]
struct OtherPermissionsSection {
    rows: Vec<PermSiteRow>,
    key: DiffKey,
}

impl KeyExt for OtherPermissionsSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for OtherPermissionsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut expanded = use_state(|| false);
        let is_expanded = *expanded.read();
        let row = action_row(
            "permissions",
            false,
            "Other permissions",
            Some(&format!("{} saved", self.rows.len())),
            vec![
                SettingsButton::new(if is_expanded { "Done" } else { "Manage…" }, move |_| {
                    let next = !*expanded.peek();
                    expanded.set(next);
                })
                .into_element(),
            ],
        );
        let inner = is_expanded.then(|| {
            opened(
                self.rows
                    .iter()
                    .map(|row| {
                        let core = core.clone();
                        let origin = row.origin.clone();
                        let kind = row.kind;
                        let allowed = row.state == PermissionState::Allow;
                        site_line(
                            &theme,
                            format!("other-perm-{}-{}", kind.as_str(), row.origin),
                            format!("{} · {}", row.host, kind.label()),
                            vec![
                                Pill::new(if allowed { "Allow" } else { "Block" })
                                    .tone(if allowed { UiTone::Success } else { UiTone::Danger })
                                    .into_element(),
                                SettingsButton::new("Remove", move |_| {
                                    core.invoke_or_log(Command::SitePermissionSet {
                                        origin: Some(origin.clone()),
                                        permission: kind,
                                        state: PermissionState::Prompt,
                                    });
                                })
                                .danger(true)
                                .into_element(),
                            ],
                        )
                    })
                    .collect(),
            )
        });
        rect().width(Size::fill()).child(row).maybe_child(inner)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Custom DNS endpoint input + transport selector (TLS vs UDP) + validation error display.
#[derive(Clone, PartialEq)]
struct DohCustomEditor {
    initial_uri: String,
    dns_type: EngineDnsType,
    error: Option<String>,
    key: DiffKey,
}

impl KeyExt for DohCustomEditor {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DohCustomEditor {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut draft = use_state(|| self.initial_uri.clone());
        let mut last_synced = use_state(|| self.initial_uri.clone());

        if *last_synced.peek() != self.initial_uri {
            last_synced.set(self.initial_uri.clone());
            draft.set_if_modified(self.initial_uri.clone());
        }

        let set = {
            let core = core.clone();
            move |custom_type: Option<EngineDnsType>| {
                core.invoke_or_log(Command::PrivacySetDoh {
                    mode: None,
                    provider: Some(DohProvider::Custom),
                    custom_uri: Some(draft.peek().clone()),
                    custom_type,
                    dnssec: None,
                });
            }
        };
        let submit = set.clone();
        let apply = set.clone();
        rect()
            .width(Size::fill())
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                    .spacing(6.0)
                    .child(field_line(vec![
                        WellField::new(draft, "dns.quad9.net or 1.1.1.1:853")
                            .on_submit(move |_: String| submit(None))
                            .into_element(),
                        SettingsButton::new("Apply", move |_| apply(None))
                            .primary(true)
                            .into_element(),
                    ]))
                    .maybe_child(self.error.as_ref().map(|error| {
                        label()
                            .text(error.clone())
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Danger))
                    })),
            )
            .child(SettingsChoiceRow::new(
                "Ask it over",
                match self.dns_type {
                    EngineDnsType::Tls => "tls",
                    EngineDnsType::Udp => "udp",
                },
                vec![
                    ("tls".to_string(), "TLS (853)".to_string()),
                    ("udp".to_string(), "UDP (53)".to_string()),
                ],
                move |value: String| {
                    set(Some(if value == "udp" {
                        EngineDnsType::Udp
                    } else {
                        EngineDnsType::Tls
                    }));
                },
            ))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
