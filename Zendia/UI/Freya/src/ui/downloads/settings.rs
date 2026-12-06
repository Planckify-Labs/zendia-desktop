/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Settings -> Downloads: connections, proxy and DNS, the network adapter and kill switch, site rules, site logins,
//! and which page downloads Zendia takes. The core owns every value; these pages keep only drafts being typed.

use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::{FadeTransition, KitChip, KitSwitch, Pill, StaggeredRow, TextField};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsPalette, SettingsToggleRow, section_heading,
    settings_card, subsection_heading,
};
use crate::ui::theme::{ThemeRole, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::download_prefs::{
    CaptureKey, CaptureRules, DownloadNetworkStatus, NetworkTestOutcome, SiteLogin, SiteRule,
};
use zendia_download_protocol::{
    DnsConfigSpec, DnsMode, DnsProviderPreset, DnsTransport, ManualProxySpec, NetworkConfigSpec, ProxyMode,
    ProxyProtocol,
};
use zendia_module_api::ui::UiTone;

/// The pages of the Downloads group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DownloadsTab {
    General,
    Categories,
    Finished,
    Archives,
    Video,
    Helpers,
    Accounts,
    Automation,
    Connection,
    ProxyDns,
    Adapter,
    SiteRules,
    SiteLogins,
    Capture,
    Torrents,
    Feeds,
}

impl DownloadsTab {
    pub const ALL: [DownloadsTab; 16] = [
        Self::General,
        Self::Categories,
        Self::Finished,
        Self::Archives,
        Self::Video,
        Self::Helpers,
        Self::Accounts,
        Self::Automation,
        Self::Connection,
        Self::ProxyDns,
        Self::Adapter,
        Self::SiteRules,
        Self::SiteLogins,
        Self::Capture,
        Self::Torrents,
        Self::Feeds,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Categories => "Categories",
            Self::Finished => "When finished",
            Self::Archives => "Archives",
            Self::Video => "Video",
            Self::Helpers => "Helpers",
            Self::Accounts => "Accounts",
            Self::Automation => "Automation",
            Self::Connection => "Connection",
            Self::ProxyDns => "Proxy and DNS",
            Self::Adapter => "Network adapter",
            Self::SiteRules => "Site rules",
            Self::SiteLogins => "Site logins",
            Self::Capture => "Capture",
            Self::Torrents => "Torrents",
            Self::Feeds => "Feeds",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Categories => "categories",
            Self::Finished => "finished",
            Self::Archives => "archives",
            Self::Video => "video",
            Self::Helpers => "helpers",
            Self::Accounts => "accounts",
            Self::Automation => "automation",
            Self::Connection => "connection",
            Self::ProxyDns => "proxy-dns",
            Self::Adapter => "adapter",
            Self::SiteRules => "site-rules",
            Self::SiteLogins => "site-logins",
            Self::Capture => "capture",
            Self::Torrents => "torrents",
            Self::Feeds => "feeds",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }
}

/// Lets a host (the gallery) choose which Downloads page shows.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadsTabHint(pub State<DownloadsTab>);

/// The Downloads settings group.
#[derive(Clone, PartialEq)]
pub struct DownloadsSettingsGroup {
    pub initial_tab: DownloadsTab,
}

impl Default for DownloadsSettingsGroup {
    fn default() -> Self {
        Self {
            initial_tab: DownloadsTab::General,
        }
    }
}

impl Component for DownloadsSettingsGroup {
    fn render(&self) -> impl IntoElement {
        let hint = try_consume_context::<DownloadsTabHint>();
        let initial = hint.map(|h| *h.0.read()).unwrap_or(self.initial_tab);
        let mut tab = use_state(move || initial);
        let mut applied_initial = use_state(move || initial);
        if *applied_initial.peek() != initial {
            applied_initial.set(initial);
            tab.set(initial);
        }
        let current = *tab.read();
        // The page cross-fades and rises a little when the tab changes.
        let enter = use_animation_with_dependencies(&current, |conf, _| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            AnimNum::new(0.0, 1.0)
                .duration(motion::FLOAT_CONTENT_IN)
                .ease(Ease::Out)
                .function(motion::ease_out_fn())
        });
        let t = enter.get().value();

        let chips = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::wrap_spacing(6.0))
            .spacing(6.0)
            .children(
                DownloadsTab::ALL
                    .into_iter()
                    .map(|candidate| {
                        KitChip::new(candidate.label())
                            .selected(candidate == current)
                            .on_press(move |_| tab.set(candidate))
                            .key(format!("dl-tab-{}", candidate.id()))
                            .into_element()
                    })
                    .collect::<Vec<_>>(),
            );

        let body: Element = match current {
            DownloadsTab::General => super::general_settings::GeneralPage.into_element(),
            DownloadsTab::Categories => super::general_settings::CategoriesPage.into_element(),
            DownloadsTab::Finished => super::general_settings::FinishingPage.into_element(),
            DownloadsTab::Archives => super::archive_settings::ArchivesPage.into_element(),
            DownloadsTab::Video => super::video_settings::VideoPage.into_element(),
            DownloadsTab::Helpers => super::video_settings::HelpersPage.into_element(),
            DownloadsTab::Accounts => super::accounts_settings::AccountsPage.into_element(),
            DownloadsTab::Automation => super::automation_settings::AutomationPage.into_element(),
            DownloadsTab::Connection => ConnectionPage.into_element(),
            DownloadsTab::ProxyDns => ProxyDnsPage.into_element(),
            DownloadsTab::Adapter => AdapterPage.into_element(),
            DownloadsTab::SiteRules => SiteRulesPage.into_element(),
            DownloadsTab::SiteLogins => SiteLoginsPage.into_element(),
            DownloadsTab::Capture => CapturePage.into_element(),
            DownloadsTab::Torrents => super::torrent_settings::TorrentsPage.into_element(),
            DownloadsTab::Feeds => super::torrent_settings::FeedsPage.into_element(),
        };

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(section_heading(
                "Downloads",
                Some("How Zendia's download manager connects, which network it uses, and which downloads it takes."),
            ))
            .child(chips)
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(18.0)
                    .opacity(t)
                    .offset_y(motion::CONTENT_IN_Y * (1.0 - t))
                    .child(body),
            )
    }
}

fn commit_network(core: &CoreView, network: NetworkConfigSpec) {
    core.invoke_or_log(Command::DownloadPrefsSetNetwork {
        network: Box::new(network),
    });
}

/// A labelled text field row; `masked` draws dots (passwords).
pub(super) fn text_row(
    title: &str,
    description: Option<&str>,
    draft: State<String>,
    placeholder: &str,
    masked: bool,
    palette: SettingsPalette,
) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(12.0)
        .child(
            rect()
                .width(Size::flex(1.0))
                .spacing(2.0)
                .child(
                    label()
                        .text(title.to_string())
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::Text)),
                )
                .maybe_child(description.map(|d| {
                    label()
                        .text(d.to_string())
                        .font_size(11.5)
                        .color(theme.color(ThemeRole::TextMuted))
                })),
        )
        .child(text_input(draft, placeholder, masked, Size::px(260.0), palette))
        .into_element()
}

