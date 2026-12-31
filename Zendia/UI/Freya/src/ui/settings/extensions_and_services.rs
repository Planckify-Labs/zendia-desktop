/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! WebExtensions, the Widevine module, and Background Service health settings group.

use crate::ui::core_view::use_core;
use crate::ui::downloads::fields::WellField;
use crate::ui::kit::tile::{Plate, detail_color, plate_color, well_color};
use crate::ui::kit::{ControlTile, Icon, IconSize, KitSwitch, Spinner};
use crate::ui::onboarding::logos::brand_logo_element;
use crate::ui::settings::controls::{
    ServiceStatusBanner, SettingsButton, SettingsDropdownRow, SettingsToggleRow, action_row, field_line,
    section_heading, settings_card, settings_group_section, subsection_heading,
};
use crate::ui::settings::tiles::{state_tag, tile_row};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::drm::{self, WidevineActivation, WidevineInstallStatus};
use zendia_browser_core::model::{ServiceId, ServiceStatus};
use zendia_browser_core::modules::{
    ExtensionId, ExtensionInfo, MANAGED_SERVICES, service_description, service_down_summary, service_label,
    service_status_in, service_status_label,
};
use zendia_module_api::ui::UiTone;

/// The module that plays protected video and audio (Firefox and the old Zendia show it under about:addons, Plugins).
#[derive(Clone, PartialEq)]
pub struct WidevineSection;

impl Component for WidevineSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (drm_enabled, widevine) = {
            let model = core.model().read();
            (model.settings.drm_enabled, model.drm.widevine.clone())
        };

        let is_busy = matches!(
            widevine.status,
            WidevineInstallStatus::Checking | WidevineInstallStatus::Downloading
        );
        let allowed = drm_enabled && widevine.activation != WidevineActivation::NeverActivate;
        let (state, tone) = match &widevine.status {
            _ if !widevine.compiled_in => ("Unavailable", UiTone::Neutral),
            _ if !allowed => ("Off", UiTone::Neutral),
            WidevineInstallStatus::Installed => ("Ready", UiTone::Success),
            WidevineInstallStatus::Checking => ("Checking\u{2026}", UiTone::Warning),
            WidevineInstallStatus::Downloading => ("Installing\u{2026}", UiTone::Warning),
            WidevineInstallStatus::NotInstalled => ("Installs when needed", UiTone::Neutral),
            WidevineInstallStatus::Error(_) => ("Failed", UiTone::Danger),
        };
        let version = match &widevine.installed_version {
            Some(version) => format!(
                "Version {version}, updated {}.",
                drm::format_last_updated(widevine.last_updated_epoch_secs)
            ),
            None => "Not on this computer yet.".to_string(),
        };

        let core_activation = core.clone();
        let core_auto_update = core.clone();
        let core_check = core.clone();
        let activations = [WidevineActivation::AlwaysActivate, WidevineActivation::NeverActivate]
            .map(|activation| (activation.as_str().to_string(), activation.label().to_string()));

        let mut rows: Vec<Element> = vec![
            action_row(
                "drm",
                allowed && widevine.status == WidevineInstallStatus::Installed,
                drm::WIDEVINE_NAME,
                Some(drm::WIDEVINE_DESCRIPTION),
                vec![state_tag(state, tone)],
            ),
            SettingsDropdownRow::new(
                "When a website asks for it",
                widevine.activation.as_str().to_string(),
                activations.to_vec(),
                move |raw: String| {
                    if let Some(activation) = WidevineActivation::parse(&raw) {
                        core_activation.invoke_or_log(Command::DrmSetActivation { activation });
                    }
                },
            )
            .key("widevine-activation")
            .into_element(),
            SettingsToggleRow::new("Update it automatically", widevine.auto_update, move |next: bool| {
                core_auto_update.invoke_or_log(Command::DrmSetAutoUpdate { enabled: next });
            })
            .key("widevine-auto-update")
            .into_element(),
            SettingsLine::new(
                version,
                vec![
                    SettingsButton::new(
                        if is_busy {
                            "Checking for updates\u{2026}"
                        } else {
                            "Check for updates"
                        },
                        move |_| {
                            core_check.invoke_or_log(Command::DrmCheckUpdates);
                        },
                    )
                    .icon("update")
                    .disabled(is_busy || !widevine.compiled_in)
                    .key("widevine-check-updates")
                    .into_element(),
                ],
            )
            .busy(is_busy)
            .into_element(),
        ];
        if let WidevineInstallStatus::Error(message) = &widevine.status {
            rows.push(
                label()
                    .width(Size::fill())
                    .margin(Gaps::new(0.0, 8.0, 4.0, 8.0))
                    .text(format!("Last update error: {message}"))
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Danger))
                    .into_element(),
            );
        }

        settings_group_section(vec![
            subsection_heading(
                "Protected video and audio",
                Some("Films and music that are encrypted play through a module of their own, in a sandbox."),
            ),
            settings_card(rows),
        ])
    }
}

