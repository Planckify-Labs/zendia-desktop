/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Phase 13 gallery section: native Settings window (every group + live search), Plugins (running & stopped),
//! Extension toolbar contributions (normal & paused), and every service-down state.

use crate::gallery::registry::GalleryCore;
use crate::ui::chrome::WindowShell;
use crate::ui::chrome::address_bar::SiteDataPanelCard;
use crate::ui::chrome::menus::try_use_menu_state;
use crate::ui::core_view::use_core;
use crate::ui::downloads::settings::{DownloadsTab, DownloadsTabHint};
use crate::ui::page::{PageArea, PaneMode};
use crate::ui::panels::try_use_dock_state;
use crate::ui::settings::SettingsView;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ThemeRole, use_theme};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::agent::AGENT_PANEL_ID;
use zendia_browser_core::contributions::SidePanelId;
use zendia_browser_core::model::{BrowserModel, ServiceId, ServiceStatus, ToolbarLayout};
use zendia_browser_core::modules::{SAMPLE_PLUGIN_PANEL_ID, default_stopped_reason, sample_stopped_plugin};
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::stub::build_rich_sample_conversation;
use zendia_browser_core::stub::settings_modules::sync_module_contributions;

/// Gallery section showcasing Phase 13 Settings, Plugins, Extensions, and Service-Down states.
#[derive(Clone)]
pub struct SettingsSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for SettingsSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for SettingsSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

fn set_service(model: &mut BrowserModel, service: ServiceId, status: ServiceStatus) {
    if let Some(entry) = model.services.iter_mut().find(|s| s.service == service) {
        entry.status = status;
    }
}

/// One extension from each source, with real-length permission lists, so the card's source line and chip wrapping
/// can be checked: Firefox Add-ons, the Chrome Web Store, and a local package.
fn sample_store_extensions(
    base: &[zendia_browser_core::modules::ExtensionInfo],
) -> Vec<zendia_browser_core::modules::ExtensionInfo> {
    let Some(template) = base.first() else {
        return Vec::new();
    };
    let make =
        |id: &str, name: &str, version: &str, description: &str, store: Option<&str>, perms: &[&str], options: bool| {
            let mut ext = template.clone();
            ext.id = zendia_browser_core::modules::ExtensionId::new(id);
            ext.name = name.to_string();
            ext.version = version.to_string();
            ext.description = description.to_string();
            ext.store = store.map(str::to_string);
            ext.permissions = perms.iter().map(|p| p.to_string()).collect();
            ext.options_url = options.then(|| format!("moz-extension://{id}/options.html"));
            ext
        };
    vec![
        make(
            "addon@darkreader.org",
            "Dark Reader",
            "4.9.135",
            "Dark mode for every website. Take care of your eyes, use dark theme for night and daily browsing.",
            Some("firefox"),
            &["alarms", "contextMenus", "storage", "tabs", "theme", "<all_urls>"],
            false,
        ),
        make(
            "cjpalhdlnbpafiamejdnhcphjbkeiagm",
            "uBlock Origin",
            "1.77.4",
            "Finally, an efficient blocker. Easy on CPU and memory.",
            Some("chrome"),
            &[
                "alarms",
                "dns",
                "menus",
                "privacy",
                "publicSuffix",
                "storage",
                "tabs",
                "unlimitedStorage",
                "webNavigation",
                "webRequest",
                "webRequestBlocking",
                "<all_urls>",
            ],
            true,
        ),
        make(
            "{446900e4-71c2-419f-a6a7-df9c091e268b}",
            "Bitwarden Password Manager",
            "2026.11.0",
            "At home, at work, or on the go, Bitwarden easily secures all your passwords, passkeys, and sensitive information",
            None,
            &[
                "alarms",
                "clipboardRead",
                "clipboardWrite",
                "contextMenus",
                "idle",
                "notifications",
                "storage",
                "tabs",
                "unlimitedStorage",
                "webNavigation",
                "webRequest",
                "webRequestBlocking",
                "<all_urls>",
                "*://*/*",
            ],
            false,
        ),
    ]
}

