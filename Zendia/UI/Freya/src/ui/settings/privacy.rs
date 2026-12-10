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
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::text_field::TextField;
use crate::ui::kit::{Icon, IconSize, Pill, Spinner, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsCheckboxRow, SettingsDropdownRow, SettingsPalette, SettingsToggleRow,
    section_heading_with_action, settings_card, settings_group_section, subsection_heading,
};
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
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);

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
        let delete_cookies_core = core.clone();
        let history_mode_core = core.clone();
        let clear_history_core = core.clone();
        let remember_hist_core = core.clone();
        let remember_form_core = core.clone();
        let clear_on_close_core = core.clone();
        let shutdown_settings_core = core.clone();
        let popups_core = core.clone();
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

        let tracking_card = settings_card(vec![
            SettingsToggleRow::new(
                "Engine Content Blocker",
                privacy.content_blocker_enabled,
                move |enabled| {
                    cb_toggle_core.invoke_or_log(Command::PrivacySetContentBlockerEnabled { enabled });
                },
            )
            .description(
                "Uses Ladybird’s built-in tracker and content filter lists. Per-site exceptions sync with the address \
                 bar Site Data Panel.",
            )
            .into_element(),
            SettingsToggleRow::new("Zendia Shield (uBlock Origin)", shield_enabled, move |enabled| {
                shield_toggle_core.invoke_or_log(Command::ShieldSetEnabled { enabled });
            })
            .description(
                "Runs uBlock Origin alongside the engine content blocker for cosmetic filtering, network rules, and \
                 element zapping.",
            )
            .into_element(),
            section_divider(&palette),
            SimpleExceptionsBlock {
                title: "Tracking Protection Exceptions".to_string(),
                description: "Websites listed here have Ladybird’s content blocker turned off.".to_string(),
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
        let privacy_prefs_card = settings_card(vec![
            SettingsCheckboxRow::new(
                "Tell websites not to sell or share my data",
                settings.global_privacy_control,
                move |enabled| {
                    gpc_core.invoke_or_log(Command::PrivacySetGlobalPrivacyControl { enabled });
                },
            )
            .description(
                "Sends the Global Privacy Control (Sec-GPC: 1) header and navigator.globalPrivacyControl signal.",
            )
            .into_element(),
            info_note(
                &theme,
                "We no longer support the “Do Not Track” feature.",
                ThemeRole::TextMuted,
            ),
        ]);

        // -------------------------------------------------------------------------------------------------------------
        // 3. Cookies and Site Data
        // -------------------------------------------------------------------------------------------------------------
        let disk_usage_el: Element = if privacy.estimating_total {
            rect()
                .width(Size::flex(1.0))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(Spinner::new(14.0, theme.color(ThemeRole::TextMuted)))
                .child(
                    label()
                        .text("Calculating site data and cache size…")
                        .font_size(12.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else if let Some(sizes) = privacy.total_sizes {
            let total = format_data_size(sizes.total_disk_bytes());
            let site = format_data_size(sizes.total_site_data_size);
            let cache = format_data_size(sizes.total_cache_size);
            rect()
                .width(Size::flex(1.0))
                .spacing(2.0)
                .child(
                    label()
                        .text(format!(
                            "Your stored cookies, site data, and cache are currently using {total} of disk space."
                        ))
                        .font_size(13.0)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(
                    label()
                        .text(format!(
                            "{site} in cookies and site data · {cache} in cached web content"
                        ))
                        .font_size(11.5)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .into_element()
        } else {
            label()
                .width(Size::flex(1.0))
                .text("Stored cookies, site data, and cache usage will appear once the browser engine responds.")
                .font_size(12.5)
                .color(theme.color(ThemeRole::TextMuted))
                .into_element()
        };

        let cookies_card = settings_card(vec![
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(14.0)
                .child(disk_usage_el)
                .child(
                    SettingsButton::new("Clear Data…", move |_| {
                        clear_site_data_core.invoke_or_log(Command::ClearDataDialogOpen {
                            mode: ClearDataDialogMode::ClearSiteData,
                            from_settings: true,
                        });
                    })
                    .icon("delete"),
                )
                .into_element(),
            SettingsCheckboxRow::new(
                "Delete cookies and site data when Zendia is closed",
                settings.delete_cookies_on_close,
                move |checked| set_bool(&delete_cookies_core, "privacy.delete_cookies_on_close", checked),
            )
            .description(
                "Removes cookies and site storage on graceful exit (retried on next launch if interrupted). Sites \
                 marked Allow in Exceptions are preserved.",
            )
            .into_element(),
            section_divider(&palette),
            CookieExceptionsBlock {
                exceptions: settings.cookie_exceptions.clone(),
                key: DiffKey::from(&"privacy-cookie-exceptions"),
            }
            .into_element(),
        ]);

        // -------------------------------------------------------------------------------------------------------------
        // 4. History
        // -------------------------------------------------------------------------------------------------------------
        let history_options: Vec<(String, String)> = HistoryMode::ALL
            .iter()
            .map(|m| (m.as_str().to_string(), m.label().to_string()))
            .collect();

        let mut history_children: Vec<Element> = vec![
            SettingsDropdownRow::new(
                "Zendia will",
                settings.history_mode.as_str(),
                history_options,
                move |val| {
                    history_mode_core.invoke_or_log(Command::SettingsSet {
                        key: "privacy.history_mode".to_string(),
                        value: val,
                    });
                },
            )
            .description(settings.history_mode.description())
            .into_element(),
        ];

        match settings.history_mode {
            HistoryMode::Remember => {}
            HistoryMode::NeverRemember => {
                history_children.push(info_note(
                    &theme,
                    "Zendia will not save browsing history, download history, or search and form history.",
                    ThemeRole::TextMuted,
                ));
            }
            HistoryMode::Custom => {
                history_children.push(
                    SettingsCheckboxRow::new(
                        "Remember browsing and download history",
                        settings.remember_browsing_history,
                        move |checked| set_bool(&remember_hist_core, "privacy.remember_browsing_history", checked),
                    )
                    .indent(true)
                    .into_element(),
                );
                history_children.push(
                    SettingsCheckboxRow::new(
                        "Remember search and form history",
                        settings.form_history,
                        move |checked| set_bool(&remember_form_core, "autofill.form_history", checked),
                    )
                    .indent(true)
                    .into_element(),
                );
                let clear_on_close = settings.clear_history_on_close;
                history_children.push(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .main_align(Alignment::SpaceBetween)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            rect().width(Size::flex(1.0)).child(
                                SettingsCheckboxRow::new(
                                    "Clear history when Zendia closes",
                                    clear_on_close,
                                    move |checked| {
                                        set_bool(&clear_on_close_core, "privacy.clear_history_on_close", checked);
                                    },
                                )
                                .indent(true),
                            ),
                        )
                        .child(
                            SettingsButton::new("Settings…", move |_| {
                                shutdown_settings_core.invoke_or_log(Command::ClearDataDialogOpen {
                                    mode: ClearDataDialogMode::ClearOnShutdown,
                                    from_settings: true,
                                });
                            })
                            .disabled(!clear_on_close),
                        )
                        .into_element(),
                );
            }
        }

        history_children.push(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text("Remove recent visits, cookies, cache, saved form entries, or site settings.")
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::TextMuted)),
                )
                .child(
                    SettingsButton::new("Clear History…", move |_| {
                        clear_history_core.invoke_or_log(Command::ClearDataDialogOpen {
                            mode: ClearDataDialogMode::ClearHistory,
                            from_settings: true,
                        });
                    })
                    .icon("history"),
                )
                .into_element(),
        );

        let history_card = settings_card(history_children);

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
                block_new_label: Some("Block new requests asking to access your location".to_string()),
                block_new_checked: defaults.block_new_location,
                rows: rows_for(SitePermissionKind::Location),
                key: DiffKey::from(&"perm-sec-location"),
            }
            .into_element(),
            section_divider(&palette),
            PermissionCategorySection {
                kind: SitePermissionKind::Camera,
                title: "Camera".to_string(),
                icon: "camera".to_string(),
                block_new_label: Some("Block new requests asking to access your camera".to_string()),
                block_new_checked: defaults.block_new_camera,
                rows: rows_for(SitePermissionKind::Camera),
                key: DiffKey::from(&"perm-sec-camera"),
            }
            .into_element(),
            section_divider(&palette),
            PermissionCategorySection {
                kind: SitePermissionKind::Microphone,
                title: "Microphone".to_string(),
                icon: "microphone".to_string(),
                block_new_label: Some("Block new requests asking to access your microphone".to_string()),
                block_new_checked: defaults.block_new_microphone,
                rows: rows_for(SitePermissionKind::Microphone),
                key: DiffKey::from(&"perm-sec-microphone"),
            }
            .into_element(),
            section_divider(&palette),
            PermissionCategorySection {
                kind: SitePermissionKind::Notifications,
                title: "Notifications".to_string(),
                icon: "notifications".to_string(),
                block_new_label: Some("Block new requests asking to allow notifications".to_string()),
                block_new_checked: defaults.block_new_notifications,
                rows: rows_for(SitePermissionKind::Notifications),
                key: DiffKey::from(&"perm-sec-notifications"),
            }
            .into_element(),
            section_divider(&palette),
            PermissionCategorySection {
                kind: SitePermissionKind::Autoplay,
                title: "Autoplay".to_string(),
                icon: "autoplay".to_string(),
                block_new_label: Some("Block audio autoplay on new websites by default".to_string()),
                block_new_checked: defaults.block_new_autoplay,
                rows: rows_for(SitePermissionKind::Autoplay),
                key: DiffKey::from(&"perm-sec-autoplay"),
            }
            .into_element(),
            section_divider(&palette),
            SettingsCheckboxRow::new(
                "Block pop-ups and third-party redirects",
                settings.block_popups,
                move |checked| set_bool(&popups_core, "privacy.block_popups", checked),
            )
            .description("Blocks unsolicited pop-up windows unless a site is explicitly allowed below.")
            .into_element(),
            PermissionCategorySection {
                kind: SitePermissionKind::Popups,
                title: "Pop-up Exceptions".to_string(),
                icon: "popups".to_string(),
                block_new_label: None,
                block_new_checked: false,
                rows: rows_for(SitePermissionKind::Popups),
                key: DiffKey::from(&"perm-sec-popups"),
            }
            .into_element(),
        ];

        if !other_perm_rows.is_empty() {
            perm_children.push(section_divider(&palette));
            perm_children.push(
                OtherPermissionsSection {
                    rows: other_perm_rows,
                    key: DiffKey::from(&"perm-sec-other"),
                }
                .into_element(),
            );
        }

        let permissions_card = settings_card(perm_children);

        // -------------------------------------------------------------------------------------------------------------
        // 6. HTTPS-Only Mode
        // -------------------------------------------------------------------------------------------------------------
        let https_radio_rows: Vec<Element> = HttpsOnlyMode::ALL
            .iter()
            .copied()
            .map(|mode| {
                let c = core.clone();
                let desc = match mode {
                    HttpsOnlyMode::AllWindows => {
                        Some("Upgrades browser-initiated HTTP navigations to HTTPS in both normal and private windows.")
                    }
                    HttpsOnlyMode::PrivateOnly => {
                        Some("Upgrades browser-initiated HTTP navigations to HTTPS in private windows only.")
                    }
                    HttpsOnlyMode::Off => Some("Leaves plain HTTP URLs unchanged unless a website redirects itself."),
                };
                RadioOptionRow {
                    title: mode.label().to_string(),
                    description: desc.map(str::to_string),
                    selected: settings.https_only_mode == mode,
                    on_select: EventHandler::new(move |_| {
                        c.invoke_or_log(Command::PrivacySetHttpsOnly { mode });
                    }),
                    key: DiffKey::from(&format!("https-mode-{}", mode.as_str())),
                }
                .into_element()
            })
            .collect();

        let https_add_core = core.clone();
        let https_rem_core = core.clone();
        let mut https_children = https_radio_rows;
        https_children.push(info_note(
            &theme,
            "Applies to browser-initiated top-level HTTP navigations (address bar, bookmarks, history, new tabs); \
             localhost and 127.0.0.1 are bypassed automatically. In-page subresource upgrades and HTTP fallback \
             interstitials require engine support.",
            ThemeRole::TextMuted,
        ));
        https_children.push(section_divider(&palette));
        https_children.push(
            SimpleExceptionsBlock {
                title: "HTTPS-Only Mode Exceptions".to_string(),
                description: "Websites added here will not be automatically upgraded from HTTP to HTTPS.".to_string(),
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
        );
        let https_card = settings_card(https_children);

        // -------------------------------------------------------------------------------------------------------------
        // 7. DNS over HTTPS (mapped onto Ladybird's DNS-over-TLS / UDP dnsSettings)
        // -------------------------------------------------------------------------------------------------------------
        let (doh_status_label, doh_tone) = if privacy.dns.forcibly_enabled {
            ("Active (Forced by Engine)", UiTone::Warning)
        } else if privacy.dns.custom && settings.doh_mode.uses_provider_picker() {
            ("Active", UiTone::Success)
        } else if settings.doh_mode == DohMode::Off {
            ("Off", UiTone::Neutral)
        } else {
            ("Using System DNS", UiTone::Neutral)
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

        let mut doh_children: Vec<Element> = vec![
            rect()
                .width(Size::fill())
                .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.04).to_color())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .child(
                            rect()
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::center())
                                .spacing(8.0)
                                .child(
                                    label()
                                        .text("Status:")
                                        .font_size(12.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .child(Pill::new(doh_status_label).tone(doh_tone)),
                        )
                        .child(
                            label()
                                .text(format!("Provider: {active_provider_summary}"))
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                )
                .into_element(),
        ];

        if privacy.dns.forcibly_enabled {
            doh_children.push(info_note(
                &theme,
                "DNS settings are forcibly enabled by engine launch flags.",
                ThemeRole::Warning,
            ));
        }
        if let Some(proxy_server) = privacy.dns.proxy_server.as_ref() {
            doh_children.push(info_note(
                &theme,
                &format!("A proxy ({proxy_server}) is active; DNS queries may be resolved by the proxy."),
                ThemeRole::Warning,
            ));
        }

        doh_children.push(info_note(
            &theme,
            "Engine transport note: Ladybird currently supports custom DNS-over-TLS (DoT, port 853) and UDP rather \
             than RFC 8484 DNS-over-HTTPS. Increased and Max Protection connect to your selected provider over \
             encrypted DNS-over-TLS.",
            ThemeRole::TextMuted,
        ));

        for mode in DohMode::ALL {
            let c = core.clone();
            doh_children.push(
                RadioOptionRow {
                    title: mode.label().to_string(),
                    description: Some(mode.description().to_string()),
                    selected: settings.doh_mode == *mode,
                    on_select: EventHandler::new(move |_| {
                        c.invoke_or_log(Command::PrivacySetDoh {
                            mode: Some(*mode),
                            provider: None,
                            custom_uri: None,
                            custom_type: None,
                            dnssec: None,
                        });
                    }),
                    key: DiffKey::from(&format!("doh-mode-{}", mode.as_str())),
                }
                .into_element(),
            );
        }

        if settings.doh_mode.uses_provider_picker() {
            let provider_options: Vec<(String, String)> = DohProvider::ALL
                .iter()
                .map(|p| (p.as_str().to_string(), p.label().to_string()))
                .collect();
            doh_children.push(section_divider(&palette));
            doh_children.push(
                SettingsDropdownRow::new(
                    "Choose provider",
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
                SettingsCheckboxRow::new("Enable DNSSEC validation", settings.doh_dnssec, move |checked| {
                    doh_dnssec_core.invoke_or_log(Command::PrivacySetDoh {
                        mode: None,
                        provider: None,
                        custom_uri: None,
                        custom_type: None,
                        dnssec: Some(checked),
                    });
                })
                .description("Request DNSSEC validation from your custom resolver when supported.")
                .into_element(),
            );
        }

        let doh_exc_add_core = core.clone();
        let doh_exc_rem_core = core.clone();
        doh_children.push(section_divider(&palette));
        doh_children.push(
            SimpleExceptionsBlock {
                title: "DNS Protection Exceptions".to_string(),
                description: "Saved domain exceptions (per-domain DNS bypass requires engine support).".to_string(),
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

        // -------------------------------------------------------------------------------------------------------------
        // 8. Certificates
        // -------------------------------------------------------------------------------------------------------------
        let certs_card = settings_card(vec![
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(14.0)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .child(
                            label()
                                .text("Trusted System Certificate Authorities")
                                .font_size(13.0)
                                .font_weight(FontWeight::MEDIUM)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .child(
                            label()
                                .text(
                                    "Inspect root Certificate Authorities from your OS trust store. Custom certificate \
                                     import and security devices require engine support.",
                                )
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted)),
                        ),
                )
                .child(
                    SettingsButton::new("View Certificates…", move |_| {
                        certs_core.invoke_or_log(Command::PrivacyCertificatesOpen);
                    })
                    .icon("lock"),
                )
                .into_element(),
        ]);

        // -------------------------------------------------------------------------------------------------------------
        // Assemble Privacy & Security page
        // -------------------------------------------------------------------------------------------------------------
        settings_group_section(vec![
            section_heading_with_action(
                "Privacy & Security",
                Some(
                    "Manage tracking protection, website privacy preferences, cookies and site data, history, \
                     permissions, HTTPS-Only Mode, DNS over HTTPS, and certificates.",
                ),
                Some(
                    SettingsButton::new("Reset defaults", move |_| {
                        reset_core.invoke_or_log(Command::SettingsResetGroup {
                            group: SettingsGroupId::Privacy,
                        });
                    })
                    .into_element(),
                ),
            ),
            subsection_heading(
                "Enhanced Tracking Protection",
                Some(
                    "Trackers follow you around online to collect information about your browsing habits and \
                     interests. Zendia protects you with both Ladybird’s built-in content blocker and Zendia Shield.",
                ),
            ),
            tracking_card,
            subsection_heading(
                "Website Privacy Preferences",
                Some("Control privacy signals sent to websites you visit."),
            ),
            privacy_prefs_card,
            subsection_heading(
                "Cookies and Site Data",
                Some("Your stored cookies, site data, and cache."),
            ),
            cookies_card,
            subsection_heading(
                "History",
                Some("Choose what Zendia remembers as you browse and what to clear automatically."),
            ),
            history_card,
            subsection_heading(
                "Permissions",
                Some(
                    "Manage per-site access and global defaults for location, camera, microphone, notifications, \
                     autoplay, and pop-ups.",
                ),
            ),
            permissions_card,
            subsection_heading(
                "HTTPS-Only Mode",
                Some("Upgrade browser-initiated HTTP connections to encrypted HTTPS."),
            ),
            https_card,
            subsection_heading(
                "DNS over HTTPS",
                Some("Protect your DNS lookups with encrypted DNS transport."),
            ),
            doh_card,
            subsection_heading(
                "Certificates",
                Some("View trusted system root certificates used to verify encrypted connections."),
            ),
            certs_card,
        ])
    }
}

// =====================================================================================================================
// Helper views & stateful sub-components (each hook lives in its own Component with a stable DiffKey)
// =====================================================================================================================

fn section_divider(palette: &SettingsPalette) -> Element {
    rect()
        .width(Size::fill())
        .height(Size::px(1.0))
        .background(palette.divider)
        .into_element()
}

fn info_note(theme: &crate::ui::theme::ResolvedTheme, text: &str, icon_role: ThemeRole) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
        .corner_radius(CornerRadius::new_all(7.0))
        .background(theme.rgba(icon_role).with_alpha(0.08).to_color())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::start())
        .spacing(8.0)
        .child(
            rect()
                .padding(Gaps::new(2.0, 0.0, 0.0, 0.0))
                .child(Icon::new("info").size(IconSize::Regular).role(icon_role)),
        )
        .child(
            label()
                .width(Size::flex(1.0))
                .text(text.to_string())
                .font_size(11.5)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .into_element()
}

/// Interactive radio option row for HTTPS-Only Mode and DNS over HTTPS protection levels.
#[derive(Clone, PartialEq)]
struct RadioOptionRow {
    title: String,
    description: Option<String>,
    selected: bool,
    on_select: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for RadioOptionRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for RadioOptionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let on_select = self.on_select.clone();

        let rest_bg = if self.selected {
            theme.rgba(ThemeRole::Accent).with_alpha(0.08).to_color()
        } else {
            Color::TRANSPARENT
        };
        let bg = feedback.background(rest_bg, palette.row_hover_bg, palette.row_hover_bg);

        let outer_border = if self.selected {
            theme.color(ThemeRole::Accent)
        } else {
            theme.rgba(ThemeRole::Text).with_alpha(0.32).to_color()
        };

        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Fixed(8.0), Gaps::new(8.0, 10.0, 8.0, 10.0)))
                .a11y_role(AccessibilityRole::RadioButton)
                .a11y_alt(self.title.clone())
                .width(Size::fill())
                .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(if self.selected {
                            theme.rgba(ThemeRole::Accent).with_alpha(0.34).to_color()
                        } else {
                            Color::TRANSPARENT
                        }),
                )
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::start())
                .spacing(10.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_select.call(());
                })
                .child(
                    rect().padding(Gaps::new(2.0, 0.0, 0.0, 0.0)).child(
                        rect()
                            .width(Size::px(16.0))
                            .height(Size::px(16.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .border(
                                Border::new()
                                    .width(if self.selected { 2.0 } else { 1.5 })
                                    .alignment(BorderAlignment::Inner)
                                    .fill(outer_border),
                            )
                            .center()
                            .maybe_child(self.selected.then(|| {
                                rect()
                                    .width(Size::px(8.0))
                                    .height(Size::px(8.0))
                                    .corner_radius(CornerRadius::new_all(999.0))
                                    .background(theme.color(ThemeRole::Accent))
                            })),
                    ),
                )
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .child(
                            label()
                                .text(self.title.clone())
                                .font_size(13.0)
                                .font_weight(if self.selected {
                                    FontWeight::SEMI_BOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child(self.description.as_ref().map(|d| {
                            label()
                                .text(d.clone())
                                .font_size(11.5)
                                .color(theme.color(ThemeRole::TextMuted))
                        })),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Collapsible inline host-list editor for Content Blocker, HTTPS-Only, and DoH exceptions.
#[derive(Clone, PartialEq)]
struct SimpleExceptionsBlock {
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
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut expanded = use_state(|| false);
        let mut draft = use_state(String::new);

        let is_expanded = *expanded.read();
        let count = self.hosts.len();
        let badge_text = if count == 1 {
            "1 site".to_string()
        } else {
            format!("{count} sites")
        };

        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let on_add_btn = self.on_add.clone();
        let on_add_submit = self.on_add.clone();

        let host_rows: Vec<Element> = self
            .hosts
            .iter()
            .map(|host| {
                let h = host.clone();
                let on_rem = self.on_remove.clone();
                rect()
                    .key(format!("exc-{host}"))
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                    .corner_radius(CornerRadius::new_all(7.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.04).to_color())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(host.clone())
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(SettingsButton::new("Remove", move |_| on_rem.call(h.clone())).danger(true))
                    .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(
                                        label()
                                            .text(self.title.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .child(Pill::new(badge_text).tone(if count > 0 {
                                        UiTone::Accent
                                    } else {
                                        UiTone::Neutral
                                    })),
                            )
                            .child(
                                label()
                                    .text(self.description.clone())
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    )
                    .child(SettingsButton::new(
                        if is_expanded { "Hide" } else { "Manage Exceptions…" },
                        move |_| {
                            let next = !*expanded.peek();
                            expanded.set(next);
                        },
                    )),
            )
            .maybe_child(is_expanded.then(|| {
                let clear_handler = self.on_clear_all.clone();
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                    .spacing(8.0)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.03).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(palette.card_border),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                TextField::new(draft)
                                    .placeholder(self.placeholder.clone())
                                    .width(Size::flex(1.0))
                                    .background(well)
                                    .focus_background(well)
                                    .border(palette.input_border, 1.0)
                                    .focus_border(theme.color(ThemeRole::Accent), 1.5)
                                    .corner_radius(CornerRadius::new_all(7.0))
                                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                                    .on_submit(move |val: String| {
                                        let trimmed = val.trim().to_string();
                                        if !trimmed.is_empty() {
                                            on_add_submit.call(trimmed);
                                            draft.set(String::new());
                                        }
                                    }),
                            )
                            .child(SettingsButton::new("Add", move |_| {
                                let trimmed = draft.peek().trim().to_string();
                                if !trimmed.is_empty() {
                                    on_add_btn.call(trimmed);
                                    draft.set(String::new());
                                }
                            }))
                            .maybe_child(
                                clear_handler
                                    .filter(|_| count > 0)
                                    .map(|h| SettingsButton::new("Remove All", move |_| h.call(())).danger(true)),
                            ),
                    )
                    .child(if host_rows.is_empty() {
                        label()
                            .text(self.empty_text.clone())
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted))
                            .into_element()
                    } else {
                        rect()
                            .width(Size::fill())
                            .spacing(6.0)
                            .children(host_rows)
                            .into_element()
                    })
            }))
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
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut expanded = use_state(|| false);
        let mut draft = use_state(String::new);

        let is_expanded = *expanded.read();
        let count = self.exceptions.len();
        let badge = if count == 1 {
            "1 site".to_string()
        } else {
            format!("{count} sites")
        };

        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let allow_core = core.clone();
        let block_core = core.clone();
        let clear_core = core.clone();

        let rows: Vec<Element> = self
            .exceptions
            .iter()
            .map(|exc| {
                let host = exc.host.clone();
                let rem_core = core.clone();
                let tone = match exc.policy {
                    CookieExceptionPolicy::Allow => UiTone::Success,
                    CookieExceptionPolicy::Block => UiTone::Danger,
                };
                rect()
                    .key(format!("cookie-exc-{}", exc.host))
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                    .corner_radius(CornerRadius::new_all(7.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.04).to_color())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(exc.host.clone())
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(Pill::new(exc.policy.label()).tone(tone))
                    .child(
                        SettingsButton::new("Remove", move |_| {
                            rem_core.invoke_or_log(Command::PrivacyCookieExceptionRemove { host: host.clone() });
                        })
                        .danger(true),
                    )
                    .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(
                                        label()
                                            .text("Cookie & Site Data Exceptions")
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .child(Pill::new(badge).tone(if count > 0 {
                                        UiTone::Accent
                                    } else {
                                        UiTone::Neutral
                                    })),
                            )
                            .child(
                                label()
                                    .text("Specify websites whose cookies are always kept on exit or blocked.")
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            ),
                    )
                    .child(SettingsButton::new(
                        if is_expanded { "Hide" } else { "Manage Exceptions…" },
                        move |_| {
                            let next = !*expanded.peek();
                            expanded.set(next);
                        },
                    )),
            )
            .maybe_child(is_expanded.then(|| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                    .spacing(8.0)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.03).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(palette.card_border),
                    )
                    .child(
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                TextField::new(draft)
                                    .placeholder("Address of website (e.g. example.com)")
                                    .width(Size::flex(1.0))
                                    .background(well)
                                    .focus_background(well)
                                    .border(palette.input_border, 1.0)
                                    .focus_border(theme.color(ThemeRole::Accent), 1.5)
                                    .corner_radius(CornerRadius::new_all(7.0))
                                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0)),
                            )
                            .child(SettingsButton::new("Allow", move |_| {
                                let host = draft.peek().trim().to_string();
                                if !host.is_empty() {
                                    allow_core.invoke_or_log(Command::PrivacyCookieExceptionSet {
                                        host,
                                        policy: CookieExceptionPolicy::Allow,
                                    });
                                    draft.set(String::new());
                                }
                            }))
                            .child(SettingsButton::new("Block", move |_| {
                                let host = draft.peek().trim().to_string();
                                if !host.is_empty() {
                                    block_core.invoke_or_log(Command::PrivacyCookieExceptionSet {
                                        host,
                                        policy: CookieExceptionPolicy::Block,
                                    });
                                    draft.set(String::new());
                                }
                            }))
                            .maybe_child((count > 0).then(|| {
                                SettingsButton::new("Remove All", move |_| {
                                    clear_core.invoke_or_log(Command::PrivacyCookieExceptionsClear);
                                })
                                .danger(true)
                            })),
                    )
                    .child(if rows.is_empty() {
                        label()
                            .text("No cookie or site data exceptions saved.")
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted))
                            .into_element()
                    } else {
                        rect().width(Size::fill()).spacing(6.0).children(rows).into_element()
                    })
            }))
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
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut expanded = use_state(|| false);
        let search = use_state(String::new);

        let is_expanded = *expanded.read();
        let count = self.rows.len();
        let summary = if count == 0 {
            if self.block_new_checked {
                "Blocking new requests".to_string()
            } else {
                "No saved sites".to_string()
            }
        } else if count == 1 {
            "1 site".to_string()
        } else {
            format!("{count} sites")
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
        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();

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
                rect()
                    .key(format!("perm-row-{}-{}", row.kind.as_str(), row.origin))
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                    .corner_radius(CornerRadius::new_all(7.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.04).to_color())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(row.host)
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(Pill::new(pill_label).tone(pill_tone))
                    .child(SettingsButton::new(
                        if is_allow { "Block" } else { "Allow" },
                        move |_| {
                            c_toggle.invoke_or_log(Command::SitePermissionSet {
                                origin: Some(origin_t.clone()),
                                permission: kind,
                                state: next_state,
                            });
                        },
                    ))
                    .child(
                        SettingsButton::new("Remove", move |_| {
                            c_remove.invoke_or_log(Command::SitePermissionSet {
                                origin: Some(origin_r.clone()),
                                permission: kind,
                                state: PermissionState::Prompt,
                            });
                        })
                        .danger(true),
                    )
                    .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(
                                Icon::new(self.icon.clone())
                                    .size(IconSize::Regular)
                                    .role(ThemeRole::Accent),
                            )
                            .child(
                                label()
                                    .text(self.title.clone())
                                    .font_size(13.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(Pill::new(summary).tone(if count > 0 || self.block_new_checked {
                                UiTone::Accent
                            } else {
                                UiTone::Neutral
                            })),
                    )
                    .child(SettingsButton::new(
                        if is_expanded { "Hide" } else { "Settings…" },
                        move |_| {
                            let next = !*expanded.peek();
                            expanded.set(next);
                        },
                    )),
            )
            .maybe_child(is_expanded.then(|| {
                let mut inner: Vec<Element> = Vec::new();
                if let Some(lbl) = &self.block_new_label {
                    inner.push(
                        SettingsCheckboxRow::new(lbl.clone(), self.block_new_checked, move |block_new| {
                            policy_core.invoke_or_log(Command::SitePermissionPolicySet {
                                permission: kind,
                                block_new,
                            });
                        })
                        .into_element(),
                    );
                }
                inner.push(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .child(
                            TextField::new(search)
                                .placeholder("Search Website")
                                .width(Size::flex(1.0))
                                .background(well)
                                .focus_background(well)
                                .border(palette.input_border, 1.0)
                                .focus_border(theme.color(ThemeRole::Accent), 1.5)
                                .corner_radius(CornerRadius::new_all(7.0))
                                .padding(Gaps::new(5.0, 10.0, 5.0, 10.0)),
                        )
                        .maybe_child((count > 0).then(|| {
                            SettingsButton::new("Remove All Websites", move |_| {
                                clear_core.invoke_or_log(Command::SitePermissionClearAll { permission: kind });
                            })
                            .danger(true)
                        }))
                        .into_element(),
                );
                if site_rows.is_empty() {
                    inner.push(
                        label()
                            .text(if count == 0 {
                                "No websites have saved decisions for this permission yet."
                            } else {
                                "No websites match your search."
                            })
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted))
                            .into_element(),
                    );
                } else {
                    inner.push(
                        rect()
                            .width(Size::fill())
                            .spacing(6.0)
                            .children(site_rows)
                            .into_element(),
                    );
                }
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                    .spacing(8.0)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.03).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(palette.card_border),
                    )
                    .children(inner)
            }))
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
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut expanded = use_state(|| false);
        let is_expanded = *expanded.read();
        let count = self.rows.len();

        let rows: Vec<Element> = self
            .rows
            .iter()
            .map(|row| {
                let c_rem = core.clone();
                let origin = row.origin.clone();
                let kind = row.kind;
                let tone = if row.state == PermissionState::Allow {
                    UiTone::Success
                } else {
                    UiTone::Danger
                };
                rect()
                    .key(format!("other-perm-{}-{}", kind.as_str(), row.origin))
                    .width(Size::fill())
                    .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                    .corner_radius(CornerRadius::new_all(7.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.04).to_color())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(format!("{} · {}", row.host, kind.label()))
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .child(
                        Pill::new(if row.state == PermissionState::Allow {
                            "Allow"
                        } else {
                            "Block"
                        })
                        .tone(tone),
                    )
                    .child(
                        SettingsButton::new("Remove", move |_| {
                            c_rem.invoke_or_log(Command::SitePermissionSet {
                                origin: Some(origin.clone()),
                                permission: kind,
                                state: PermissionState::Prompt,
                            });
                        })
                        .danger(true),
                    )
                    .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(8.0)
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .main_align(Alignment::SpaceBetween)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(Icon::new("permissions").size(IconSize::Regular).role(ThemeRole::Accent))
                            .child(
                                label()
                                    .text("Additional Site Permissions")
                                    .font_size(13.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(Pill::new(format!("{count} saved")).tone(UiTone::Accent)),
                    )
                    .child(SettingsButton::new(
                        if is_expanded { "Hide" } else { "Manage…" },
                        move |_| {
                            let next = !*expanded.peek();
                            expanded.set(next);
                        },
                    )),
            )
            .maybe_child(is_expanded.then(|| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                    .spacing(6.0)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(theme.rgba(ThemeRole::Text).with_alpha(0.03).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(palette.card_border),
                    )
                    .children(rows)
            }))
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
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let mut draft = use_state(|| self.initial_uri.clone());
        let mut last_synced = use_state(|| self.initial_uri.clone());

        if *last_synced.peek() != self.initial_uri {
            last_synced.set(self.initial_uri.clone());
            draft.set_if_modified(self.initial_uri.clone());
        }

        let well = theme.rgba(ThemeRole::Text).with_alpha(0.07).to_color();
        let apply_core = core.clone();
        let submit_core = core.clone();
        let tls_core = core.clone();
        let udp_core = core.clone();

        rect()
            .width(Size::fill())
            .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
            .spacing(8.0)
            .corner_radius(CornerRadius::new_all(8.0))
            .background(theme.rgba(ThemeRole::Text).with_alpha(0.03).to_color())
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(if self.error.is_some() {
                        theme.color(ThemeRole::Danger)
                    } else {
                        palette.card_border
                    }),
            )
            .child(
                label()
                    .text("Custom DNS server (hostname or host:port)")
                    .font_size(12.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::Text)),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        TextField::new(draft)
                            .placeholder("e.g. dns.quad9.net or 1.1.1.1:853")
                            .width(Size::flex(1.0))
                            .background(well)
                            .focus_background(well)
                            .border(
                                if self.error.is_some() {
                                    theme.color(ThemeRole::Danger)
                                } else {
                                    palette.input_border
                                },
                                1.0,
                            )
                            .focus_border(theme.color(ThemeRole::Accent), 1.5)
                            .corner_radius(CornerRadius::new_all(7.0))
                            .padding(Gaps::new(6.0, 10.0, 6.0, 10.0))
                            .on_submit(move |val: String| {
                                submit_core.invoke_or_log(Command::PrivacySetDoh {
                                    mode: None,
                                    provider: Some(DohProvider::Custom),
                                    custom_uri: Some(val),
                                    custom_type: None,
                                    dnssec: None,
                                });
                            }),
                    )
                    .child(
                        SettingsButton::new("Apply", move |_| {
                            apply_core.invoke_or_log(Command::PrivacySetDoh {
                                mode: None,
                                provider: Some(DohProvider::Custom),
                                custom_uri: Some(draft.peek().clone()),
                                custom_type: None,
                                dnssec: None,
                            });
                        })
                        .primary(true),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(8.0)
                    .child(
                        label()
                            .text("Transport:")
                            .font_size(12.0)
                            .color(theme.color(ThemeRole::TextMuted)),
                    )
                    .child(
                        SettingsButton::new("DNS over TLS (853)", move |_| {
                            tls_core.invoke_or_log(Command::PrivacySetDoh {
                                mode: None,
                                provider: Some(DohProvider::Custom),
                                custom_uri: Some(draft.peek().clone()),
                                custom_type: Some(EngineDnsType::Tls),
                                dnssec: None,
                            });
                        })
                        .primary(self.dns_type == EngineDnsType::Tls),
                    )
                    .child(
                        SettingsButton::new("UDP (53)", move |_| {
                            udp_core.invoke_or_log(Command::PrivacySetDoh {
                                mode: None,
                                provider: Some(DohProvider::Custom),
                                custom_uri: Some(draft.peek().clone()),
                                custom_type: Some(EngineDnsType::Udp),
                                dnssec: None,
                            });
                        })
                        .primary(self.dns_type == EngineDnsType::Udp),
                    ),
            )
            .maybe_child(self.error.as_ref().map(|err| {
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(Icon::new("warning").size(IconSize::Regular).role(ThemeRole::Danger))
                    .child(
                        label()
                            .text(err.clone())
                            .font_size(12.0)
                            .font_weight(FontWeight::MEDIUM)
                            .color(theme.color(ThemeRole::Danger)),
                    )
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