/// A quiet fact at the start of a line, and what can be done about it at the end.
#[derive(Clone, PartialEq)]
struct SettingsLine {
    text: String,
    busy: bool,
    trailing: Vec<Element>,
}

impl SettingsLine {
    fn new(text: impl Into<String>, trailing: Vec<Element>) -> Self {
        Self {
            text: text.into(),
            busy: false,
            trailing,
        }
    }

    fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }
}

impl Component for SettingsLine {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let muted = detail_color(&theme);
        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(10.0)
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(self.text.clone())
                    .font_size(12.0)
                    .color(muted),
            )
            .children(self.trailing.clone())
            .maybe_child(self.busy.then(|| Spinner::new(14.0, muted)))
    }
}

/// The page: uBlock Origin, each extension with its switches, the module for protected media, and the processes behind
/// Zendia's own features.
#[derive(Clone, PartialEq)]
pub struct ExtensionsAndServicesGroup;

impl Component for ExtensionsAndServicesGroup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let mut install_path = use_state(String::new);
        let (extensions, services, shield_enabled) = {
            let model = core.model().read();
            (model.extensions.clone(), model.services.clone(), model.shield_enabled)
        };
        let core_shield = core.clone();

        let ext_status = service_status_in(&services, ServiceId::ExtensionServer);
        let ext_down = !matches!(ext_status, ServiceStatus::Running);
        let core_restart_ext = core.clone();
        let install = move |raw: String| {
            let path = raw.trim().to_string();
            if !path.is_empty() {
                core.invoke_or_log(Command::ExtensionInstallPath { path });
                install_path.set(String::new());
            }
        };
        let mut install_button = install.clone();

        let mut installed: Vec<Element> = vec![subsection_heading("Installed", None)];
        installed.extend(extensions.iter().map(|ext| {
            ExtensionCard {
                extension: ext.clone(),
                service_status: ext_status.clone(),
                key: DiffKey::from(&ext.id.0),
            }
            .into_element()
        }));
        if extensions.is_empty() {
            installed.push(settings_card(vec![action_row(
                "extension",
                false,
                "No extensions yet",
                Some("Get one from the Chrome Web Store or Firefox Add-ons, or load a file below."),
                Vec::new(),
            )]));
        }
        installed.push(settings_card(vec![
            subsection_heading(
                "Load from this computer",
                Some("A .crx, .xpi or .zip package, or an unpacked folder: choose its manifest.json."),
            ),
            rect()
                .width(Size::fill())
                .padding(Gaps::new(0.0, 8.0, 4.0, 8.0))
                .child(field_line(vec![
                    WellField::new(install_path, "Path to the folder or package")
                        .width(Size::flex(1.0))
                        .on_submit(install)
                        .into_element(),
                    SettingsButton::new("Choose…", move |_| choose_package(install_path))
                        .icon("folder")
                        .key("choose-extension-path")
                        .into_element(),
                    SettingsButton::new("Load", move |_| {
                        let path = install_path.peek().clone();
                        install_button(path);
                    })
                    .icon("add")
                    .primary(true)
                    .disabled(ext_down)
                    .key("load-extension-path")
                    .into_element(),
                ]))
                .into_element(),
        ]));

        let service_rows: Vec<Element> = MANAGED_SERVICES
            .iter()
            .map(|service| {
                ServiceRow {
                    service: *service,
                    status: service_status_in(&services, *service),
                    key: DiffKey::from(&service_label(*service)),
                }
                .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .spacing(24.0)
            .child(section_heading(
                "Extensions & Services",
                Some("What extensions may do and where, and the processes behind Zendia's features."),
            ))
            .maybe_child(ext_down.then(|| ServiceStatusBanner {
                service: ServiceId::ExtensionServer,
                status: ext_status.clone(),
                on_restart: EventHandler::new(move |_| {
                    core_restart_ext.invoke_or_log(Command::ServiceRestart {
                        service: ServiceId::ExtensionServer,
                    });
                }),
            }))
            // `shield.set_enabled`, the old Zendia's `zendia.ublock.enabled`: on installs uBlock Origin from
            // addons.mozilla.org, off removes it.
            .child(tile_row(vec![
                ControlTile::switch("filter", "Zendia Shield", shield_enabled)
                    .detail("Blocks ads and trackers with uBlock Origin, from Firefox Add-ons")
                    .on_press(move |()| {
                        core_shield.invoke_or_log(Command::ShieldSetEnabled {
                            enabled: !shield_enabled,
                        });
                    })
                    .into_element(),
            ]))
            .child(settings_group_section(installed))
            .child(WidevineSection)
            .child(settings_group_section(vec![
                subsection_heading(
                    "Background services",
                    Some("Each runs in a sandbox of its own, so one that stops never takes the browser with it."),
                ),
                settings_card(service_rows),
            ]))
    }
}