pub(super) fn text_input(
    draft: State<String>,
    placeholder: &str,
    masked: bool,
    width: Size,
    palette: SettingsPalette,
) -> Element {
    let theme = use_theme();
    rect()
        .width(width)
        .height(Size::px(32.0))
        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
        .corner_radius(CornerRadius::new_all(7.0))
        .background(palette.input_bg)
        .border(
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(palette.input_border),
        )
        .main_align(Alignment::center())
        .font_size(12.5)
        .child(
            TextField::new(draft)
                .placeholder(placeholder.to_string())
                .masked(masked)
                .width(Size::fill())
                .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
                .background(Color::TRANSPARENT)
                .focus_background(Color::TRANSPARENT)
                .color(theme.color(ThemeRole::Text))
                .placeholder_color(theme.color(ThemeRole::TextMuted)),
        )
        .into_element()
}

pub(super) fn note(text: impl Into<String>) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::fill())
        .padding(Gaps::new(2.0, 8.0, 2.0, 8.0))
        .child(
            label()
                .text(text.into())
                .font_size(11.5)
                .color(theme.color(ThemeRole::TextMuted)),
        )
        .into_element()
}

pub(super) fn buttons_row(buttons: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(4.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .main_align(Alignment::End)
        .spacing(8.0)
        .children(buttons)
        .into_element()
}

/// The outcome of a "Test" button: a pill that is muted while running, green or red after.
fn test_result(outcome: Option<&NetworkTestOutcome>) -> Element {
    let theme = use_theme();
    let Some(o) = outcome else {
        return rect().into_element();
    };
    let (tone, title) = if o.running {
        (UiTone::Neutral, "Testing…".to_string())
    } else if o.ok {
        (
            UiTone::Success,
            match o.latency_ms {
                Some(ms) => format!("Works · {ms} ms"),
                None => "Works".to_string(),
            },
        )
    } else {
        (UiTone::Danger, "Failed".to_string())
    };
    rect()
        .width(Size::fill())
        .padding(Gaps::new(2.0, 8.0, 4.0, 8.0))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .child(Pill::new(title).tone(tone))
        .maybe_child((!o.running).then(|| {
            label()
                .text(o.detail.clone())
                .font_size(11.5)
                .max_lines(2)
                .color(theme.color(ThemeRole::TextMuted))
        }))
        .into_element()
}

fn number_options(values: &[u64], current: u64, unit: &str) -> Vec<(String, String)> {
    let mut list: Vec<u64> = values.to_vec();
    if !list.contains(&current) {
        list.push(current);
        list.sort_unstable();
    }
    list.into_iter()
        .map(|v| (v.to_string(), format!("{v}{unit}")))
        .collect()
}

fn format_expiry(expires_at_unix: u64) -> String {
    let now = zendia_browser_core::downloads::current_unix_seconds();
    let left = expires_at_unix.saturating_sub(now);
    if left >= 3600 {
        format!("forgotten in {} h", left / 3600)
    } else {
        format!("forgotten in {} min", (left / 60).max(1))
    }
}

#[derive(Clone, PartialEq)]
struct ConnectionPage;

impl Component for ConnectionPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let (network, settings, status) = {
            let model = core.model().read();
            (
                model.download_prefs.network.clone(),
                model.settings.clone(),
                model.download_network.clone(),
            )
        };

        let core_conns = core.clone();
        let core_retries = core.clone();
        let core_stall = core.clone();
        let core_resume = core.clone();
        let core_mtime = core.clone();
        let core_ignore = core.clone();
        let core_passive = core.clone();
        let core_browser = core.clone();
        let net_browser = network.clone();
        let core_forget_all = core.clone();
        let core_refresh = core.clone();
        let (net_retries, net_stall, net_ignore, net_passive) =
            (network.clone(), network.clone(), network.clone(), network.clone());

        let host_rows: Vec<Element> = status
            .learned_hosts
            .iter()
            .enumerate()
            .map(|(i, (host, limit, expires))| {
                let core_forget = core.clone();
                let host_for_cmd = host.clone();
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("dl-host-{host}"))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(
                                label()
                                    .width(Size::flex(1.0))
                                    .text(host.clone())
                                    .font_size(12.5)
                                    .max_lines(1)
                                    .text_overflow(TextOverflow::Ellipsis)
                                    .color(theme.color(ThemeRole::Text)),
                            )
                            .child(Pill::new(format!(
                                "{limit} connection{}",
                                if *limit == 1 { "" } else { "s" }
                            )))
                            .child(
                                label()
                                    .text(format_expiry(*expires))
                                    .font_size(11.5)
                                    .color(theme.color(ThemeRole::TextMuted)),
                            )
                            .child(SettingsButton::new("Forget", move |_| {
                                core_forget.invoke_or_log(Command::DownloadHostLimitClear {
                                    host: Some(host_for_cmd.clone()),
                                });
                            })),
                    )
                    .into_element()
            })
            .collect();
        let has_hosts = !host_rows.is_empty();

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Connections", None),
                SettingsDropdownRow::new(
                    "Connections per download",
                    settings.downloads_default_connections.to_string(),
                    number_options(
                        &[1, 2, 4, 6, 8, 12, 16, 24, 32],
                        settings.downloads_default_connections as u64,
                        "",
                    ),
                    move |v: String| {
                        core_conns.invoke_or_log(Command::SettingsSet {
                            key: "downloads.default_connections".to_string(),
                            value: v,
                        });
                    },
                )
                .description("Each new download splits into up to this many parts fetched at once.")
                .key("dl-conns")
                .into_element(),
                SettingsDropdownRow::new(
                    "Retries before giving up",
                    network.max_auto_retries.to_string(),
                    number_options(&[0, 2, 4, 6, 10, 20], network.max_auto_retries as u64, ""),
                    move |v: String| {
                        let mut next = net_retries.clone();
                        next.max_auto_retries = v.parse().unwrap_or(4);
                        commit_network(&core_retries, next);
                    },
                )
                .description("Automatic retries when a server is busy or a connection drops.")
                .key("dl-retries")
                .into_element(),
                SettingsDropdownRow::new(
                    "Stalled connection timeout",
                    network.stall_timeout_secs.to_string(),
                    number_options(&[5, 10, 15, 30, 60], network.stall_timeout_secs, " s"),
                    move |v: String| {
                        let mut next = net_stall.clone();
                        next.stall_timeout_secs = v.parse().unwrap_or(10);
                        commit_network(&core_stall, next);
                    },
                )
                .description("A connection that receives nothing for this long is replaced.")
                .key("dl-stall")
                .into_element(),
            ]))
            .child(settings_card(vec![
                subsection_heading("Resuming", None),
                SettingsToggleRow::new(
                    "Resume unfinished downloads when Zendia starts",
                    settings.downloads_resume_on_start,
                    move |next: bool| {
                        core_resume.invoke_or_log(Command::SettingsSet {
                            key: "downloads.resume_on_start".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .key("dl-resume")
                .into_element(),
                SettingsToggleRow::new(
                    "Keep the server's file date",
                    settings.downloads_preserve_server_mtime,
                    move |next: bool| {
                        core_mtime.invoke_or_log(Command::SettingsSet {
                            key: "downloads.preserve_server_mtime".to_string(),
                            value: next.to_string(),
                        });
                    },
                )
                .description("Finished files get the date the server reports instead of the time they finished.")
                .key("dl-mtime")
                .into_element(),
                SettingsToggleRow::new(
                    "Resume even when the file's date changed",
                    network.ignore_mtime_on_resume,
                    move |next: bool| {
                        let mut n = net_ignore.clone();
                        n.ignore_mtime_on_resume = next;
                        commit_network(&core_ignore, n);
                    },
                )
                .description("Some servers touch file dates without changing the file. The overlap check still runs.")
                .key("dl-ignore-mtime")
                .into_element(),
                SettingsToggleRow::new("FTP passive mode", network.ftp_passive, move |next: bool| {
                    let mut n = net_passive.clone();
                    n.ftp_passive = next;
                    commit_network(&core_passive, n);
                })
                .description(
                    "Passive mode works through firewalls and proxies; active mode needs the server to connect back.",
                )
                .key("dl-ftp-passive")
                .into_element(),
                SettingsToggleRow::new(
                    "Retry through the browser when a bot check refuses",
                    network.browser_retry,
                    move |next: bool| {
                        let mut n = net_browser.clone();
                        n.browser_retry = next;
                        commit_network(&core_browser, n);
                    },
                )
                .description(
                    "Some sites only let real browsers through. Zendia then fetches the file once through the page, \
                     with its cookies.",
                )
                .key("dl-browser-retry")
                .into_element(),
            ]))
            .child(settings_card(
                [
                    vec![
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .child(rect().width(Size::flex(1.0)).child(subsection_heading(
                                "Learned connection limits",
                                Some("Servers that refused extra connections. Zendia uses fewer for a while."),
                            )))
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .spacing(8.0)
                                    .child(SettingsButton::new("Refresh", move |_| {
                                        core_refresh.invoke_or_log(Command::DownloadNetworkRefresh);
                                    }))
                                    .child(
                                        SettingsButton::new("Forget all", move |_| {
                                            core_forget_all
                                                .invoke_or_log(Command::DownloadHostLimitClear { host: None });
                                        })
                                        .disabled(!has_hosts),
                                    ),
                            )
                            .into_element(),
                    ],
                    if has_hosts {
                        host_rows
                    } else {
                        vec![note("No limits learned yet.")]
                    },
                ]
                .concat(),
            ))
    }
}

/// Which DNS choice the dropdown shows for `mode`.
fn dns_choice(mode: &DnsMode) -> &'static str {
    match mode {
        DnsMode::System => "system",
        DnsMode::Preset { preset, .. } => match preset {
            DnsProviderPreset::Cloudflare => "cloudflare",
            DnsProviderPreset::Google => "google",
            DnsProviderPreset::Quad9 => "quad9",
            DnsProviderPreset::AdGuard => "adguard",
            DnsProviderPreset::NextDns { .. } => "nextdns",
        },
        DnsMode::DoH { .. } => "doh",
        DnsMode::DoT { .. } => "dot",
        DnsMode::CustomPlainTcp { .. } => "tcp",
    }
}

