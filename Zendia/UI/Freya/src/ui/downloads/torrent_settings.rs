// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Settings -> Downloads -> Torrents (the session: ports, discovery, limits, trackers, blocklist, seeding) and Feeds
//! (RSS feeds, their items, the rules that take items, and what the rules took). The core owns every value.

use super::settings::{buttons_row, note, split_list, text_row};
use crate::ui::core_view::use_core;
use crate::ui::kit::{FadeTransition, KitSwitch, Pill, StaggeredRow};
use crate::ui::settings::controls::{
    SettingsButton, SettingsChoiceRow, SettingsDropdownRow, SettingsPalette, SettingsToggleRow, settings_card,
    subsection_heading,
};
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::current_unix_seconds;
use zendia_browser_core::downloads::rss::{RssFeed, RssRule};
use zendia_download_protocol::torrent::{SeedLimitAction, TorrentSettings, TrackerPolicy};
use zendia_module_api::ui::UiTone;

fn kib(bps: Option<u32>) -> String {
    bps.map(|b| (b / 1024).to_string()).unwrap_or_default()
}

fn parse_kib(text: &str) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|v| *v > 0)
        .map(|v| v.saturating_mul(1024))
}

fn ago(now: u64, then: u64) -> String {
    let secs = now.saturating_sub(then);
    match secs {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{} min ago", secs / 60),
        3600..=86_399 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct TorrentsPage;

impl Component for TorrentsPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let (settings, session) = {
            let model = core.model().read();
            (model.download_prefs.torrents.clone(), model.torrent_session.clone())
        };
        let mut port = use_state(String::new);
        let mut down = use_state(String::new);
        let mut up = use_state(String::new);
        let mut ratio = use_state(String::new);
        let mut seed_mins = use_state(String::new);
        let mut trackers = use_state(String::new);
        let mut public_url = use_state(String::new);
        let mut blocklist_url = use_state(String::new);
        let mut synced = use_state(|| None::<TorrentSettings>);
        if synced.peek().as_ref() != Some(&settings) {
            synced.set(Some(settings.clone()));
            port.set(settings.listen_port.map(|p| p.to_string()).unwrap_or_default());
            down.set(kib(settings.download_bps));
            up.set(kib(settings.upload_bps));
            ratio.set(settings.ratio_limit.map(|r| format!("{r}")).unwrap_or_default());
            seed_mins.set(
                settings
                    .seed_time_limit_secs
                    .map(|s| (s / 60).to_string())
                    .unwrap_or_default(),
            );
            trackers.set(settings.extra_trackers.join(", "));
            public_url.set(settings.public_trackers_url.clone().unwrap_or_default());
            blocklist_url.set(settings.blocklist_url.clone().unwrap_or_default());
        }
        let commit = {
            let core = core.clone();
            move |s: TorrentSettings| {
                core.invoke_or_log(Command::DownloadPrefsSetTorrents { settings: Box::new(s) });
            }
        };
        let toggle = |title: &'static str,
                      description: &'static str,
                      checked: bool,
                      key: &'static str,
                      set: fn(&mut TorrentSettings, bool)| {
            let base = settings.clone();
            let commit = commit.clone();
            SettingsToggleRow::new(title, checked, move |next: bool| {
                let mut s = base.clone();
                set(&mut s, next);
                commit(s);
            })
            .description(description)
            .key(key)
            .into_element()
        };

        let status = rect()
            .width(Size::fill())
            .padding(Gaps::new(2.0, 8.0, 2.0, 8.0))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(if session.running {
                Pill::new("Running").tone(UiTone::Success)
            } else {
                Pill::new("Stopped").tone(UiTone::Warning)
            })
            .child(
                label()
                    .text(match (session.running, session.listen_port, &session.last_error) {
                        (true, Some(p), _) => format!("Listening on port {p}"),
                        (false, _, Some(e)) => e.clone(),
                        _ => "The torrent service starts with the browser".to_string(),
                    })
                    .font_size(11.5)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            .into_element();

        let (c_save_conn, s_conn) = (commit.clone(), settings.clone());
        let (c_peers, s_peers) = (commit.clone(), settings.clone());
        let (c_speed, s_speed) = (commit.clone(), settings.clone());
        let (c_seed, s_seed) = (commit.clone(), settings.clone());
        let (c_action, s_action) = (commit.clone(), settings.clone());
        let (c_policy, s_policy) = (commit.clone(), settings.clone());
        let (c_trackers, s_trackers) = (commit.clone(), settings.clone());
        let (c_block, s_block) = (commit.clone(), settings.clone());
        let core_refresh = core.clone();
        let core_refresh2 = core.clone();
        let policy_value = match settings.tracker_policy {
            TrackerPolicy::All => "all",
            TrackerPolicy::HttpsOnly => "https",
            TrackerPolicy::OnlyListed => "listed",
        };

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card(vec![
                subsection_heading("Connection", None),
                status,
                text_row(
                    "Listening port",
                    Some("Peers connect to this port. Empty picks one each time."),
                    port,
                    "Any",
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Save port", move |_| {
                        let mut s = s_conn.clone();
                        s.listen_port = port.peek().trim().parse::<u16>().ok().filter(|p| *p > 0);
                        c_save_conn(s);
                    })
                    .into_element(),
                ]),
                toggle(
                    "Open the port on the router",
                    "UPnP and NAT-PMP ask the router to forward the port, so more peers can reach you.",
                    settings.upnp,
                    "tr-upnp",
                    |s, v| s.upnp = v,
                ),
                toggle(
                    "Find peers through the DHT",
                    "The distributed table finds peers without a tracker; magnet links need it.",
                    settings.dht,
                    "tr-dht",
                    |s, v| s.dht = v,
                ),
                toggle(
                    "Find peers on this network",
                    "Local discovery finds peers on the same network.",
                    settings.lsd,
                    "tr-lsd",
                    |s, v| s.lsd = v,
                ),
                toggle(
                    "Use uTP",
                    "A UDP transport that yields to other traffic on a busy line.",
                    settings.utp,
                    "tr-utp",
                    |s, v| s.utp = v,
                ),
                SettingsDropdownRow::new(
                    "Peers per torrent",
                    settings.peer_limit.map(|p| p.to_string()).unwrap_or_default(),
                    std::iter::once((String::new(), "Default".to_string()))
                        .chain(
                            [20u32, 50, 100, 200, 500]
                                .into_iter()
                                .map(|p| (p.to_string(), p.to_string())),
                        )
                        .collect(),
                    move |v: String| {
                        let mut s = s_peers.clone();
                        s.peer_limit = v.parse().ok();
                        c_peers(s);
                    },
                )
                .key("tr-peers")
                .into_element(),
                note(
                    "Torrents use the network adapter chosen under Network adapter. Encrypted peer connections are \
                     not offered: the torrent engine does not support them yet.",
                ),
            ]))
            .child(settings_card(vec![
                subsection_heading(
                    "Speed",
                    Some("For every torrent together; each torrent can have its own too."),
                ),
                text_row(
                    "Download limit (KB/s)",
                    Some("Empty is unlimited."),
                    down,
                    "Unlimited",
                    false,
                    palette,
                ),
                text_row(
                    "Upload limit (KB/s)",
                    Some("Empty is unlimited."),
                    up,
                    "Unlimited",
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Save", move |_| {
                        let mut s = s_speed.clone();
                        s.download_bps = parse_kib(&down.peek());
                        s.upload_bps = parse_kib(&up.peek());
                        c_speed(s);
                    })
                    .primary(true)
                    .into_element(),
                ]),
            ]))
            .child(settings_card(vec![
                subsection_heading("Seeding", Some("What happens once a torrent is complete.")),
                text_row(
                    "Stop at ratio",
                    Some("Uploaded divided by size, such as 2. Empty seeds without a ratio limit."),
                    ratio,
                    "No limit",
                    false,
                    palette,
                ),
                text_row(
                    "Stop after (minutes)",
                    Some("Seeding time. Empty seeds without a time limit."),
                    seed_mins,
                    "No limit",
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Save", move |_| {
                        let mut s = s_seed.clone();
                        s.ratio_limit = ratio
                            .peek()
                            .trim()
                            .replace(',', ".")
                            .parse::<f32>()
                            .ok()
                            .filter(|r| *r > 0.0);
                        s.seed_time_limit_secs = seed_mins
                            .peek()
                            .trim()
                            .parse::<u64>()
                            .ok()
                            .filter(|m| *m > 0)
                            .map(|m| m * 60);
                        c_seed(s);
                    })
                    .primary(true)
                    .into_element(),
                ]),
                SettingsChoiceRow::new(
                    "Then",
                    match settings.limit_action {
                        SeedLimitAction::Stop => "stop",
                        SeedLimitAction::Remove => "remove",
                    },
                    vec![
                        ("stop".to_string(), "Stop seeding".to_string()),
                        ("remove".to_string(), "Remove from the list".to_string()),
                    ],
                    move |v: String| {
                        let mut s = s_action.clone();
                        s.limit_action = if v == "remove" {
                            SeedLimitAction::Remove
                        } else {
                            SeedLimitAction::Stop
                        };
                        c_action(s);
                    },
                )
                .key("tr-limit-action")
                .into_element(),
            ]))
            .child(settings_card(vec![
                subsection_heading("Trackers", None),
                SettingsChoiceRow::new(
                    "Contact",
                    policy_value,
                    vec![
                        ("all".to_string(), "Every tracker".to_string()),
                        ("https".to_string(), "HTTPS trackers only".to_string()),
                        ("listed".to_string(), "Only my list".to_string()),
                    ],
                    move |v: String| {
                        let mut s = s_policy.clone();
                        s.tracker_policy = match v.as_str() {
                            "https" => TrackerPolicy::HttpsOnly,
                            "listed" => TrackerPolicy::OnlyListed,
                            _ => TrackerPolicy::All,
                        };
                        c_policy(s);
                    },
                )
                .key("tr-policy")
                .into_element(),
                text_row(
                    "My trackers",
                    Some("Added to every torrent that is not private, comma-separated."),
                    trackers,
                    "udp://tracker.example:1337/announce",
                    false,
                    palette,
                ),
                text_row(
                    "Public tracker list",
                    Some("An address of a list with one tracker per line, fetched when the session starts and kept."),
                    public_url,
                    "https://…/trackers.txt",
                    false,
                    palette,
                ),
                buttons_row(vec![
                    SettingsButton::new("Fetch again", move |_| {
                        core_refresh.invoke_or_log(Command::DownloadTorrentRefreshLists);
                    })
                    .into_element(),
                    SettingsButton::new("Save", move |_| {
                        let mut s = s_trackers.clone();
                        s.extra_trackers = split_list(&trackers.peek());
                        s.public_trackers_url = Some(public_url.peek().trim().to_string()).filter(|u| !u.is_empty());
                        c_trackers(s);
                    })
                    .primary(true)
                    .into_element(),
                ]),
            ]))
            .child(settings_card(vec![
                subsection_heading("Blocklist", Some("Peers in these address ranges are never contacted.")),
                text_row(
                    "Blocklist address",
                    Some("A P2P or PeerGuardian list, plain or gzip."),
                    blocklist_url,
                    "https://…/blocklist.p2p.gz",
                    false,
                    palette,
                ),
                note(if session.blocklist_ranges > 0 {
                    format!("{} address ranges are blocked now.", session.blocklist_ranges)
                } else {
                    "No blocklist is in force.".to_string()
                }),
                buttons_row(vec![
                    SettingsButton::new("Fetch again", move |_| {
                        core_refresh2.invoke_or_log(Command::DownloadTorrentRefreshLists);
                    })
                    .into_element(),
                    SettingsButton::new("Save", move |_| {
                        let mut s = s_block.clone();
                        s.blocklist_url = Some(blocklist_url.peek().trim().to_string()).filter(|u| !u.is_empty());
                        c_block(s);
                    })
                    .primary(true)
                    .into_element(),
                ]),
            ]))
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct FeedsPage;