/// The desktop's file chooser for a package, or for the manifest of an unpacked folder.
fn choose_package(mut path: State<String>) {
    let (send, receive) = async_channel::bounded(1);
    let _ = std::thread::Builder::new()
        .name("zendia-extension-file".to_string())
        .spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Choose an extension")
                .add_filter("Extensions", &["crx", "xpi", "zip", "json"])
                .pick_file();
            let _ = send.send_blocking(picked);
        });
    spawn(async move {
        if let Ok(Some(picked)) = receive.recv().await {
            path.set(picked.to_string_lossy().into_owned());
        }
    });
}

#[derive(Clone, PartialEq)]
struct ExtensionCard {
    extension: ExtensionInfo,
    service_status: ServiceStatus,
    key: DiffKey,
}

impl KeyExt for ExtensionCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ExtensionCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let paused = !matches!(self.service_status, ServiceStatus::Running);
        let sites_state = try_consume_context::<crate::ui::extensions::sites::ExtensionSitesState>();

        let ext = &self.extension;
        let (status_label, status_tone) = if !ext.enabled {
            ("Off", UiTone::Neutral)
        } else if paused {
            ("Paused", UiTone::Warning)
        } else {
            ("On", UiTone::Success)
        };
        let muted = detail_color(&theme);
        let text = theme.color(ThemeRole::Text);

        let invoke = |command: fn(ExtensionId) -> Command| {
            let core = core.clone();
            let id = ext.id.clone();
            move |_: ()| {
                core.invoke_or_log(command(id.clone()));
            }
        };
        let set = |command: fn(ExtensionId, bool) -> Command| {
            let core = core.clone();
            let id = ext.id.clone();
            move |next: bool| {
                core.invoke_or_log(command(id.clone(), next));
            }
        };

        let (api_permissions, site_access) = split_permissions(&ext.permissions);
        let chips = |title: &str, items: Vec<String>| -> Element {
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .child(
                    label()
                        .text(title.to_string())
                        .font_size(11.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(muted),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::wrap())
                        .spacing(6.0)
                        .children(items.into_iter().map(|item| {
                            rect()
                                .padding(Gaps::new(3.0, 9.0, 3.0, 9.0))
                                .margin(Gaps::new(0.0, 0.0, 6.0, 0.0))
                                .corner_radius(CornerRadius::new_all(11.0))
                                .background(well_color(&theme))
                                .child(label().text(item).font_size(11.5).max_lines(1).color(text))
                                .into_element()
                        })),
                )
                .into_element()
        };

        let (source_mark, source_text): (Element, &str) = match ext.store.as_deref() {
            Some("chrome") => (brand_logo_element("chrome", 13.0), "Chrome Web Store"),
            Some("firefox") => (brand_logo_element("firefox", 13.0), "Firefox Add-ons"),
            _ => (
                Icon::new("folder")
                    .size(IconSize::fit(13.0))
                    .role(ThemeRole::TextMuted)
                    .into_element(),
                "Loaded from this computer",
            ),
        };

        let head = rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 8.0, 2.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::px(42.0))
                    .height(Size::px(42.0))
                    .corner_radius(CornerRadius::new_all(21.0))
                    .background(plate_color(&theme, Plate::Open))
                    .opacity(if ext.enabled { 1.0 } else { 0.55 })
                    .center()
                    .child(crate::ui::extensions::ExtensionIconView::new(
                        format!("settings-ext-{}", ext.id.as_str()),
                        ext.icon.clone(),
                        ext.icon_data.clone(),
                        24.0,
                        if paused { ThemeRole::Warning } else { ThemeRole::Text },
                    )),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        rect()
                            .width(Size::fill())
                            .height(Size::px(22.0))
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(8.0)
                            .child(
                                label()
                                    .text(ext.name.clone())
                                    .font_size(14.5)
                                    .font_weight(FontWeight::SEMI_BOLD)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(text),
                            )
                            .child(state_tag(status_label, status_tone)),
                    )
                    .child(
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(6.0)
                            .child(source_mark)
                            .child(
                                label()
                                    .text(format!("{source_text}, version {}", ext.version))
                                    .font_size(12.0)
                                    .color(muted),
                            ),
                    )
                    .maybe_child((!ext.description.trim().is_empty()).then(|| {
                        label()
                            .width(Size::fill())
                            .margin(Gaps::new(3.0, 0.0, 0.0, 0.0))
                            .text(ext.description.clone())
                            .font_size(12.5)
                            .max_lines(2)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(text)
                    }))
                    .maybe_child((!api_permissions.is_empty() || !site_access.is_empty()).then(|| {
                        rect()
                            .width(Size::fill())
                            // The chips' own bottom margin (wrapped rows need it) would add to the card's gap.
                            .margin(Gaps::new(7.0, 0.0, -6.0, 0.0))
                            .spacing(4.0)
                            .maybe_child((!api_permissions.is_empty()).then(|| chips("It may use", api_permissions)))
                            .maybe_child((!site_access.is_empty()).then(|| chips("Asked to run on", site_access)))
                    })),
            )
            .child(rect().height(Size::px(24.0)).main_align(Alignment::center()).child(
                KitSwitch::new(ext.enabled).on_toggle(set(|extension_id, enabled| Command::ExtensionSetEnabled {
                    extension_id,
                    enabled,
                })),
            ))
            .into_element();

        let mut rows = vec![head];
        if ext.uses_websites {
            let id = ext.id.clone();
            rows.push(action_row(
                "globe",
                false,
                "Websites",
                Some(&ext.site_rules.sentence()),
                vec![
                    SettingsButton::new("Choose\u{2026}", move |_| {
                        if let Some(sites) = sites_state {
                            let mut open = sites.0;
                            open.set(Some(id.clone()));
                        }
                    })
                    .key("ext-websites")
                    .into_element(),
                ],
            ));
        }
        rows.push(
            SettingsToggleRow::new(
                "Button in the toolbar",
                ext.pinned_to_toolbar,
                set(|extension_id, pinned| Command::ExtensionSetToolbarPinned { extension_id, pinned }),
            )
            .icon("pin")
            .disabled(!ext.enabled)
            .key("pin-ext-toolbar")
            .into_element(),
        );
        rows.push(
            // Firefox's "Run in Private Windows": without it the extension does not see private windows, their tabs or
            // their requests, and runs nothing in them.
            SettingsToggleRow::new(
                "Run in private windows",
                ext.private_allowed && ext.can_run_in_private,
                set(|extension_id, allowed| Command::ExtensionSetPrivateAllowed { extension_id, allowed }),
            )
            .icon("private-window")
            .description(if ext.can_run_in_private {
                "It can see what you do in private windows"
            } else {
                "This extension does not run in private windows"
            })
            .disabled(!ext.can_run_in_private)
            .key("ext-run-in-private")
            .into_element(),
        );
        rows.push(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(
                    SettingsButton::new(
                        "Press its button",
                        invoke(|extension_id| Command::ExtensionInvokeAction { extension_id }),
                    )
                    .icon("run")
                    .disabled(!ext.enabled || paused)
                    .key("ext-trigger-action"),
                )
                .maybe_child(ext.options_url.is_some().then(|| {
                    SettingsButton::new(
                        "Options",
                        invoke(|extension_id| Command::ExtensionOpenOptions { extension_id }),
                    )
                    .icon("sliders")
                    .disabled(!ext.enabled || paused)
                    .key("ext-open-options")
                }))
                .child(
                    SettingsButton::new(
                        "Reload",
                        invoke(|extension_id| Command::ExtensionReload { extension_id }),
                    )
                    .icon("reload")
                    .disabled(paused)
                    .key("ext-reload"),
                )
                .child(rect().width(Size::flex(1.0)))
                .child(
                    SettingsButton::new(
                        "Remove",
                        invoke(|extension_id| Command::ExtensionRemove { extension_id }),
                    )
                    .icon("delete")
                    .danger(true)
                    .key("ext-remove"),
                )
                .into_element(),
        );
        settings_card(rows)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Splits a manifest's permission list into API permissions and host patterns. Host patterns that cover every site