pub(super) fn split_list(raw: &str) -> Vec<String> {
    raw.split([',', '\n', ' '])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Clone, PartialEq)]
struct ProxyDnsPage;

impl Component for ProxyDnsPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (network, status) = {
            let model = core.model().read();
            (model.download_prefs.network.clone(), model.download_network.clone())
        };

        // Drafts, refilled whenever the saved settings change.
        let mut host = use_state(String::new);
        let mut port = use_state(String::new);
        let mut user = use_state(String::new);
        let password = use_state(String::new);
        let mut no_proxy = use_state(String::new);
        let mut pac_url = use_state(String::new);
        let mut doh_url = use_state(String::new);
        let mut dot_servers = use_state(String::new);
        let mut dot_name = use_state(String::new);
        let mut tcp_servers = use_state(String::new);
        let mut nextdns_id = use_state(String::new);
        let proxy_target = use_state(|| "https://example.com/".to_string());
        let dns_target = use_state(|| "example.com".to_string());
        let mut synced = use_state(|| None::<NetworkConfigSpec>);
        if synced.peek().as_ref() != Some(&network) {
            synced.set(Some(network.clone()));
            host.set(network.manual_proxy.host.clone());
            port.set(network.manual_proxy.port.to_string());
            user.set(network.manual_proxy.username.clone().unwrap_or_default());
            no_proxy.set(network.manual_proxy.no_proxy.join(", "));
            if let ProxyMode::Pac { pac_url: url } = &network.proxy_mode {
                pac_url.set(url.clone());
            }
            match &network.dns.mode {
                DnsMode::DoH { url, .. } => doh_url.set(url.clone()),
                DnsMode::DoT { servers, tls_name } => {
                    dot_servers.set(servers.join(", "));
                    dot_name.set(tls_name.clone());
                }
                DnsMode::CustomPlainTcp { servers } => tcp_servers.set(servers.join(", ")),
                DnsMode::Preset {
                    preset: DnsProviderPreset::NextDns { config_id },
                    ..
                } => nextdns_id.set(config_id.clone()),
                _ => {}
            }
        }

        let mode_key = match &network.proxy_mode {
            ProxyMode::None => "none",
            ProxyMode::System => "system",
            ProxyMode::Manual => "manual",
            ProxyMode::Pac { .. } => "pac",
        };
        let is_manual = mode_key == "manual";
        let is_pac = mode_key == "pac";

        let core_mode = core.clone();
        let net_mode = network.clone();
        let on_mode = move |v: String| {
            let mut n = net_mode.clone();
            n.proxy_mode = match v.as_str() {
                "system" => ProxyMode::System,
                "manual" => ProxyMode::Manual,
                "pac" => ProxyMode::Pac {
                    pac_url: pac_url.peek().trim().to_string(),
                },
                _ => ProxyMode::None,
            };
            commit_network(&core_mode, n);
        };

        let core_protocol = core.clone();
        let net_protocol = network.clone();
        let core_resolve = core.clone();
        let net_resolve = network.clone();
        let core_save_manual = core.clone();
        let net_save_manual = network.clone();
        let save_manual = move |_| {
            let mut n = net_save_manual.clone();
            n.proxy_mode = ProxyMode::Manual;
            n.manual_proxy = ManualProxySpec {
                host: host.peek().trim().to_string(),
                port: port.peek().trim().parse().unwrap_or(n.manual_proxy.port),
                username: Some(user.peek().trim().to_string()).filter(|u| !u.is_empty()),
                password: None,
                no_proxy: split_list(&no_proxy.peek()),
                ..n.manual_proxy.clone()
            };
            commit_network(&core_save_manual, n);
            let pw = password.peek().clone();
            if !pw.is_empty() {
                core_save_manual.invoke_or_log(Command::DownloadPrefsSetProxyPassword { password: Some(pw) });
            }
        };
        let core_save_pac = core.clone();
        let net_save_pac = network.clone();
        let core_test_proxy = core.clone();

        let dns_key = dns_choice(&network.dns.mode);
        let is_preset = matches!(network.dns.mode, DnsMode::Preset { .. });
        let core_dns = core.clone();
        let net_dns = network.clone();
        let on_dns = move |v: String| {
            let mut n = net_dns.clone();
            let transport = match &n.dns.mode {
                DnsMode::Preset { transport, .. } => *transport,
                _ => DnsTransport::DoH,
            };
            let preset = |p| DnsMode::Preset { preset: p, transport };
            n.dns.mode = match v.as_str() {
                "cloudflare" => preset(DnsProviderPreset::Cloudflare),
                "google" => preset(DnsProviderPreset::Google),
                "quad9" => preset(DnsProviderPreset::Quad9),
                "adguard" => preset(DnsProviderPreset::AdGuard),
                "nextdns" => preset(DnsProviderPreset::NextDns {
                    config_id: nextdns_id.peek().trim().to_string(),
                }),
                "doh" => DnsMode::DoH {
                    url: Some(doh_url.peek().trim().to_string())
                        .filter(|u| !u.is_empty())
                        .unwrap_or_else(|| "https://cloudflare-dns.com/dns-query".to_string()),
                    bootstrap_ips: Vec::new(),
                },
                "dot" => DnsMode::DoT {
                    servers: split_list(&dot_servers.peek()),
                    tls_name: dot_name.peek().trim().to_string(),
                },
                "tcp" => DnsMode::CustomPlainTcp {
                    servers: split_list(&tcp_servers.peek()),
                },
                _ => DnsMode::System,
            };
            commit_network(&core_dns, n);
        };
        let core_transport = core.clone();
        let net_transport = network.clone();
        let core_fallback = core.clone();
        let net_fallback = network.clone();
        let core_save_dns = core.clone();
        let net_save_dns = network.clone();
        let core_test_dns = core.clone();

        let manual_section = FadeTransition::new(is_manual).key("dl-manual-proxy").child(
            rect()
                .width(Size::fill())
                .spacing(2.0)
                .child(
                    SettingsDropdownRow::new(
                        "Proxy type",
                        network.manual_proxy.protocol.as_str(),
                        [
                            ProxyProtocol::Http,
                            ProxyProtocol::Https,
                            ProxyProtocol::Socks4,
                            ProxyProtocol::Socks4a,
                            ProxyProtocol::Socks5,
                        ]
                        .into_iter()
                        .map(|p| (p.as_str().to_string(), p.label().to_string()))
                        .collect(),
                        move |v: String| {
                            let mut n = net_protocol.clone();
                            if let Some(p) = ProxyProtocol::from_name(&v) {
                                n.manual_proxy.protocol = p;
                                n.proxy_mode = ProxyMode::Manual;
                                commit_network(&core_protocol, n);
                            }
                        },
                    )
                    .key("dl-proxy-type"),
                )
                .child(text_row("Server", None, host, "127.0.0.1", false, palette))
                .child(text_row("Port", None, port, "1080", false, palette))
                .child(text_row(
                    "User name",
                    Some("Leave empty when the proxy has no login."),
                    user,
                    "",
                    false,
                    palette,
                ))
                .child(text_row(
                    "Password",
                    Some("Kept in the keychain, never in Zendia's settings file."),
                    password,
                    if network.manual_proxy.username.is_some() {
                        "Unchanged"
                    } else {
                        ""
                    },
                    true,
                    palette,
                ))
                .child(text_row(
                    "No proxy for",
                    Some("Hosts that connect directly, separated by commas (example.com, .lan, 10.0.0.0/8)."),
                    no_proxy,
                    "localhost, .lan",
                    false,
                    palette,
                ))
                .child(
                    SettingsToggleRow::new(
                        "Look names up through the proxy",
                        network.manual_proxy.resolve_dns_through_proxy,
                        move |next: bool| {
                            let mut n = net_resolve.clone();
                            n.manual_proxy.resolve_dns_through_proxy = next;
                            commit_network(&core_resolve, n);
                        },
                    )
                    .description("SOCKS4a and SOCKS5 resolve names on the proxy, so your DNS does not see them.")
                    .key("dl-proxy-dns"),
                )
                .child(buttons_row(vec![
                    SettingsButton::new("Save proxy", save_manual)
                        .primary(true)
                        .into_element(),
                ])),
        );

        let pac_section = FadeTransition::new(is_pac).key("dl-pac").child(
            rect()
                .width(Size::fill())
                .child(text_row(
                    "Script address",
                    Some("A PAC file that picks a proxy per address (FindProxyForURL)."),
                    pac_url,
                    "http://wpad/wpad.dat",
                    false,
                    palette,
                ))
                .child(buttons_row(vec![
                    SettingsButton::new("Save script address", move |_| {
                        let mut n = net_save_pac.clone();
                        n.proxy_mode = ProxyMode::Pac {
                            pac_url: pac_url.peek().trim().to_string(),
                        };
                        commit_network(&core_save_pac, n);
                    })
                    .primary(true)
                    .into_element(),
                ])),
        );

        let custom_dns: Element = match dns_key {
            "doh" => text_row(
                "DNS over HTTPS address",
                None,
                doh_url,
                "https://dns.example/dns-query",
                false,
                palette,
            ),
            "dot" => rect()
                .width(Size::fill())
                .child(text_row(
                    "Servers",
                    Some("IP addresses, separated by commas."),
                    dot_servers,
                    "9.9.9.9",
                    false,
                    palette,
                ))
                .child(text_row(
                    "Server name",
                    Some("The name on the server's certificate."),
                    dot_name,
                    "dns.quad9.net",
                    false,
                    palette,
                ))
                .into_element(),
            "tcp" => text_row(
                "Servers",
                Some("IP addresses (and ports), separated by commas."),
                tcp_servers,
                "192.168.1.1, 10.0.0.1:5353",
                false,
                palette,
            ),
            "nextdns" => text_row("NextDNS configuration ID", None, nextdns_id, "abc123", false, palette),
            _ => rect().into_element(),
        };
        let has_custom_fields = matches!(dns_key, "doh" | "dot" | "tcp" | "nextdns");

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Proxy", None),
                SettingsChoiceRow::new(
                    "Connect through",
                    mode_key,
                    vec![
                        ("none".to_string(), "No proxy".to_string()),
                        ("system".to_string(), "System proxy".to_string()),
                        ("manual".to_string(), "This proxy".to_string()),
                        ("pac".to_string(), "Proxy script".to_string()),
                    ],
                    on_mode,
                )
                .description("Site rules can still choose their own proxy, or none.")
                .key("dl-proxy-mode")
                .into_element(),
                manual_section.into_element(),
                pac_section.into_element(),
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(4.0, 8.0, 0.0, 8.0))
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text("Test with")
                            .font_size(13.0)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(text_input(
                        proxy_target,
                        "https://example.com/",
                        false,
                        Size::px(220.0),
                        palette,
                    ))
                    .child(SettingsButton::new("Test proxy", move |_| {
                        core_test_proxy.invoke_or_log(Command::DownloadNetworkTest {
                            dns: false,
                            target: Some(proxy_target.peek().trim().to_string()).filter(|t| !t.is_empty()),
                        });
                    }))
                    .into_element(),
                test_result(status.last_proxy_test.as_ref()),
            ]))
            .child(settings_card(vec![
                subsection_heading("DNS", None),
                SettingsDropdownRow::new(
                    "Look names up with",
                    dns_key,
                    vec![
                        ("system".to_string(), "The system's DNS".to_string()),
                        ("cloudflare".to_string(), "Cloudflare".to_string()),
                        ("google".to_string(), "Google".to_string()),
                        ("quad9".to_string(), "Quad9".to_string()),
                        ("adguard".to_string(), "AdGuard".to_string()),
                        ("nextdns".to_string(), "NextDNS".to_string()),
                        ("doh".to_string(), "My DNS over HTTPS server".to_string()),
                        ("dot".to_string(), "My DNS over TLS server".to_string()),
                        ("tcp".to_string(), "My DNS server".to_string()),
                    ],
                    on_dns,
                )
                .description("Encrypted DNS keeps the names you download from away from your network.")
                .key("dl-dns")
                .into_element(),
                FadeTransition::new(is_preset)
                    .key("dl-dns-transport")
                    .child(
                        SettingsChoiceRow::new(
                            "Encryption",
                            match &network.dns.mode {
                                DnsMode::Preset {
                                    transport: DnsTransport::DoT,
                                    ..
                                } => "dot",
                                _ => "doh",
                            },
                            vec![
                                ("doh".to_string(), "HTTPS".to_string()),
                                ("dot".to_string(), "TLS".to_string()),
                            ],
                            move |v: String| {
                                let mut n = net_transport.clone();
                                if let DnsMode::Preset { transport, .. } = &mut n.dns.mode {
                                    *transport = if v == "dot" {
                                        DnsTransport::DoT
                                    } else {
                                        DnsTransport::DoH
                                    };
                                }
                                commit_network(&core_transport, n);
                            },
                        )
                        .key("dl-dns-transport-row"),
                    )
                    .into_element(),
                custom_dns,
                FadeTransition::new(has_custom_fields)
                    .key("dl-dns-save")
                    .child(buttons_row(vec![
                        SettingsButton::new("Save DNS server", move |_| {
                            let mut n = net_save_dns.clone();
                            n.dns.mode = match &n.dns.mode {
                                DnsMode::DoH { bootstrap_ips, .. } => DnsMode::DoH {
                                    url: doh_url.peek().trim().to_string(),
                                    bootstrap_ips: bootstrap_ips.clone(),
                                },
                                DnsMode::DoT { .. } => DnsMode::DoT {
                                    servers: split_list(&dot_servers.peek()),
                                    tls_name: dot_name.peek().trim().to_string(),
                                },
                                DnsMode::CustomPlainTcp { .. } => DnsMode::CustomPlainTcp {
                                    servers: split_list(&tcp_servers.peek()),
                                },
                                DnsMode::Preset {
                                    preset: DnsProviderPreset::NextDns { .. },
                                    transport,
                                } => DnsMode::Preset {
                                    preset: DnsProviderPreset::NextDns {
                                        config_id: nextdns_id.peek().trim().to_string(),
                                    },
                                    transport: *transport,
                                },
                                other => other.clone(),
                            };
                            commit_network(&core_save_dns, n);
                        })
                        .primary(true)
                        .into_element(),
                    ]))
                    .into_element(),
                SettingsToggleRow::new(
                    "Use the system's DNS when this server cannot be reached",
                    network.dns.fallback_to_system,
                    move |next: bool| {
                        let mut n = net_fallback.clone();
                        n.dns = DnsConfigSpec {
                            fallback_to_system: next,
                            ..n.dns.clone()
                        };
                        commit_network(&core_fallback, n);
                    },
                )
                .description("A name that does not exist never falls back, so the answer cannot be swapped.")
                .key("dl-dns-fallback")
                .into_element(),
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(4.0, 8.0, 0.0, 8.0))
                    .spacing(8.0)
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text("Look up")
                            .font_size(13.0)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .child(text_input(dns_target, "example.com", false, Size::px(220.0), palette))
                    .child(SettingsButton::new("Test DNS", move |_| {
                        core_test_dns.invoke_or_log(Command::DownloadNetworkTest {
                            dns: true,
                            target: Some(dns_target.peek().trim().to_string()).filter(|t| !t.is_empty()),
                        });
                    }))
                    .into_element(),
                test_result(status.last_dns_test.as_ref()),
            ]))
    }
}