fn build_fixture_model(state_id: &str) -> BrowserModel {
    let mut model = super::gallery_sample_model();
    // Start all managed services healthy by default for Phase 13 fixtures, then inject specific failures per state.
    set_service(&mut model, ServiceId::AgentServer, ServiceStatus::Running);
    set_service(&mut model, ServiceId::InputServer, ServiceStatus::Running);
    set_service(&mut model, ServiceId::PluginHost, ServiceStatus::Running);
    set_service(&mut model, ServiceId::ExtensionServer, ServiceStatus::Running);

    if state_id.starts_with("downloads-") {
        fill_download_settings_fixture(&mut model, state_id);
        super::torrent_fixtures::fill_torrent_settings(&mut model);
        model.rss = super::torrent_fixtures::sample_rss(zendia_browser_core::downloads::current_unix_seconds());
    }
    match state_id {
        "plugins-stopped" => {
            model.plugins.insert(0, sample_stopped_plugin());
        }
        "extensions-services" => {
            model.extensions = sample_store_extensions(&model.extensions);
        }
        "ext-toolbar-normal" => {
            model.layout.toolbar_layout = ToolbarLayout::Multiple;
            if let Some(ext) = model.extensions.first_mut() {
                ext.pinned_to_toolbar = true;
            }
        }
        "ext-toolbar-paused" => {
            model.layout.toolbar_layout = ToolbarLayout::Multiple;
            if let Some(ext) = model.extensions.first_mut() {
                ext.pinned_to_toolbar = true;
            }
            set_service(
                &mut model,
                ServiceId::ExtensionServer,
                ServiceStatus::Stopped {
                    reason: Some(default_stopped_reason(ServiceId::ExtensionServer)),
                },
            );
        }
        "service-down-agent" => {
            set_service(
                &mut model,
                ServiceId::AgentServer,
                ServiceStatus::Stopped {
                    reason: Some(default_stopped_reason(ServiceId::AgentServer)),
                },
            );
            let active_tab = model.active_tab;
            let conv = build_rich_sample_conversation(zendia_browser_core::model::ConversationId(99), 500, active_tab);
            if let Some(tid) = active_tab {
                model.active_conversations.insert(tid, conv.id);
            }
            model.conversations.push(conv);
        }
        "service-down-plugin" => {
            set_service(
                &mut model,
                ServiceId::PluginHost,
                ServiceStatus::Stopped {
                    reason: Some(default_stopped_reason(ServiceId::PluginHost)),
                },
            );
        }
        "service-down-input" => {
            model.vim_mode_enabled = true;
            set_service(
                &mut model,
                ServiceId::InputServer,
                ServiceStatus::Stopped {
                    reason: Some(default_stopped_reason(ServiceId::InputServer)),
                },
            );
        }
        "vim" => {
            model.vim_mode_enabled = true;
        }
        _ => {}
    }

    sync_module_contributions(&mut model);
    model
}

fn initial_group_for_state(state_id: &str) -> SettingsGroupId {
    if state_id.starts_with("downloads-") {
        return SettingsGroupId::Downloads;
    }
    match state_id {
        "general" => SettingsGroupId::General,
        "search" => SettingsGroupId::Search,
        "privacy" => SettingsGroupId::Privacy,
        "shortcuts" => SettingsGroupId::Shortcuts,
        "tab-management" => SettingsGroupId::TabManagement,
        "spaces" => SettingsGroupId::Spaces,
        "glance" => SettingsGroupId::Glance,
        "vim" | "service-down-input" => SettingsGroupId::Vim,
        "agents" => SettingsGroupId::Agents,
        "webchat" => SettingsGroupId::WebChat,
        "plugins" | "plugins-stopped" => SettingsGroupId::Plugins,
        "extensions-services" => SettingsGroupId::Extensions,
        "passwords" => SettingsGroupId::Passwords,
        _ => SettingsGroupId::LookAndFeel,
    }
}