/// (`<all_urls>`, `*://*/*`) collapse into one "All sites" entry, since several of them mean the same thing.
fn split_permissions(permissions: &[String]) -> (Vec<String>, Vec<String>) {
    let mut api = Vec::new();
    let mut sites = Vec::new();
    let mut all_sites = false;
    for permission in permissions {
        let p = permission.trim();
        if p.is_empty() {
            continue;
        }
        let both_schemes = p == "http://*/*" && permissions.iter().any(|q| q == "https://*/*");
        if p == "<all_urls>" || p == "*://*/*" || both_schemes {
            all_sites = true;
        } else if p.contains("://") {
            if !sites.iter().any(|s: &String| s == p) {
                sites.push(p.to_string());
            }
        } else if !api.iter().any(|s: &String| s == p) {
            api.push(p.to_string());
        }
    }
    if all_sites {
        sites.retain(|s| s != "https://*/*" && s != "http://*/*");
        sites.insert(0, "All sites".to_string());
    }
    (api, sites)
}

#[derive(Clone, PartialEq)]
struct ServiceRow {
    service: ServiceId,
    status: ServiceStatus,
    key: DiffKey,
}

impl KeyExt for ServiceRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ServiceRow {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let service = self.service;
        let is_running = matches!(self.status, ServiceStatus::Running);
        let tone = match self.status {
            ServiceStatus::Running => UiTone::Success,
            ServiceStatus::Starting | ServiceStatus::Restarting => UiTone::Warning,
            ref status if status.is_not_started() => UiTone::Neutral,
            ServiceStatus::Stopped { .. } => UiTone::Danger,
        };
        let detail = match &self.status {
            ServiceStatus::Running => service_description(service).to_string(),
            ServiceStatus::Stopped { reason: Some(reason) } => reason.clone(),
            _ => service_down_summary(service).to_string(),
        };
        let core_cycle = core.clone();

