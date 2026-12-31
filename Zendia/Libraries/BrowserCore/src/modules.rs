/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! WebExtensions, their UI contributions, and background service lifecycle helpers.
//!
//! Extensions run in `ExtensionServer` and expose toolbar buttons and site-panel entries as standard [`ToolbarItem`]
//! contributions.

use crate::contributions::{
    BadgeTone, ContributionId, ContributionSource, ToolbarArea, ToolbarBadge, ToolbarItem, ToolbarItemKind,
    ToolbarPlacement, ToolbarPlacementRules,
};
use crate::model::{ServiceId, ServiceState, ServiceStatus};
use crate::site_info::SiteExtension;
use crate::site_rules::{SiteChoice, SiteReach, SiteRules, site_of};

/// Stable identifier for an installed WebExtension.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ExtensionId(pub String);

impl ExtensionId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Decoded or raw image payload for a WebExtension icon sent by `ExtensionServer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionIcon {
    Encoded { mime: String, bytes: Vec<u8> },
    Rgba { width: u32, height: u32, bytes: Vec<u8> },
}

/// Active `chrome.privacy.services.*` overrides set by enabled WebExtensions (e.g. password managers disabling
/// the browser's built-in password saving or autofill). Layered over user settings in memory only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExtensionPrivacyOverrides {
    pub password_saving_enabled: Option<bool>,
    pub autofill_enabled: Option<bool>,
    pub autofill_address_enabled: Option<bool>,
    pub autofill_card_enabled: Option<bool>,
}

/// Pending modal consent prompt requested by `ExtensionServer` (install, permissions, or removal).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPrompt {
    pub token: u64,
    pub title: String,
    pub message: String,
    pub details: Vec<ExtensionPromptDetail>,
    pub accept_label: String,
    /// The extension an install prompt is about. `None` for other prompts.
    pub subject: Option<ExtensionPromptSubject>,
}

/// One line of a consent prompt, such as a permission the extension asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPromptDetail {
    pub text: String,
    /// Broad access the user should notice: every site, browsing history, the debugger, native programs.
    pub high_risk: bool,
}

/// The extension an install prompt asks about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionPromptSubject {
    pub name: String,
    pub version: String,
    /// Where it comes from, for example "Chrome Web Store", "addons.mozilla.org" or a file name.
    pub source: String,
    /// Arrives after the prompt opens, once `ExtensionServer` has fetched it.
    pub icon: Option<ExtensionIcon>,
}

/// An extension install the user started, from approval until it is installed, fails or is dismissed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionInstall {
    pub install_id: u64,
    /// Known once the package is read; store installs know it from the start.
    pub extension_id: Option<ExtensionId>,
    pub name: String,
    pub source: String,
    pub icon: Option<ExtensionIcon>,
    pub stage: ExtensionInstallStage,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtensionInstallStage {
    Downloading,
    Checking,
    Installing,
    Installed { updated: bool },
    Failed { reason: String, can_retry: bool },
}

impl ExtensionInstallStage {
    /// Whether the install is still running and can be cancelled.
    pub fn is_running(&self) -> bool {
        matches!(self, Self::Downloading | Self::Checking | Self::Installing)
    }
}

/// Manifest-declared keyboard shortcut command registered by an installed WebExtension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionCommand {
    pub extension_id: ExtensionId,
    pub name: String,
    pub shortcut: String,
    pub description: String,
}

/// One page context-menu item (or submenu) registered by an installed WebExtension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionContextMenuItem {
    pub extension_id: ExtensionId,
    pub item_id: String,
    pub title: String,
    pub enabled: bool,
    pub is_separator: bool,
    /// `normal`, `checkbox`, `radio` or `separator`, as the `menus` API names it.
    pub kind: String,
    pub checked: bool,
    pub children: Vec<ExtensionContextMenuItem>,
}

/// What an extension's button menu needs from the extension: the items it added for its button (`menus` API,
/// `action` context).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtensionActionMenu {
    pub items: Vec<ExtensionContextMenuItem>,
    /// The target to send back with a click on one of `items` (`extension.context_menu_click`).
    pub target_json: String,
}

/// Metadata and toolbar contribution settings for an installed WebExtension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionInfo {
    pub id: ExtensionId,
    pub name: String,
    pub version: String,
    pub description: String,
    pub icon: String,
    pub icon_data: Option<ExtensionIcon>,
    pub enabled: bool,
    pub pinned_to_toolbar: bool,
    /// How far it can get on the page the user is on, whatever `site_rules` say.
    pub site_reach: SiteReach,
    /// The user clicked its button on that page and the visit goes on (for a site where it runs only when clicked).
    pub site_clicked: bool,
    /// It works on pages without being asked to, through content scripts or network rules: a page open already has to be
    /// reloaded to see a change.
    pub runs_by_itself: bool,
    /// The websites the user lets it run on.
    pub site_rules: SiteRules,
    /// False for one that has nothing to do with websites (a theme, a new tab page): rules would mean nothing.
    pub uses_websites: bool,
    pub permissions: Vec<String>,
    pub badge_text: Option<String>,
    pub badge_bg: Option<[u8; 4]>,
    pub badge_fg: Option<[u8; 4]>,
    pub options_url: Option<String>,
    pub popup_url: Option<String>,
    /// Whether this extension declares a browser/toolbar action (`EXT-05`).
    pub has_action: bool,
    /// Whether this extension is built-in/system or hidden (`EXT-05`).
    pub is_system: bool,
    pub toolbar_item_id: ContributionId,
    pub command: String,
    /// The store it was installed from (`chrome`, `firefox`), or `None` for a folder or a file.
    pub store: Option<String>,
    /// Firefox's "Run in Private Windows": without it, private windows do not exist for the extension.
    pub private_allowed: bool,
    /// False when the extension's manifest forbids private windows (`"incognito": "not_allowed"`).
    pub can_run_in_private: bool,
}

impl ExtensionInfo {
    /// What the user's rules say of the page at `url`, or `None` where the extension has nothing to run on or with.
    pub fn choice_on(&self, url: &str) -> Option<SiteChoice> {
        let site = site_of(url).filter(|_| self.site_reach != SiteReach::None)?;
        Some(self.site_rules.choice_for(&site))
    }
}

/// Services surfaced in Zendia's Settings -> Extensions & Services view and service-down indicators.
pub const MANAGED_SERVICES: &[ServiceId] = &[
    ServiceId::AgentServer,
    ServiceId::InputServer,
    ServiceId::ExtensionServer,
    ServiceId::SyncServer,
];

/// Canonical wire/command name for a [`ServiceId`].
pub fn service_id_as_str(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Hub => "hub",
        ServiceId::InputServer => "input_server",
        ServiceId::AgentServer => "agent_server",
        ServiceId::ExtensionServer => "extension_server",
        ServiceId::SyncServer => "sync_server",
    }
}

/// Parses a service name (accepting kebab-case, snake_case, and short aliases).
pub fn parse_service_id(raw: &str) -> Option<ServiceId> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "hub" => Some(ServiceId::Hub),
        "input" | "input_server" | "input-server" | "inputserver" => Some(ServiceId::InputServer),
        "agent" | "agent_server" | "agent-server" | "agentserver" => Some(ServiceId::AgentServer),
        "extension" | "extensions" | "extension_server" | "extension-server" | "extensionserver" => {
            Some(ServiceId::ExtensionServer)
        }
        "sync" | "sync_server" | "sync-server" | "syncserver" => Some(ServiceId::SyncServer),
        _ => None,
    }
}

/// Human-readable display name of a background service.
pub fn service_label(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Hub => "Hub",
        ServiceId::InputServer => "InputServer",
        ServiceId::AgentServer => "AgentServer",
        ServiceId::ExtensionServer => "ExtensionServer",
        ServiceId::SyncServer => "SyncServer",
    }
}

/// Short description of what a background service owns.
pub fn service_description(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Hub => "Engine broker hosting WebContent tabs and storage.",
        ServiceId::InputServer => "Compiles keyboard profiles and manages vim mode, counts, and macros.",
        ServiceId::AgentServer => "Runs sandboxed AI agent sessions, tool traces, and model API calls.",
        ServiceId::ExtensionServer => "Hosts Chrome and Firefox WebExtensions through cgx-webext.",
        ServiceId::SyncServer => "Runs sandboxed Firefox Account sign-in, encrypted Sync 1.5, and Send Tab.",
    }
}

/// Summary shown when a service is not running, matching `Architecture.md`'s crash isolation table.
pub fn service_down_summary(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Hub => "Engine connection lost.",
        ServiceId::InputServer => "Falling back to standard shortcuts until InputServer restarts.",
        ServiceId::AgentServer => "Active agent runs stopped with their traces kept. Tabs stay open.",
        ServiceId::ExtensionServer => "Extension buttons are paused and will reload when ExtensionServer restarts.",
        ServiceId::SyncServer => "Sync is paused while SyncServer is stopped. Browsing and local data keep working.",
    }
}

/// Default crash reason used when cycling a service into [`ServiceStatus::Stopped`].
pub fn default_stopped_reason(service: ServiceId) -> String {
    match service {
        ServiceId::Hub => "Hub connection closed".to_string(),
        ServiceId::InputServer => "InputServer stopped (using standard fallback)".to_string(),
        ServiceId::AgentServer => "AgentServer exited unexpectedly (code 1)".to_string(),
        ServiceId::ExtensionServer => "ExtensionServer paused (process exited)".to_string(),
        ServiceId::SyncServer => "SyncServer paused (process exited)".to_string(),
    }
}

/// Cycles a service's status through `Running -> Restarting -> Stopped -> Running` for inspection and testing.
pub fn cycle_service_status(service: ServiceId, current: &ServiceStatus) -> ServiceStatus {
    match current {
        ServiceStatus::Running => ServiceStatus::Restarting,
        ServiceStatus::Starting | ServiceStatus::Restarting => ServiceStatus::Stopped {
            reason: Some(default_stopped_reason(service)),
        },
        ServiceStatus::Stopped { .. } => ServiceStatus::Running,
    }
}

/// Parses a status token (`running`, `starting`, `restarting`, `stopped`) into a [`ServiceStatus`].
pub fn parse_service_status(raw: &str, reason: Option<String>) -> Option<ServiceStatus> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "running" | "up" | "ok" => Some(ServiceStatus::Running),
        "starting" => Some(ServiceStatus::Starting),
        "restarting" => Some(ServiceStatus::Restarting),
        "stopped" | "down" | "crashed" | "paused" => Some(ServiceStatus::Stopped { reason }),
        _ => None,
    }
}

/// Human-readable label for a [`ServiceStatus`].
pub fn service_status_label(status: &ServiceStatus) -> &'static str {
    match status {
        ServiceStatus::Running => "Running",
        ServiceStatus::Starting => "Starting",
        ServiceStatus::Restarting => "Restarting",
        status if status.is_not_started() => "Not started",
        ServiceStatus::Stopped { .. } => "Stopped",
    }
}

/// Built-in identifier for the stub backend's sample WebExtension (`uBlock Origin`).
pub const SAMPLE_EXTENSION_ID: &str = "ublock-origin@zendia";
pub const SAMPLE_EXTENSION_TOOLBAR_ID: &str = "ext.ublock_origin";

/// Returns the stub backend's sample WebExtension (`FreyaUIPort.md`, "Who owns what").
pub fn sample_extensions() -> Vec<ExtensionInfo> {
    vec![ExtensionInfo {
        id: ExtensionId::new(SAMPLE_EXTENSION_ID),
        name: "uBlock Origin".to_string(),
        version: "1.61.2".to_string(),
        description: "Efficient wide-spectrum content blocker running through ExtensionServer (cgx-webext)."
            .to_string(),
        icon: "tracking-protection".to_string(),
        icon_data: None,
        enabled: true,
        pinned_to_toolbar: false,
        site_reach: SiteReach::Always,
        site_clicked: false,
        runs_by_itself: true,
        site_rules: SiteRules::default(),
        uses_websites: true,
        permissions: vec!["webRequest".to_string(), "storage".to_string(), "tabs".to_string()],
        badge_text: Some("4".to_string()),
        badge_bg: None,
        badge_fg: None,
        options_url: None,
        popup_url: None,
        has_action: true,
        is_system: false,
        toolbar_item_id: ContributionId::new(SAMPLE_EXTENSION_TOOLBAR_ID),
        command: "extension.invoke_action".to_string(),
        store: None,
        private_allowed: true,
        can_run_in_private: true,
    }]
}

/// Builds a contributed [`ToolbarItem`] for `ext`, reflecting `ExtensionServer`'s health state.
pub fn extension_to_toolbar_item(ext: &ExtensionInfo, service_status: &ServiceStatus) -> ToolbarItem {
    let paused = !matches!(service_status, ServiceStatus::Running);
    let badge = if paused {
        Some(ToolbarBadge {
            text: "II".to_string(),
            tone: BadgeTone::Warning,
        })
    } else {
        ext.badge_text.as_ref().map(|text| ToolbarBadge {
            text: text.clone(),
            tone: BadgeTone::Accent,
        })
    };
    let tooltip = if paused {
        format!("{} (paused — ExtensionServer unavailable)", ext.name)
    } else {
        ext.name.clone()
    };

    ToolbarItem {
        id: ext.toolbar_item_id.clone(),
        title: ext.name.clone(),
        tooltip: Some(tooltip),
        icon: ext.icon.clone(),
        command: ext.command.clone(),
        command_args: vec![("extension_id".to_string(), ext.id.0.clone())],
        kind: ToolbarItemKind::Button,
        placement: ToolbarPlacement::NavigationEnd,
        placement_rules: ToolbarPlacementRules {
            single_toolbar: Some(ToolbarArea::SidebarUrlBar),
            single_toolbar_compact: Some(ToolbarArea::SidebarUrlBar),
            multiple_toolbars: Some(ToolbarArea::TopBarEnd),
            collapsed_toolbar: Some(ToolbarArea::TopBarEnd),
        },
        order: -40,
        badge,
        visible: ext.enabled && ext.pinned_to_toolbar,
        enabled: ext.enabled && !paused,
        source: ContributionSource::Extension {
            extension_id: ext.id.0.clone(),
        },
    }
}

/// Converts an [`ExtensionInfo`] into the [`SiteExtension`] tile shown by the Site Data Panel.
pub fn extension_to_site_extension(ext: &ExtensionInfo) -> SiteExtension {
    SiteExtension {
        id: ext.toolbar_item_id.clone(),
        name: ext.name.clone(),
        icon: ext.icon.clone(),
        enabled: ext.enabled,
        badge_text: ext.badge_text.clone(),
        command: ext.command.clone(),
        source: ContributionSource::Extension {
            extension_id: ext.id.0.clone(),
        },
    }
}

/// Returns the extensions that belong in the Site Data Panel's Extensions tile area.
///
/// Matches the fork's `CustomizableUI` single-location rule: unpinned extensions live in the Site Data Panel, while
/// pinned enabled extensions move out of the panel and into the active toolbar (`AREA_NAVBAR`).
pub fn unpinned_site_extensions(extensions: &[ExtensionInfo]) -> Vec<SiteExtension> {
    extensions
        .iter()
        .filter(|ext| !ext.pinned_to_toolbar)
        .map(extension_to_site_extension)
        .collect()
}

/// Puts the site panel's tiles in the user's order (Move Up / Move Down). Extensions the order does not name keep
/// their place after the ordered ones.
pub fn apply_extension_order(tiles: &mut [SiteExtension], order: &[ExtensionId]) {
    tiles.sort_by_key(|tile| {
        tile.extension_id()
            .and_then(|id| order.iter().position(|ordered| *ordered == id))
            .unwrap_or(usize::MAX)
    });
}

/// The page that reports an extension to its store: addons.mozilla.org's feedback form, as the old fork opened, or
/// the Chrome Web Store listing for extensions from there.
pub fn extension_report_url(ext: &ExtensionInfo) -> String {
    if crate::sync::is_chrome_web_store_extension(ext) {
        format!("https://chromewebstore.google.com/detail/{}", ext.id.0)
    } else {
        format!("https://addons.mozilla.org/en-US/firefox/feedback/addon/{}/", ext.id.0)
    }
}

/// Builds the Ladybird/Zen right-click context menu for an extension button (in the Site Data Panel or pinned toolbar),
/// with where it may run on the page at `page_url` first.
pub fn build_extension_context_menu(ext: &ExtensionInfo, page_url: &str) -> Vec<crate::menus::ResolvedMenuItem> {
    use crate::menus::ResolvedMenuItem;
    let ext_id = ext.id.0.clone();
    let pin_label = if ext.pinned_to_toolbar {
        "Unpin from Toolbar"
    } else {
        "Pin to Toolbar"
    };
    let pin_icon = if ext.pinned_to_toolbar { "unpin" } else { "pin" };
    let next_pinned = if ext.pinned_to_toolbar { "false" } else { "true" };

    let mut pin = ResolvedMenuItem::action(
        format!("ext.ctx.pin.{ext_id}"),
        pin_label,
        "extension.set_toolbar_pinned",
    );
    pin.icon = Some(pin_icon.to_string());
    pin.command_args = vec![
        ("extension_id".to_string(), ext_id.clone()),
        ("pinned".to_string(), next_pinned.to_string()),
    ];

    let mut manage = ResolvedMenuItem::action(format!("ext.ctx.manage.{ext_id}"), "Manage Extension", "settings.open");
    manage.icon = Some("settings".to_string());
    manage.command_args = vec![("group".to_string(), "extensions".to_string())];

    let mut remove = ResolvedMenuItem::action(
        format!("ext.ctx.remove.{ext_id}"),
        "Remove Extension",
        "extension.remove",
    );
    remove.icon = Some("delete".to_string());
    remove.command_args = vec![("extension_id".to_string(), ext_id.clone())];

    let mut items = Vec::new();
    if let Some((site, current)) = site_of(page_url).zip(ext.choice_on(page_url)) {
        for choice in SiteChoice::ALL {
            let mut row = ResolvedMenuItem::action(
                format!("ext.ctx.site.{}.{ext_id}", choice.as_arg()),
                choice.menu_label(&site),
                "extension.set_site_access",
            );
            row.icon = Some(choice.icon().to_string());
            row.kind = crate::contributions::MenuEntryKind::Checkable {
                checked: choice == current,
            };
            row.command_args = vec![
                ("extension_id".to_string(), ext_id.clone()),
                ("choice".to_string(), choice.as_arg().to_string()),
            ];
            items.push(row);
        }
    }
    if ext.uses_websites {
        let mut sites = ResolvedMenuItem::action(
            format!("ext.ctx.sites.{ext_id}"),
            "Choose Websites\u{2026}",
            "extension.choose_sites",
        );
        sites.icon = Some("globe".to_string());
        sites.command_args = vec![("extension_id".to_string(), ext_id.clone())];
        items.push(sites);
        items.push(ResolvedMenuItem::separator(format!("ext.ctx.sites.sep.{ext_id}")));
    }
    items.push(pin);
    if ext.options_url.is_some() {
        let mut options = ResolvedMenuItem::action(
            format!("ext.ctx.options.{ext_id}"),
            "Extension Options",
            "extension.open_options",
        );
        options.icon = Some("extension-options".to_string());
        options.command_args = vec![("extension_id".to_string(), ext_id.clone())];
        items.push(options);
    }
    items.push(manage);
    items.push(ResolvedMenuItem::separator(format!("ext.ctx.sep.{ext_id}")));
    items.push(remove);
    items
}

/// Returns the status of `service` from a slice of [`ServiceState`], defaulting to `Running` if absent.
pub fn service_status_in(services: &[ServiceState], service: ServiceId) -> ServiceStatus {
    services
        .iter()
        .find(|entry| entry.service == service)
        .map(|entry| entry.status.clone())
        .unwrap_or(ServiceStatus::Running)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_nobody_needed_yet_is_not_down() {
        let waiting = ServiceStatus::not_started();
        assert!(waiting.is_not_started() && !waiting.is_down());
        assert_eq!(service_status_label(&waiting), "Not started");

        for reason in [None, Some("SyncServer paused (process exited)".to_string())] {
            let stopped = ServiceStatus::Stopped { reason };
            assert!(stopped.is_down() && !stopped.is_not_started());
            assert_eq!(service_status_label(&stopped), "Stopped");
        }
        assert!(!ServiceStatus::Running.is_down() && !ServiceStatus::Starting.is_down());

        // Signing in to sync has to be possible in a browser that was never signed in.
        let model = crate::BrowserCore::model(&crate::stub::StubBackend::new());
        let sync = model
            .services
            .iter()
            .find(|s| s.service == ServiceId::SyncServer)
            .unwrap();
        assert!(!sync.status.is_down());
    }

    #[test]
    fn service_id_parsing_and_status_cycling_work() {
        for svc in MANAGED_SERVICES {
            assert_eq!(parse_service_id(service_id_as_str(*svc)), Some(*svc));
            assert!(!service_label(*svc).is_empty());
            assert!(!service_description(*svc).is_empty());
            assert!(!service_down_summary(*svc).is_empty());
        }

        let s1 = cycle_service_status(ServiceId::ExtensionServer, &ServiceStatus::Running);
        assert_eq!(s1, ServiceStatus::Restarting);
        let s2 = cycle_service_status(ServiceId::ExtensionServer, &s1);
        assert!(matches!(s2, ServiceStatus::Stopped { reason: Some(_) }));
        let s3 = cycle_service_status(ServiceId::ExtensionServer, &s2);
        assert_eq!(s3, ServiceStatus::Running);
    }

    #[test]
    fn sample_extension_starts_in_the_site_panel_only_and_moves_on_pin() {
        let exts = sample_extensions();
        let ext = &exts[0];
        assert!(!ext.pinned_to_toolbar);
        assert!(!extension_to_toolbar_item(ext, &ServiceStatus::Running).visible);
        let site_exts = unpinned_site_extensions(&exts);
        assert_eq!(site_exts.len(), 1);
        assert_eq!(site_exts[0].badge_text.as_deref(), Some("4"));
        assert_eq!(site_exts[0].extension_id(), Some(ext.id.clone()));

        let pinned_ext = ExtensionInfo {
            pinned_to_toolbar: true,
            ..ext.clone()
        };
        assert!(unpinned_site_extensions(std::slice::from_ref(&pinned_ext)).is_empty());
        let item = extension_to_toolbar_item(&pinned_ext, &ServiceStatus::Running);
        assert!(item.visible);
        assert_eq!(item.placement_rules.single_toolbar, Some(ToolbarArea::SidebarUrlBar));
        assert_eq!(
            item.placement_rules.single_toolbar_compact,
            Some(ToolbarArea::SidebarUrlBar)
        );
        assert_eq!(item.placement_rules.multiple_toolbars, Some(ToolbarArea::TopBarEnd));
        assert_eq!(item.placement_rules.collapsed_toolbar, Some(ToolbarArea::TopBarEnd));

        let has = |ext: &ExtensionInfo, label: &str| {
            build_extension_context_menu(ext, "")
                .iter()
                .any(|item| item.label == label)
        };
        assert!(has(ext, "Pin to Toolbar") && !has(ext, "Unpin from Toolbar"));
        assert!(has(&pinned_ext, "Unpin from Toolbar"));
    }

    #[test]
    fn extension_menu_offers_the_website_only_where_it_means_something() {
        let mut ext = sample_extensions().remove(0);
        ext.site_rules.set("youtube.com", SiteChoice::Off);
        let rows = |ext: &ExtensionInfo, url: &str| -> Vec<(String, bool)> {
            build_extension_context_menu(ext, url)
                .into_iter()
                .filter(|item| {
                    item.command.starts_with("extension.set_site") || item.command == "extension.choose_sites"
                })
                .map(|item| {
                    let checked = matches!(
                        item.kind,
                        crate::contributions::MenuEntryKind::Checkable { checked: true }
                    );
                    (item.label, checked)
                })
                .collect()
        };
        assert_eq!(
            rows(&ext, "https://www.youtube.com/watch"),
            [
                ("Always Run on youtube.com".to_string(), false),
                ("Only When Clicked".to_string(), false),
                ("Never Run on youtube.com".to_string(), true),
                ("Choose Websites\u{2026}".to_string(), false),
            ]
        );
        assert_eq!(rows(&ext, "about:newtab").len(), 1);
        ext.site_reach = SiteReach::None;
        assert_eq!(rows(&ext, "https://www.youtube.com/").len(), 1);
        ext.uses_websites = false;
        assert!(rows(&ext, "https://www.youtube.com/").is_empty());
    }

    #[test]
    fn extension_toolbar_item_reflects_running_and_paused_states() {
        let ext = &ExtensionInfo {
            pinned_to_toolbar: true,
            ..sample_extensions()[0].clone()
        };
        let running = extension_to_toolbar_item(ext, &ServiceStatus::Running);
        assert!(running.visible);
        assert!(running.enabled);
        assert_eq!(running.badge.as_ref().map(|b| b.text.as_str()), Some("4"));
        assert_eq!(
            running.source,
            ContributionSource::Extension {
                extension_id: SAMPLE_EXTENSION_ID.to_string(),
            }
        );

        let paused = extension_to_toolbar_item(
            ext,
            &ServiceStatus::Stopped {
                reason: Some("crashed".to_string()),
            },
        );
        assert!(paused.visible);
        assert!(!paused.enabled);
        assert_eq!(paused.badge.as_ref().map(|b| b.tone), Some(BadgeTone::Warning));
        assert!(paused.tooltip.as_deref().unwrap_or("").contains("paused"));
    }
}