#[derive(Clone, PartialEq)]
struct AdapterPage;

impl Component for AdapterPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (network, status): (NetworkConfigSpec, DownloadNetworkStatus) = {
            let model = core.model().read();
            (model.download_prefs.network.clone(), model.download_network.clone())
        };
        let core_on_open = core.clone();
        use_hook(move || {
            core_on_open.invoke_or_log(Command::DownloadNetworkRefresh);
        });

        let selected = network.bound_interface.clone();
        let mut rows: Vec<Element> = Vec::new();
        let any_row = adapter_row(
            0,
            "Any adapter",
            "Use the system's route, whatever it is.",
            None,
            selected.is_none(),
            palette,
            {
                let core = core.clone();
                let net = network.clone();
                move || {
                    let mut n = net.clone();
                    n.bound_interface = None;
                    commit_network(&core, n);
                }
            },
        );
        rows.push(any_row);
        let mut names: Vec<&String> = Vec::new();
        for (i, adapter) in status.adapters.iter().filter(|a| !a.is_loopback).enumerate() {
            names.push(&adapter.name);
            let addresses = adapter
                .ipv4
                .iter()
                .chain(adapter.ipv6.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join("  ");
            let core_pick = core.clone();
            let net_pick = network.clone();
            let name = adapter.name.clone();
            rows.push(adapter_row(
                i + 1,
                &adapter.name,
                if addresses.is_empty() { "No address" } else { &addresses },
                Some(adapter.is_up),
                selected.as_deref() == Some(adapter.name.as_str()),
                palette,
                move || {
                    let mut n = net_pick.clone();
                    n.bound_interface = Some(name.clone());
                    commit_network(&core_pick, n);
                },
            ));
        }
        // A bound adapter that is gone still shows, so it can be changed.
        if let Some(bound) = selected.as_ref().filter(|b| !names.iter().any(|n| n == b)) {
            rows.push(adapter_row(
                rows.len(),
                bound,
                "Not connected",
                Some(false),
                true,
                palette,
                || {},
            ));
        }

        let core_kill = core.clone();
        let net_kill = network.clone();
        let core_refresh = core.clone();
        let warning = (selected.is_some() && !status.bound_interface_up).then(|| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new(10.0, 12.0, 10.0, 12.0))
                .corner_radius(CornerRadius::new_all(8.0))
                .background(theme.color(ThemeRole::Danger).with_a(36))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .child(Pill::new("Paused").tone(UiTone::Danger))
                .child(
                    label()
                        .text(
                            status
                                .reason
                                .clone()
                                .unwrap_or_else(|| "The chosen adapter is not connected.".to_string()),
                        )
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Text)),
                )
        });

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .maybe_child(warning)
            .child(settings_card(
                [
                    vec![
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .child(rect().width(Size::flex(1.0)).child(subsection_heading(
                                "Download through",
                                Some("Bind every download to one network adapter, such as your VPN."),
                            )))
                            .child(SettingsButton::new("Refresh", move |_| {
                                core_refresh.invoke_or_log(Command::DownloadNetworkRefresh);
                            }))
                            .into_element(),
                    ],
                    rows,
                ]
                .concat(),
            ))
            .child(settings_card(vec![
                SettingsToggleRow::new("Kill switch", network.kill_switch, move |next: bool| {
                    let mut n = net_kill.clone();
                    n.kill_switch = next;
                    commit_network(&core_kill, n);
                })
                .description(
                    "If the chosen adapter goes away, downloads pause instead of continuing over another network, \
                     and start again when it is back.",
                )
                .key("dl-kill-switch")
                .into_element(),
            ]))
    }
}