fn initial_downloads_tab(state_id: &str) -> DownloadsTab {
    match state_id {
        "downloads-proxy-dns" => DownloadsTab::ProxyDns,
        "downloads-adapter" | "downloads-adapter-down" => DownloadsTab::Adapter,
        "downloads-site-rules" => DownloadsTab::SiteRules,
        "downloads-site-logins" => DownloadsTab::SiteLogins,
        "downloads-capture" => DownloadsTab::Capture,
        "downloads-torrents" => DownloadsTab::Torrents,
        "downloads-general" => DownloadsTab::General,
        "downloads-categories" => DownloadsTab::Categories,
        "downloads-finished" => DownloadsTab::Finished,
        "downloads-archives" => DownloadsTab::Archives,
        "downloads-video" => DownloadsTab::Video,
        "downloads-helpers" => DownloadsTab::Helpers,
        "downloads-accounts" | "downloads-accounts-code" => DownloadsTab::Accounts,
        "downloads-automation" => DownloadsTab::Automation,
        "downloads-feeds" => DownloadsTab::Feeds,
        _ => DownloadsTab::Connection,
    }
}

/// Sample download preferences and network facts for the Downloads settings states.
fn fill_download_settings_fixture(model: &mut BrowserModel, state_id: &str) {
    use zendia_browser_core::download_prefs::{
        CaptureKey, CaptureRules, DownloadNetworkStatus, NetworkTestOutcome, SiteLogin, SiteRule,
    };
    use zendia_download_protocol::{
        DnsMode, DnsProviderPreset, DnsTransport, ManualProxySpec, NetworkAdapterInfo, ProxyMode, ProxyProtocol,
    };
    model.helpers = super::video_fixtures::sample_helpers();
    if state_id == "downloads-automation" {
        model.download_prefs.outside.aria2 = true;
        model.download_prefs.outside.aria2_origins = vec!["https://ariang.example".into()];
        model.aria2 = Some((6800, "5f0c9a1e7d3b4c2a8e6f1d0b9c7a5e3f2b1d".into()));
    }
    {
        use zendia_browser_core::downloads::debrid::{DebridAccount, SignInPhase, SignInState};
        let acc = |id: u64, service: &str, name: &str, until: Option<i64>, hosts: usize, problem: Option<&str>| {
            DebridAccount {
                id,
                service: service.into(),
                name: name.into(),
                premium: Some(until.is_some()),
                premium_until: until,
                traffic_left: None,
                hosts: (0..hosts).map(|i| format!("host{i}.example")).collect(),
                checked_at: 0,
                problem: problem.map(str::to_string),
            }
        };
        model.download_prefs.accounts.accounts = vec![
            acc(1, "real-debrid", "ana.k", Some(1_812_000_000), 142, None),
            acc(2, "alldebrid", "ana", Some(1_799_500_000), 96, None),
            acc(3, "mega-debrid", "ana.k", None, 61, Some("Mega-Debrid: sign in again")),
        ];
        model.download_prefs.accounts.torrents = state_id == "downloads-accounts";
        if state_id == "downloads-accounts-code" {
            model.debrid_sign_in = Some(SignInState {
                request_id: 1,
                service: "real-debrid".into(),
                phase: SignInPhase::Code {
                    user_code: "X7KQ2P9M".into(),
                    url: "https://real-debrid.com/device".into(),
                    expires_at: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0)
                        + 540,
                },
            });
        }
    }
    if state_id == "downloads-video" {
        let v = &mut model.download_prefs.video;
        v.pick = "1080p".into();
        v.defaults.subtitles.write = true;
        v.defaults.subtitles.langs = vec!["en".into(), "de".into()];
        v.defaults.post.embed_chapters = true;
        v.defaults.post.embed_thumbnail = true;
        v.defaults.sponsorblock.remove = vec!["sponsor".into()];
        v.defaults.download.concurrent_fragments = Some(4);
    }
    let prefs = &mut model.download_prefs;
    prefs.network.proxy_mode = ProxyMode::Manual;
    prefs.network.manual_proxy = ManualProxySpec {
        protocol: ProxyProtocol::Socks5,
        host: "10.8.0.1".to_string(),
        port: 1080,
        username: Some("zendia".to_string()),
        no_proxy: vec!["localhost".to_string(), ".lan".to_string()],
        ..ManualProxySpec::default()
    };
    prefs.network.dns.mode = DnsMode::Preset {
        preset: DnsProviderPreset::Quad9,
        transport: DnsTransport::DoT,
    };
    prefs.network.dns.fallback_to_system = true;
    prefs.network.bound_interface = Some("wg0".to_string());
    prefs.network.kill_switch = true;
    prefs.site_rules = vec![
        SiteRule {
            id: 1,
            pattern: "releases.ubuntu.com".to_string(),
            enabled: true,
            max_connections: Some(16),
            ..SiteRule::default()
        },
        SiteRule {
            id: 2,
            pattern: "*.huggingface.co".to_string(),
            enabled: true,
            headers: vec![("Authorization".to_string(), "Bearer hf_…".to_string())],
            proxy: Some("direct".to_string()),
            ..SiteRule::default()
        },
        SiteRule {
            id: 3,
            pattern: "https://cdn.example.org/private/*".to_string(),
            enabled: false,
            user_agent: Some("Wget/1.21".to_string()),
            max_connections: Some(2),
            adapter: Some("eth0".to_string()),
            browser_like: true,
            ..SiteRule::default()
        },
    ];
    prefs.site_logins = vec![
        SiteLogin {
            id: 4,
            pattern: "intranet.example.org".to_string(),
            username: "sam".to_string(),
            has_password: true,
        },
        SiteLogin {
            id: 5,
            pattern: "ftp://files.example.net/*".to_string(),
            username: "anonymous".to_string(),
            has_password: false,
        },
    ];
    prefs.capture = CaptureRules {
        always_extensions: vec!["pdf".to_string()],
        never_extensions: vec!["exe".to_string(), "msi".to_string()],
        never_sites: vec!["intranet.example.org".to_string()],
        min_size_bytes: Some(2_000_000),
        force_key: CaptureKey::CtrlAlt,
        skip_key: CaptureKey::AltShift,
        ..CaptureRules::default()
    };
    prefs.next_id = 6;
    let adapter = |name: &str, v4: &[&str], v6: &[&str], up: bool| NetworkAdapterInfo {
        name: name.to_string(),
        ipv4: v4.iter().map(|s| s.to_string()).collect(),
        ipv6: v6.iter().map(|s| s.to_string()).collect(),
        is_up: up,
        is_loopback: false,
    };
    let wg_up = state_id != "downloads-adapter-down";
    let mut adapters = vec![
        adapter("wlan0", &["192.168.1.24"], &["fe80::8a2:1ff:fe3c:12"], true),
        adapter("eth0", &[], &[], false),
    ];
    if wg_up {
        adapters.push(adapter("wg0", &["10.8.0.2"], &[], true));
    }
    let now = zendia_browser_core::downloads::current_unix_seconds();
    model.download_network = DownloadNetworkStatus {
        adapters,
        bound_interface: Some("wg0".to_string()),
        bound_interface_up: wg_up,
        reason: (!wg_up).then(|| "Network adapter `wg0` is not connected (kill switch active)".to_string()),
        learned_hosts: vec![
            ("dl.example.com".to_string(), 2, now + 5 * 3600),
            ("mirror.kernel.org".to_string(), 4, now + 40 * 60),
        ],
        last_dns_test: Some(NetworkTestOutcome {
            request_id: 1,
            running: false,
            ok: true,
            latency_ms: Some(23),
            detail: "example.com is 93.184.215.14, 2606:2800:21f:cb07:6820:80da:af6b:8b2c".to_string(),
        }),
        last_proxy_test: Some(NetworkTestOutcome {
            request_id: 2,
            running: false,
            ok: false,
            latency_ms: None,
            detail: "Cannot reach proxy `10.8.0.1:1080`: connection refused".to_string(),
        }),
        secret_location: "the system keychain".to_string(),
        archive_passwords: 3,
    };
}

