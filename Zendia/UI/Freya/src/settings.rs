/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The few of the browser's settings that this UI reads. The Hub owns the settings and sends them as JSON, as it does
//! to the Qt UI, which reads them with `WebView::Settings`.

use serde_json::Value;
use zendia_browser_core::address_bar::{DEFAULT_SEARCH_ENGINE_URL, SearchEngine};
use zendia_browser_core::model::ThemeScheme;

const DEFAULT_NEW_TAB_PAGE_URL: &str = "about:newtab";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub new_tab_page_url: String,
    /// Active default search engine name (`searchEngine.engine`).
    pub search_engine_name: Option<String>,
    /// The search URL, with %s where the query goes.
    pub search_url: String,
    /// Optional OpenSearch suggestions URL template (`%s`) for the active search engine.
    pub search_suggestions_url: Option<String>,
    /// Whether search suggestions are enabled in Hub settings (`searchEngine.suggestions`).
    pub search_suggestions_enabled: Option<bool>,
    /// Custom search engines (`searchEngine.custom`) as `(name, url, suggestions_url)`.
    pub custom_search_engines: Vec<(String, String, Option<String>)>,
    /// Hosts the content blocker skips (`contentBlockers.disabledSites`): the site panel's Tracking Protection off.
    pub content_blocker_disabled_sites: Vec<String>,
    /// Per-site autoplay rules (`autoplay.siteFilters`) as `(filter, policy)`.
    pub autoplay_site_filters: Vec<(String, String)>,
    /// Global default policies for new permission requests (`notifications`, `geolocation`, `microphone`, `autoplay`).
    pub permission_defaults: zendia_browser_core::permissions::PermissionDefaults,
    /// Engine-owned privacy settings (`globalPrivacyControl`, `contentBlockers`, `dnsSettings`).
    pub privacy_snapshot: zendia_browser_core::privacy::EnginePrivacySnapshot,
    /// What websites are asked to show (`appearance.websiteColorScheme`).
    pub website_scheme: ThemeScheme,
    /// Whether the tab performance monitor strip is enabled (`configVariables["debug.ui.show_tab_performance_monitor"]`).
    pub show_tab_performance_monitor: bool,
}

/// What a new tab opens where the Hub says `url`. The Hub's own setting may be a blank page, which it also gives as the
/// address to start with, and Zendia has no such choice: its empty tab is the one page.
pub fn new_tab_url(url: &str) -> &str {
    if matches!(url, "" | "about:blank") {
        DEFAULT_NEW_TAB_PAGE_URL
    } else {
        url
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            new_tab_page_url: DEFAULT_NEW_TAB_PAGE_URL.to_string(),
            search_engine_name: None,
            search_url: DEFAULT_SEARCH_ENGINE_URL.to_string(),
            search_suggestions_url: None,
            search_suggestions_enabled: None,
            custom_search_engines: Vec::new(),
            content_blocker_disabled_sites: Vec::new(),
            autoplay_site_filters: Vec::new(),
            permission_defaults: zendia_browser_core::permissions::PermissionDefaults::default(),
            privacy_snapshot: zendia_browser_core::privacy::EnginePrivacySnapshot::default(),
            website_scheme: ThemeScheme::System,
            show_tab_performance_monitor: false,
        }
    }
}