fn adapter_row(
    index: usize,
    title: &str,
    detail: &str,
    up: Option<bool>,
    selected: bool,
    palette: SettingsPalette,
    on_pick: impl Fn() + 'static,
) -> Element {
    let theme = use_theme();
    let accent = theme.color(ThemeRole::Accent);
    let ring = if selected {
        accent
    } else {
        theme.color(ThemeRole::Border)
    };
    StaggeredRow::new(index)
        .animate_on_mount(true)
        .key(format!("dl-adapter-{title}"))
        .child(
            crate::ui::kit::PressWrap::new(Corners::Fixed(8.0))
                .width(Size::fill())
                // Lifts into glass while pressed, sized to the row (LiquidGlassEverywhere.md).
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(8.0, 10.0, 8.0, 10.0))
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(if selected {
                            palette.selected_pill_bg
                        } else {
                            Color::TRANSPARENT
                        })
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .on_press(move |_| on_pick())
                        .child(
                            rect()
                                .width(Size::px(16.0))
                                .height(Size::px(16.0))
                                .corner_radius(CornerRadius::new_all(8.0))
                                .border(Border::new().width(1.5).alignment(BorderAlignment::Inner).fill(ring))
                                .main_align(Alignment::center())
                                .cross_align(Alignment::center())
                                .maybe_child(selected.then(|| {
                                    rect()
                                        .width(Size::px(8.0))
                                        .height(Size::px(8.0))
                                        .corner_radius(CornerRadius::new_all(4.0))
                                        .background(accent)
                                })),
                        )
                        .child(
                            rect()
                                .width(Size::flex(1.0))
                                .spacing(2.0)
                                .child(
                                    label()
                                        .text(title.to_string())
                                        .font_size(13.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(theme.color(ThemeRole::Text)),
                                )
                                .child(
                                    label()
                                        .text(detail.to_string())
                                        .font_size(11.5)
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis)
                                        .color(theme.color(ThemeRole::TextMuted)),
                                ),
                        )
                        .maybe_child(up.map(|is_up| {
                            if is_up {
                                Pill::new("Up").tone(UiTone::Success)
                            } else {
                                Pill::new("Down").tone(UiTone::Danger)
                            }
                        })),
                ),
        )
        .into_element()
}