impl Component for FeedsPage {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let rss = core.model().read().rss.clone();
        let now = current_unix_seconds();
        let mut new_url = use_state(String::new);
        let mut shown_feed = use_state(|| None::<u64>);
        let mut editing = use_state(|| None::<u64>);
        let mut rule_name = use_state(String::new);
        let mut must = use_state(String::new);
        let mut must_not = use_state(String::new);
        let mut episodes = use_state(String::new);
        let mut folder = use_state(String::new);
        let mut rule_feed = use_state(String::new);
        let mut smart = use_state(|| true);
        let mut add_paused = use_state(|| false);
        let mut enabled = use_state(|| true);

        let mut open_editor = move |rule: Option<RssRule>| {
            let r = rule.unwrap_or(RssRule {
                enabled: true,
                smart_episodes: true,
                ..RssRule::default()
            });
            editing.set(Some(r.id));
            rule_name.set(r.name.clone());
            must.set(r.must_contain.clone());
            must_not.set(r.must_not_contain.clone());
            episodes.set(r.episode_filter.clone());
            folder.set(r.folder.clone().unwrap_or_default());
            rule_feed.set(r.feed_ids.first().map(|f| f.to_string()).unwrap_or_default());
            smart.set(r.smart_episodes);
            add_paused.set(r.add_paused);
            enabled.set(r.enabled);
        };