fn initial_search_for_state(state_id: &str) -> String {
    match state_id {
        "search-results" => "sidebar".to_string(),
        "search-empty" => "nonexistent setting".to_string(),
        _ => String::new(),
    }
}

impl Component for SettingsSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let menu_state = try_use_menu_state();
        let dock_state = try_use_dock_state();
        let mut active_group = use_state(|| initial_group_for_state(&self.state_id));
        let mut search_query = use_state(|| initial_search_for_state(&self.state_id));
        let mut downloads_tab = use_state(|| initial_downloads_tab(&self.state_id));
        use_provide_context(|| DownloadsTabHint(downloads_tab));
        let location = use_state(|| "https://zendia.local/docs".to_string());
        let location_a11y_id = use_hook(AccessibilityId::new_unique);
        let mut applied_state = use_state(String::new);

        if *applied_state.peek() != self.state_id {
            applied_state.set(self.state_id.clone());
            let mut fixture = build_fixture_model(&self.state_id);
            fixture.theme = self.gallery_core.model().theme;
            self.gallery_core.stub().replace_model(fixture);
            active_group.set(initial_group_for_state(&self.state_id));
            search_query.set(initial_search_for_state(&self.state_id));
            downloads_tab.set(initial_downloads_tab(&self.state_id));
            if let Some(ms) = menu_state {
                ms.close_all();
            }
            if let Some(mut ds) = dock_state {
                match self.state_id.as_str() {
                    "service-down-agent" => {
                        ds.open_panels.set(vec![SidePanelId::new(AGENT_PANEL_ID)]);
                        ds.focused_panel.set(Some(SidePanelId::new(AGENT_PANEL_ID)));
                    }
                    "service-down-plugin" => {
                        ds.open_panels.set(vec![SidePanelId::new(SAMPLE_PLUGIN_PANEL_ID)]);
                        ds.focused_panel.set(Some(SidePanelId::new(SAMPLE_PLUGIN_PANEL_ID)));
                    }
                    _ => {
                        ds.open_panels.set(Vec::new());
                        ds.focused_panel.set(None);
                    }
                }
            }
        }

        let is_shell_state = matches!(
            self.state_id.as_str(),
            "ext-toolbar-normal" | "ext-toolbar-paused" | "service-down-agent" | "service-down-plugin"
        );

        if is_shell_state {
            let show_site_panel_preview = matches!(self.state_id.as_str(), "ext-toolbar-normal" | "ext-toolbar-paused");
            let (site_info, site_extensions) = {
                let model = core.model().read();
                (model.active_site_info(), model.site_extensions.clone())
            };

            let stage = rect()
                .width(Size::fill())
                .height(Size::fill())
                .child(PageArea::new(PaneMode::Placeholder))
                .maybe_child(show_site_panel_preview.then(|| {
                    rect()
                        .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                        .position(Position::new_absolute().top(14.0).right(18.0))
                        .child(SiteDataPanelCard::new(site_info, site_extensions))
                }));

            return rect()
                .width(Size::fill())
                .height(Size::fill())
                .padding(Gaps::new_all(12.0))
                .background(theme.color(ThemeRole::Surface))
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::fill())
                        .corner_radius(CornerRadius::new_all(12.0))
                        .overflow(Overflow::Clip)
                        .border(
                            Border::new()
                                .width(1.0)
                                .alignment(BorderAlignment::Inner)
                                .fill(theme.color(ThemeRole::BorderSubtle)),
                        )
                        .child(WindowShell::new(location, location_a11y_id, stage).interactive_window_controls(false)),
                );
        }

        rect()
            .width(Size::fill())
            .height(Size::fill())
            .child(SettingsView::new(active_group, search_query))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