/// The header lines a site rule sends, one `Name: value` per line.
fn headers_to_text(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(k, v)| format!("{k}: {v}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn headers_from_text(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (k, v) = line.split_once(':')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
        })
        .collect()
}

fn rule_badges(rule: &SiteRule) -> Vec<String> {
    let mut out = Vec::new();
    if rule.user_agent.as_deref().is_some_and(|u| !u.is_empty()) {
        out.push("User-Agent".to_string());
    }
    if !rule.headers.is_empty() {
        out.push(format!(
            "{} header{}",
            rule.headers.len(),
            if rule.headers.len() == 1 { "" } else { "s" }
        ));
    }
    if let Some(c) = rule.max_connections {
        out.push(format!("{c} conn."));
    }
    if let Some(p) = rule.proxy.as_deref().filter(|p| !p.is_empty()) {
        out.push(if p.eq_ignore_ascii_case("direct") {
            "No proxy".to_string()
        } else {
            "Proxy".to_string()
        });
    }
    if let Some(a) = rule.adapter.as_deref().filter(|a| !a.is_empty()) {
        out.push(a.to_string());
    }
    if rule.browser_like {
        out.push("Browser retry".to_string());
    }
    out
}

#[derive(Clone, PartialEq)]
struct SiteRulesPage;