        let feed_rows: Vec<Element> = rss
            .feeds
            .iter()
            .enumerate()
            .map(|(i, feed)| {
                let id = feed.id;
                let (c_toggle, c_refresh, c_remove) = (core.clone(), core.clone(), core.clone());
                let toggled = feed.clone();
                let state = match (&feed.last_error, feed.last_fetch_unix) {
                    (Some(_), _) => Pill::new("Failed").tone(UiTone::Danger),
                    (None, Some(t)) => Pill::new(format!("{} items · {}", feed.items.len(), ago(now, t))),
                    (None, None) => Pill::new("Not fetched yet"),
                };
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("rss-feed-{id}"))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(KitSwitch::new(feed.enabled).on_toggle(move |next: bool| {
                                let mut f = toggled.clone();
                                f.enabled = next;
                                c_toggle.invoke_or_log(Command::DownloadRssFeedSave { feed: Box::new(f) });
                            }))
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(3.0)
                                    .child(
                                        label()
                                            .text(if feed.title.is_empty() {
                                                feed.url.clone()
                                            } else {
                                                feed.title.clone()
                                            })
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .child(
                                        label()
                                            .text(match &feed.last_error {
                                                Some(e) => e.clone(),
                                                None => format!("{} · every {} min", feed.url, feed.interval_mins),
                                            })
                                            .font_size(11.0)
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis)
                                            .color(theme.color(if feed.last_error.is_some() {
                                                ThemeRole::Danger
                                            } else {
                                                ThemeRole::TextMuted
                                            })),
                                    ),
                            )
                            .child(state)
                            .child(SettingsButton::new("Items", move |_| shown_feed.set(Some(id))))
                            .child(SettingsButton::new("Fetch", move |_| {
                                c_refresh.invoke_or_log(Command::DownloadRssFeedRefresh { id: Some(id) });
                            }))
                            .child(
                                SettingsButton::new("Delete", move |_| {
                                    c_remove.invoke_or_log(Command::DownloadRssFeedRemove { id });
                                })
                                .danger(true),
                            ),
                    )
                    .into_element()
            })
            .collect();
        let no_feeds = feed_rows.is_empty();
        let core_add = core.clone();

        // Items of the feed picked with "Items" (or the first feed).
        let shown = shown_feed
            .read()
            .and_then(|id| rss.feeds.iter().find(|f| f.id == id))
            .or(rss.feeds.first())
            .cloned();
        let item_rows: Vec<Element> = shown
            .as_ref()
            .map(|feed| {
                feed.items
                    .iter()
                    .take(30)
                    .enumerate()
                    .map(|(i, item)| {
                        let taken = rss.history.iter().any(|h| h.feed_id == feed.id && h.item_id == item.id);
                        let (feed_id, item_id) = (feed.id, item.id.clone());
                        let core_take = core.clone();
                        StaggeredRow::new(i)
                            .animate_on_mount(true)
                            .key(format!("rss-item-{}-{}", feed.id, i))
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .padding(Gaps::new(5.0, 8.0, 5.0, 8.0))
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(
                                        rect().width(Size::flex(1.0)).child(
                                            label()
                                                .text(item.title.clone())
                                                .font_size(12.5)
                                                .max_lines(1)
                                                .text_overflow(TextOverflow::Ellipsis)
                                                .color(theme.color(ThemeRole::Text)),
                                        ),
                                    )
                                    .maybe_child(taken.then(|| Pill::new("Taken by a rule").tone(UiTone::Success)))
                                    .child(
                                        SettingsButton::new("Download", move |_| {
                                            core_take.invoke_or_log(Command::DownloadRssTake {
                                                feed_id,
                                                item_id: item_id.clone(),
                                            });
                                        })
                                        .disabled(item.torrent.is_none()),
                                    ),
                            )
                            .into_element()
                    })
                    .collect()
            })
            .unwrap_or_default();

        let rule_rows: Vec<Element> = rss
            .rules
            .iter()
            .enumerate()
            .map(|(i, rule)| {
                let id = rule.id;
                let (c_toggle, c_remove) = (core.clone(), core.clone());
                let (toggled, edited) = (rule.clone(), rule.clone());
                let taken = rss.history.iter().filter(|h| h.rule_id == id).count();
                let mut badges = Vec::new();
                if !rule.must_contain.is_empty() {
                    badges.push(format!("“{}”", rule.must_contain));
                }
                if !rule.episode_filter.is_empty() {
                    badges.push(rule.episode_filter.clone());
                }
                if rule.smart_episodes {
                    badges.push("Each episode once".to_string());
                }
                badges.push(format!("{taken} taken"));
                StaggeredRow::new(i)
                    .animate_on_mount(true)
                    .key(format!("rss-rule-{id}"))
                    .child(
                        rect()
                            .width(Size::fill())
                            .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                            .direction(Direction::Horizontal)
                            .content(Content::Flex)
                            .cross_align(Alignment::center())
                            .spacing(10.0)
                            .child(KitSwitch::new(rule.enabled).on_toggle(move |next: bool| {
                                let mut r = toggled.clone();
                                r.enabled = next;
                                c_toggle.invoke_or_log(Command::DownloadRssRuleSave { rule: Box::new(r) });
                            }))
                            .child(
                                rect()
                                    .width(Size::flex(1.0))
                                    .spacing(4.0)
                                    .child(
                                        label()
                                            .text(rule.name.clone())
                                            .font_size(13.0)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(ThemeRole::Text)),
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
                            .child(SettingsButton::new("Edit", move |_| open_editor(Some(edited.clone()))))
                            .child(
                                SettingsButton::new("Delete", move |_| {
                                    c_remove.invoke_or_log(Command::DownloadRssRuleRemove { id });
                                })
                                .danger(true),
                            ),
                    )
                    .into_element()
            })
            .collect();
        let no_rules = rule_rows.is_empty();

        let core_save = core.clone();
        let save_rule = move |_| {
            let Some(id) = *editing.peek() else {
                return;
            };
            let rule = RssRule {
                id,
                name: rule_name.peek().trim().to_string(),
                enabled: *enabled.peek(),
                feed_ids: rule_feed.peek().parse::<u64>().ok().into_iter().collect(),
                must_contain: must.peek().trim().to_string(),
                must_not_contain: must_not.peek().trim().to_string(),
                episode_filter: episodes.peek().trim().to_string(),
                smart_episodes: *smart.peek(),
                category: None,
                folder: Some(folder.peek().trim().to_string()).filter(|f| !f.is_empty()),
                add_paused: *add_paused.peek(),
            };
            if core_save.invoke_or_log(Command::DownloadRssRuleSave { rule: Box::new(rule) }) {
                editing.set(None);
            }
        };
        let feed_options: Vec<(String, String)> = std::iter::once((String::new(), "Every feed".to_string()))
            .chain(rss.feeds.iter().map(|f| {
                (
                    f.id.to_string(),
                    if f.title.is_empty() {
                        f.url.clone()
                    } else {
                        f.title.clone()
                    },
                )
            }))
            .collect();
        let editor_open = editing.read().is_some();
        let editor = FadeTransition::new(editor_open)
            .key("rss-rule-editor")
            .child(settings_card(vec![
                subsection_heading(
                    if editing.read().is_some_and(|id| id == 0) {
                        "New rule"
                    } else {
                        "Edit rule"
                    },
                    None,
                ),
                text_row("Name", None, rule_name, "My show", false, palette),
                text_row(
                    "Title has",
                    Some("Every word must appear; a|b takes either, * any text."),
                    must,
                    "some show 1080p",
                    false,
                    palette,
                ),
                text_row(
                    "Title does not have",
                    Some("None of these words."),
                    must_not,
                    "cam hdts",
                    false,
                    palette,
                ),
                text_row(
                    "Episodes",
                    Some("Such as S01E01-S01E10, S02, or S03E05- for every one from then on."),
                    episodes,
                    "Any",
                    false,
                    palette,
                ),
                SettingsToggleRow::new("Take each episode once", *smart.read(), move |next: bool| {
                    smart.set(next)
                })
                .description("When several releases of an episode appear, the first one is taken.")
                .key("rss-smart")
                .into_element(),
                SettingsDropdownRow::new("Feed", rule_feed.read().clone(), feed_options, move |v: String| {
                    rule_feed.set(v)
                })
                .key("rss-rule-feed")
                .into_element(),
                text_row(
                    "Folder",
                    Some("Empty uses the downloads folder."),
                    folder,
                    "~/Downloads/TV",
                    false,
                    palette,
                ),
                SettingsToggleRow::new("Add paused", *add_paused.read(), move |next: bool| add_paused.set(next))
                    .key("rss-paused")
                    .into_element(),
                buttons_row(vec![
                    SettingsButton::new("Cancel", move |_| editing.set(None)).into_element(),
                    SettingsButton::new("Save rule", save_rule).primary(true).into_element(),
                ]),
            ]));

        let history: Vec<Element> = rss
            .history
            .iter()
            .rev()
            .take(8)
            .map(|h| {
                note(format!(
                    "{} · {} · {}",
                    h.title,
                    rss.rules
                        .iter()
                        .find(|r| r.id == h.rule_id)
                        .map(|r| r.name.as_str())
                        .unwrap_or("removed rule"),
                    ago(now, h.taken_at_unix)
                ))
            })
            .collect();
        let no_history = history.is_empty();

        rect()
            .width(Size::fill())
            .spacing(18.0)
            .child(settings_card({
                let mut v = vec![subsection_heading(
                    "Feeds",
                    Some("RSS and Atom feeds of torrents, fetched on their own."),
                )];
                v.extend(feed_rows);
                if no_feeds {
                    v.push(note("No feeds yet."));
                }
                v.push(text_row(
                    "Add a feed",
                    None,
                    new_url,
                    "https://example.org/rss",
                    false,
                    palette,
                ));
                v.push(buttons_row(vec![
                    SettingsButton::new("Add feed", move |_| {
                        let url = new_url.peek().trim().to_string();
                        if core_add.invoke_or_log(Command::DownloadRssFeedSave {
                            feed: Box::new(RssFeed::new(0, &url)),
                        }) {
                            new_url.set(String::new());
                        }
                    })
                    .primary(true)
                    .into_element(),
                ]));
                v
            }))
            .maybe_child(shown.as_ref().map(|feed| {
                let mut v = vec![subsection_heading(
                    &format!(
                        "Items of {}",
                        if feed.title.is_empty() { &feed.url } else { &feed.title }
                    ),
                    None,
                )];
                if item_rows.is_empty() {
                    v.push(note("This feed had no items at its last fetch."));
                }
                v.extend(item_rows);
                settings_card(v)
            }))
            .child(settings_card({
                let mut v = vec![subsection_heading(
                    "Rules",
                    Some("Rules add matching items as they appear."),
                )];
                v.extend(rule_rows);
                if no_rules {
                    v.push(note("No rules yet."));
                }
                v.push(buttons_row(vec![
                    SettingsButton::new("Add rule", move |_| open_editor(None))
                        .primary(true)
                        .into_element(),
                ]));
                v
            }))
            .child(editor)
            .child(settings_card({
                let mut v = vec![subsection_heading("Taken lately", None)];
                if no_history {
                    v.push(note("Nothing taken yet."));
                }
                v.extend(history);
                v
            }))
    }
}