impl Settings {
    pub fn from_json(json: &[u8]) -> Self {
        let mut settings = Self::default();
        let Ok(value) = serde_json::from_slice::<Value>(json) else {
            eprintln!("zendia: The settings from the Hub are not JSON");
            return settings;
        };

        if let Some(url) = value.get("newTabPageURL").and_then(Value::as_str) {
            settings.new_tab_page_url = new_tab_url(url).to_string();
        }

        if let Some(search_engine) = value.get("searchEngine") {
            if let Some(custom_engines) = search_engine.get("custom").and_then(Value::as_array) {
                for engine in custom_engines {
                    let (Some(name), Some(url)) = (
                        engine.get("name").and_then(Value::as_str),
                        engine.get("url").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    let suggestions_url = engine
                        .get("suggestionsUrl")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string);
                    settings
                        .custom_search_engines
                        .push((name.to_string(), url.to_string(), suggestions_url));
                }
            }
            if let Some(name) = search_engine.get("engine").and_then(Value::as_str) {
                let builtin = SearchEngine::builtin_engines()
                    .into_iter()
                    .find(|engine| engine.name == name)
                    .map(|engine| (engine.search_url, engine.suggestions_url));
                let custom = settings
                    .custom_search_engines
                    .iter()
                    .find(|(custom_name, _, _)| custom_name == name)
                    .map(|(_, url, sug)| (url.clone(), sug.clone()));
                if let Some((url, sug)) = builtin.or(custom) {
                    settings.search_engine_name = Some(name.to_string());
                    settings.search_url = url;
                    settings.search_suggestions_url = sug;
                }
            }
            settings.search_suggestions_enabled = search_engine.get("suggestions").and_then(Value::as_bool);
        }
        if let Some(config_vars) = value.get("configVariables").and_then(Value::as_object)
            && let Some(show_perf) = config_vars
                .get("debug.ui.show_tab_performance_monitor")
                .and_then(Value::as_bool)
        {
            settings.show_tab_performance_monitor = show_perf;
        }
        if let Some(sites) = value
            .get("contentBlockers")
            .and_then(|blockers| blockers.get("disabledSites"))
            .and_then(Value::as_array)
        {
            settings.content_blocker_disabled_sites =
                sites.iter().filter_map(Value::as_str).map(str::to_string).collect();
        }

        if let Some(filters) = value
            .get("autoplay")
            .and_then(|autoplay| autoplay.get("siteFilters"))
            .and_then(Value::as_array)
        {
            settings.autoplay_site_filters = filters
                .iter()
                .filter_map(|filter| {
                    Some((
                        filter.get("filter")?.as_str()?.to_string(),
                        filter.get("policy")?.as_str()?.to_string(),
                    ))
                })
                .collect();
        }
        let policy_is_block = |section: &str| {
            value
                .get(section)
                .and_then(|obj| obj.get("policy"))
                .and_then(Value::as_str)
                .is_some_and(|p| p.eq_ignore_ascii_case("block"))
        };
        settings.permission_defaults.block_new_notifications = policy_is_block("notifications");
        settings.permission_defaults.block_new_location = policy_is_block("geolocation");
        settings.permission_defaults.block_new_microphone = policy_is_block("microphone");
        settings.permission_defaults.block_new_camera = policy_is_block("camera");
        settings.permission_defaults.block_new_autoplay = value
            .get("autoplay")
            .and_then(|obj| obj.get("policy"))
            .and_then(Value::as_str)
            .is_some_and(|p| p.starts_with("block"));
        if let Some(snapshot) = zendia_browser_core::privacy::EnginePrivacySnapshot::from_engine_settings_json(json) {
            settings.privacy_snapshot = snapshot;
        }
        settings.website_scheme = value
            .get("appearance")
            .and_then(|appearance| appearance.get("websiteColorScheme"))
            .and_then(Value::as_str)
            .and_then(ThemeScheme::parse)
            .unwrap_or_default();
        settings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_with_google_until_an_engine_is_chosen() {
        let nothing_chosen =
            Settings::from_json(br#"{"searchEngine":{"custom":[],"engine":null,"suggestions":false}}"#);
        assert_eq!(nothing_chosen.search_engine_name, None);
        assert_eq!(SearchEngine::from_url(&nothing_chosen.search_url).name, "Google");

        for engine in SearchEngine::builtin_engines() {
            let json = serde_json::json!({ "searchEngine": { "engine": engine.name } }).to_string();
            let settings = Settings::from_json(json.as_bytes());
            assert_eq!(settings.search_engine_name.as_ref(), Some(&engine.name));
            assert_eq!(settings.search_url, engine.search_url);
        }
    }

    #[test]
    fn a_blank_new_tab_page_is_the_empty_tab() {
        let page = |json: &str| Settings::from_json(json.as_bytes()).new_tab_page_url;
        assert_eq!(page("{}"), "about:newtab");
        assert_eq!(page(r#"{"newTabPageURL":"about:blank"}"#), "about:newtab");
        assert_eq!(page(r#"{"newTabPageURL":"https://a.example/"}"#), "https://a.example/");
    }

    #[test]
    fn reads_what_websites_are_asked_to_show() {
        let scheme = |json: &str| Settings::from_json(json.as_bytes()).website_scheme;
        assert_eq!(scheme("{}"), ThemeScheme::System);
        // The engine's own interface theme is not Zendia's, and says nothing about websites.
        assert_eq!(
            scheme(r#"{"appearance":{"interfaceTheme":"dark"}}"#),
            ThemeScheme::System
        );
        assert_eq!(
            scheme(r#"{"appearance":{"websiteColorScheme":"light"}}"#),
            ThemeScheme::Light
        );
    }

    #[test]
    fn reads_blocker_exceptions_and_autoplay_rules() {
        let json = br#"{"contentBlockers":{"enabled":true,"disabledSites":["example.com","news.test"]},
            "globalPrivacyControl":true,
            "dnsSettings":{"mode":"custom","type":"tls","server":"9.9.9.9","port":853,"dnssec":true},
            "autoplay":{"policy":"block-audio","siteFilters":[{"filter":"https://video.test","policy":"allow-audio-and-video"}]},
            "notifications":{"policy":"block"},
            "geolocation":{"policy":"ask"},
            "microphone":{"policy":"block"}}"#;
        let settings = Settings::from_json(json);
        assert_eq!(
            settings.content_blocker_disabled_sites,
            vec!["example.com", "news.test"]
        );
        assert_eq!(
            settings.autoplay_site_filters,
            vec![("https://video.test".to_string(), "allow-audio-and-video".to_string())]
        );
        assert!(settings.permission_defaults.block_new_notifications);
        assert!(!settings.permission_defaults.block_new_location);
        assert!(settings.permission_defaults.block_new_microphone);
        assert!(settings.permission_defaults.block_new_autoplay);
        assert!(settings.privacy_snapshot.global_privacy_control);
        assert!(settings.privacy_snapshot.content_blocker_enabled);
        assert!(settings.privacy_snapshot.dns.custom);
        assert_eq!(settings.privacy_snapshot.dns.server, "9.9.9.9");
        assert_eq!(settings.privacy_snapshot.dns.port, 853);
        assert!(settings.privacy_snapshot.dns.dnssec);
    }
}