impl Component for SiteRulesPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (rules, adapters) = {
            let model = core.model().read();
            (
                model.download_prefs.site_rules.clone(),
                model
                    .download_network
                    .adapters
                    .iter()
                    .filter(|a| !a.is_loopback)
                    .map(|a| a.name.clone())
                    .collect::<Vec<_>>(),
            )
        };
        let mut editing = use_state(|| None::<u64>);
        let mut pattern = use_state(String::new);
        let mut user_agent = use_state(String::new);
        let mut headers = use_state(String::new);
        let mut connections = use_state(String::new);
        let mut proxy = use_state(String::new);
        let mut adapter = use_state(String::new);
        let mut browser_like = use_state(|| false);
        let mut enabled = use_state(|| true);

        let mut open_editor = move |rule: Option<SiteRule>| {
            let r = rule.unwrap_or(SiteRule {
                enabled: true,
                ..SiteRule::default()
            });
            editing.set(Some(r.id));
            pattern.set(r.pattern.clone());
            user_agent.set(r.user_agent.clone().unwrap_or_default());
            headers.set(headers_to_text(&r.headers));
            connections.set(r.max_connections.map(|c| c.to_string()).unwrap_or_default());
            proxy.set(r.proxy.clone().unwrap_or_default());
            adapter.set(r.adapter.clone().unwrap_or_default());
            browser_like.set(r.browser_like);
            enabled.set(r.enabled);
        };

        let rows: Vec<Element> = rules
            .iter()
            .enumerate()
            .map(|(i, rule)| {
                let core_toggle = core.clone();
                let core_remove = core.clone();
                let rule_toggle = rule.clone();
                let rule_edit = rule.clone();
                let id = rule.id;
                let badges = rule_badges(rule);
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("dl-rule-{id}"))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(KitSwitch::new(rule.enabled).on_toggle(move |next: bool| {
                                let mut r = rule_toggle.clone();
                                r.enabled = next;
                                core_toggle.invoke_or_log(Command::DownloadSiteRuleSave { rule: Box::new(r) });
                            }))
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(4.0)
                                    .child(
                                        label()
                                            .text(rule.pattern.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(theme.color(if rule.enabled {
                                                ThemeRole::Text
                                            } else {
                                                ThemeRole::TextMuted
                                            })),
                                    )
                                    .child(
                                        rect().direction(Direction::Horizontal).spacing(4.0).children(
                                            badges
                                                .into_iter()
                                                .map(|b| Pill::new(b).into_element())
                                                .collect::<Vec<_>>(),
                                        ),
                                    ),
                            )
                            .child(SettingsButton::new("Edit", move |_| {
                                open_editor(Some(rule_edit.clone()))
                            }))
                            .child(
                                SettingsButton::new("Delete", move |_| {
                                    core_remove.invoke_or_log(Command::DownloadSiteRuleRemove { id });
                                })
                                .danger(true),
                            ),
                    )
                    .into_element()
            })
            .collect();
        let empty = rows.is_empty();

        let editor_open = editing.read().is_some();
        let core_save = core.clone();
        let save = move |_| {
            let Some(id) = *editing.peek() else {
                return;
            };
            let rule = SiteRule {
                id,
                pattern: pattern.peek().trim().to_string(),
                enabled: *enabled.peek(),
                user_agent: Some(user_agent.peek().trim().to_string()).filter(|s| !s.is_empty()),
                headers: headers_from_text(&headers.peek()),
                max_connections: connections.peek().trim().parse::<u32>().ok().filter(|&c| c > 0),
                proxy: Some(proxy.peek().trim().to_string()).filter(|s| !s.is_empty()),
                browser_like: *browser_like.peek(),
                adapter: Some(adapter.peek().trim().to_string()).filter(|s| !s.is_empty()),
            };
            if core_save.invoke_or_log(Command::DownloadSiteRuleSave { rule: Box::new(rule) }) {
                editing.set(None);
            }
        };
        let mut adapter_options = vec![(String::new(), "Downloads' adapter setting".to_string())];
        adapter_options.extend(adapters.iter().map(|a| (a.clone(), a.clone())));
        let connection_options = std::iter::once((String::new(), "Default".to_string()))
            .chain(
                [1u32, 2, 4, 8, 16, 32]
                    .into_iter()
                    .map(|c| (c.to_string(), c.to_string())),
            )
            .collect::<Vec<_>>();

        let editor = FadeTransition::new(editor_open).key("dl-rule-editor").child(settings_card(vec![
            subsection_heading(
                if editing.read().is_some_and(|id| id == 0) {
                    "New site rule"
                } else {
                    "Edit site rule"
                },
                None,
            ),
            text_row(
                "Sites",
                Some("example.com covers its subdomains; *.example.com only them; a full address with * matches addresses."),
                pattern,
                "example.com",
                false,
                palette,
            ),
            text_row("User-Agent", Some("Empty sends the browser's own."), user_agent, "", false, palette),
            rect()
                .width(Size::fill())
                .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                .spacing(6.0)
                .child(
                    label()
                        .text("Extra headers, one Name: value per line")
                        .font_size(13.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(theme.color(ThemeRole::Text)),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(72.0))
                        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
                        .corner_radius(CornerRadius::new_all(7.0))
                        .background(palette.input_bg)
                        .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(palette.input_border))
                        .font_size(12.5)
                        .child(
                            TextField::new(headers)
                                .multiline(true)
                                .placeholder("Authorization: Bearer …")
                                .width(Size::fill())
                                .height(Size::fill())
                                .background(Color::TRANSPARENT)
                                .focus_background(Color::TRANSPARENT)
                                .color(theme.color(ThemeRole::Text))
                                .placeholder_color(theme.color(ThemeRole::TextMuted)),
                        ),
                )
                .into_element(),
            SettingsDropdownRow::new("Connections", connections.read().clone(), connection_options, move |v: String| {
                connections.set(v)
            })
            .description("Fewer connections for sites that limit them.")
            .key("dl-rule-conns")
            .into_element(),
            text_row(
                "Proxy",
                Some("socks5://host:port, http://host:port, direct for none, or empty for the global proxy."),
                proxy,
                "",
                false,
                palette,
            ),
            SettingsDropdownRow::new("Network adapter", adapter.read().clone(), adapter_options, move |v: String| {
                adapter.set(v)
            })
            .key("dl-rule-adapter")
            .into_element(),
            SettingsToggleRow::new("Retry through the browser when the site's bot check refuses", *browser_like.read(), move |next: bool| {
                browser_like.set(next)
            })
            .description("The file is fetched once by Zendia's own web engine, with this site's cookies.")
            .key("dl-rule-browser")
            .into_element(),
            buttons_row(vec![
                SettingsButton::new("Cancel", move |_| editing.set(None)).into_element(),
                SettingsButton::new("Save rule", save).primary(true).into_element(),
            ]),
        ]));

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(
                [
                    vec![
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .child(rect().width(Size::flex(1.0)).child(subsection_heading(
                                "Site rules",
                                Some("Settings for downloads from particular sites. The most specific rule wins."),
                            )))
                            .child(SettingsButton::new("Add rule", move |_| open_editor(None)).primary(true))
                            .into_element(),
                    ],
                    if empty { vec![note("No site rules yet.")] } else { rows },
                ]
                .concat(),
            ))
            .child(editor)
    }
}

#[derive(Clone, PartialEq)]
struct SiteLoginsPage;

impl Component for SiteLoginsPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (logins, location) = {
            let model = core.model().read();
            (
                model.download_prefs.site_logins.clone(),
                model.download_network.secret_location.clone(),
            )
        };
        let mut editing = use_state(|| None::<(u64, bool)>);
        let mut pattern = use_state(String::new);
        let mut username = use_state(String::new);
        let mut password = use_state(String::new);
        let mut open_editor = move |login: Option<SiteLogin>| {
            let l = login.unwrap_or_default();
            editing.set(Some((l.id, l.has_password)));
            pattern.set(l.pattern.clone());
            username.set(l.username.clone());
            password.set(String::new());
        };

        let rows: Vec<Element> = logins
            .iter()
            .enumerate()
            .map(|(i, login)| {
                let core_remove = core.clone();
                let edit = login.clone();
                let id = login.id;
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("dl-login-{id}"))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(2.0)
                                    .child(
                                        label()
                                            .text(login.pattern.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .child(
                                        label()
                                            .text(login.username.clone())
                                            .font_size(11.5)
                                            .color(theme.color(ThemeRole::TextMuted)),
                                    ),
                            )
                            .child(if login.has_password {
                                Pill::new("Password saved").tone(UiTone::Success)
                            } else {
                                Pill::new("No password")
                            })
                            .child(SettingsButton::new("Edit", move |_| open_editor(Some(edit.clone()))))
                            .child(
                                SettingsButton::new("Delete", move |_| {
                                    core_remove.invoke_or_log(Command::DownloadSiteLoginRemove { id });
                                })
                                .danger(true),
                            ),
                    )
                    .into_element()
            })
            .collect();
        let empty = rows.is_empty();

        let editor_state = *editing.read();
        let core_save = core.clone();
        let save = move |_| {
            let Some((id, _)) = *editing.peek() else {
                return;
            };
            let login = SiteLogin {
                id,
                pattern: pattern.peek().trim().to_string(),
                username: username.peek().trim().to_string(),
                has_password: false,
            };
            let pw = password.peek().clone();
            let saved = core_save.invoke_or_log(Command::DownloadSiteLoginSave {
                login: Box::new(login),
                password: (!pw.is_empty()).then_some(pw),
            });
            if saved {
                password.set(String::new());
                editing.set(None);
            }
        };

        let editor = FadeTransition::new(editor_state.is_some())
            .key("dl-login-editor")
            .child(settings_card(vec![
                subsection_heading(
                    if editor_state.is_some_and(|(id, _)| id == 0) {
                        "New site login"
                    } else {
                        "Edit site login"
                    },
                    None,
                ),
                text_row(
                    "Sites",
                    Some(
                        "A host (covers subdomains), *.host, or an address pattern such as ftp://files.example.org/*.",
                    ),
                    pattern,
                    "files.example.org",
                    false,
                    palette,
                ),
                text_row("User name", None, username, "", false, palette),
                text_row(
                    "Password",
                    Some("Sent only to matching sites, and only for the download that needs it."),
                    password,
                    if editor_state.is_some_and(|(_, has)| has) {
                        "Unchanged"
                    } else {
                        ""
                    },
                    true,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Cancel", move |_| editing.set(None)).into_element(),
                    SettingsButton::new("Save login", save).primary(true).into_element(),
                ]),
            ]));

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(
                [
                    vec![
                        rect()
                            .width(Size::fill())
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .child(rect().width(Size::flex(1.0)).child(subsection_heading(
                                "Site logins",
                                Some("User names and passwords for web sites (Basic and Digest sign-in) and FTP servers."),
                            )))
                            .child(SettingsButton::new("Add login", move |_| open_editor(None)).primary(true))
                            .into_element(),
                    ],
                    if empty {
                        vec![note("No site logins yet.")]
                    } else {
                        rows
                    },
                    vec![note(if location.is_empty() {
                        "Passwords are kept in the system keychain when one is available.".to_string()
                    } else {
                        format!("Passwords are kept in {location}.")
                    })],
                ]
                .concat(),
            ))
            .child(editor)
    }
}