        let mut trailing = vec![
            state_tag(service_status_label(&self.status), tone),
            SettingsButton::new("Cycle state", move |_| {
                core_cycle.invoke_or_log(Command::ServiceCycleState { service });
            })
            .key("cycle-svc")
            .into_element(),
        ];
        if !is_running {
            trailing.push(
                SettingsButton::new("Restart", move |_| {
                    core.invoke_or_log(Command::ServiceRestart { service });
                })
                .icon("reload")
                .primary(true)
                .key("restart-svc")
                .into_element(),
            );
        }
        action_row(
            service_icon(service),
            is_running,
            service_label(service),
            Some(&detail),
            trailing,
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The icon of what a service does.
fn service_icon(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Hub => "system-process",
        ServiceId::InputServer => "keyboard",
        ServiceId::AgentServer => "agent",
        ServiceId::ExtensionServer => "extension",
        ServiceId::SyncServer => "sync",
    }
}

#[cfg(test)]
mod tests {
    use super::split_permissions;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn whole_web_patterns_collapse_into_all_sites() {
        let (api, sites) = split_permissions(&strings(&["tabs", "<all_urls>", "*://*/*", "storage", "tabs"]));
        assert_eq!(api, strings(&["tabs", "storage"]));
        assert_eq!(sites, strings(&["All sites"]));
    }

    #[test]
    fn specific_hosts_stay_listed() {
        let (api, sites) = split_permissions(&strings(&["https://*.youtube.com/*", "storage"]));
        assert_eq!(api, strings(&["storage"]));
        assert_eq!(sites, strings(&["https://*.youtube.com/*"]));
        let (_, both) = split_permissions(&strings(&["http://*/*", "https://*/*"]));
        assert_eq!(both, strings(&["All sites"]));
    }
}