fn key_options() -> Vec<(String, String)> {
    CaptureKey::ALL
        .into_iter()
        .map(|k| (format!("{k:?}"), k.label().to_string()))
        .collect()
}

fn key_from_option(v: &str) -> CaptureKey {
    CaptureKey::ALL
        .into_iter()
        .find(|k| format!("{k:?}") == v)
        .unwrap_or_default()
}

#[derive(Clone, PartialEq)]
struct CapturePage;

impl Component for CapturePage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (capture, glance_alt) = {
            let model = core.model().read();
            (
                model.download_prefs.capture.clone(),
                model.settings.glance_enabled && model.settings.glance_trigger.as_str() == "alt",
            )
        };
        let mut always = use_state(String::new);
        let mut never = use_state(String::new);
        let mut sites = use_state(String::new);
        let mut min_mb = use_state(String::new);
        let mut synced = use_state(|| None::<CaptureRules>);
        if synced.peek().as_ref() != Some(&capture) {
            synced.set(Some(capture.clone()));
            always.set(capture.always_extensions.join(", "));
            never.set(capture.never_extensions.join(", "));
            sites.set(capture.never_sites.join(", "));
            min_mb.set(
                capture
                    .min_size_bytes
                    .map(|b| format!("{}", (b as f64 / 1_000_000.0 * 100.0).round() / 100.0))
                    .unwrap_or_default(),
            );
        }
        let commit = {
            let core = core.clone();
            move |rules: CaptureRules| {
                core.invoke_or_log(Command::DownloadPrefsSetCapture {
                    capture: Box::new(rules),
                });
            }
        };
        let (c1, c2, c3, c4, c5) = (commit.clone(), commit.clone(), commit.clone(), commit.clone(), commit);
        let (r1, r2, r3, r4, r5) = (
            capture.clone(),
            capture.clone(),
            capture.clone(),
            capture.clone(),
            capture.clone(),
        );
        let keys_clash = capture.force_key != CaptureKey::None && capture.force_key == capture.skip_key;
        let alt_clash = glance_alt && (capture.force_key == CaptureKey::Alt || capture.skip_key == CaptureKey::Alt);

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Downloads from pages", None),
                SettingsToggleRow::new(
                    "Let Zendia's download manager take page downloads",
                    capture.enabled,
                    move |next: bool| {
                        let mut r = r1.clone();
                        r.enabled = next;
                        c1(r);
                    },
                )
                .description("Off leaves every page download to the browser; the force key still works.")
                .key("dl-capture-enabled")
                .into_element(),
                SettingsToggleRow::new(
                    "Also take files the browser can show",
                    capture.capture_viewable,
                    move |next: bool| {
                        let mut r = r2.clone();
                        r.capture_viewable = next;
                        c2(r);
                    },
                )
                .description("Pictures, PDF and text the browser would open itself when they arrive as downloads.")
                .key("dl-capture-viewable")
                .into_element(),
            ]))
            .child(settings_card(vec![
                subsection_heading("Types, sites and sizes", None),
                text_row(
                    "Always take",
                    Some("Extensions taken even when they are a type the browser shows."),
                    always,
                    "pdf, svg",
                    false,
                    palette,
                ),
                text_row(
                    "Never take",
                    Some("Extensions left to the browser."),
                    never,
                    "exe, msi",
                    false,
                    palette,
                ),
                text_row(
                    "Never from these sites",
                    Some("Sites whose downloads stay with the browser."),
                    sites,
                    "intranet.example",
                    false,
                    palette,
                ),
                text_row(
                    "Smallest file to take (MB)",
                    Some("Smaller files stay with the browser. Empty takes every size."),
                    min_mb,
                    "",
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Save", move |_| {
                        let mut r = r3.clone();
                        r.always_extensions = split_list(&always.peek());
                        r.never_extensions = split_list(&never.peek());
                        r.never_sites = split_list(&sites.peek());
                        r.min_size_bytes = min_mb
                            .peek()
                            .trim()
                            .replace(',', ".")
                            .parse::<f64>()
                            .ok()
                            .filter(|v| *v > 0.0)
                            .map(|v| (v * 1_000_000.0) as u64);
                        c3(r);
                    })
                    .primary(true)
                    .into_element(),
                ]),
            ]))
            .child(settings_card(vec![
                subsection_heading("Keys on a link click", None),
                SettingsDropdownRow::new(
                    "Download with Zendia",
                    format!("{:?}", capture.force_key),
                    key_options(),
                    move |v: String| {
                        let mut r = r4.clone();
                        r.force_key = key_from_option(&v);
                        c4(r);
                    },
                )
                .description("Clicking a link with these keys downloads it with the download manager.")
                .key("dl-force-key")
                .into_element(),
                SettingsDropdownRow::new(
                    "Leave to the browser",
                    format!("{:?}", capture.skip_key),
                    key_options(),
                    move |v: String| {
                        let mut r = r5.clone();
                        r.skip_key = key_from_option(&v);
                        c5(r);
                    },
                )
                .description("Clicking a link with these keys lets the browser download it itself.")
                .key("dl-skip-key")
                .into_element(),
                if keys_clash {
                    note("Both choices use the same keys; the download manager wins.")
                } else if alt_clash {
                    note("Alt alone also opens links in Glance, so Glance wins on those clicks.")
                } else {
                    rect().into_element()
                },
            ]))
    }
}
