/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The websites the user lets an extension run on (`Documentation/ExtensionSites.md`): every website but some, or only
//! some. `cgx-webext`'s `site_rules.rs` enforces them; this is the side the user edits, and both read a rule the same way.
//!
//! One list serves both ways round. A site whose rule says what would hold for it anyway stays in the list unseen, so that
//! going from "every website" to "only some" and back loses nothing.

use crate::modules::ExtensionInfo;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The name `file:` pages go by in a rule.
pub const FILES: &str = "file://";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SiteChoice {
    On,
    /// Only after the user clicks the extension's button there.
    Click,
    Off,
}

impl SiteChoice {
    pub const ALL: [SiteChoice; 3] = [SiteChoice::On, SiteChoice::Click, SiteChoice::Off];

    fn wire(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Click => "click",
            Self::Off => "off",
        }
    }

    /// Its name as a command argument.
    pub fn as_arg(self) -> &'static str {
        match self {
            Self::On => "always",
            Self::Click => "on_click",
            Self::Off => "never",
        }
    }

    pub fn from_arg(arg: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|choice| choice.as_arg() == arg)
    }

    /// Its name where a list of choices is short.
    pub fn label(self) -> &'static str {
        match self {
            Self::On => "Always",
            Self::Click => "When clicked",
            Self::Off => "Never",
        }
    }

    /// Its row in a menu about the website `site`.
    pub fn menu_label(self, site: &str) -> String {
        match self {
            Self::On => format!("Always Run on {}", display_site(site)),
            Self::Click => "Only When Clicked".to_string(),
            Self::Off => format!("Never Run on {}", display_site(site)),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::On => "permissions",
            Self::Click => "pointer",
            Self::Off => "block",
        }
    }
}

/// How far an extension can get on a page by its manifest, whatever the rules say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SiteReach {
    #[default]
    None,
    Click,
    Always,
}

impl SiteReach {
    pub fn parse(raw: &str) -> Self {
        match raw {
            "always" => Self::Always,
            "click" => Self::Click,
            _ => Self::None,
        }
    }
}

/// One line of the list the user sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRow {
    pub site: String,
    pub choice: SiteChoice,
    /// What would hold for the site without this line; it is not worth offering.
    pub inherited: SiteChoice,
    /// The site in the list this one is an exception to.
    pub under: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SiteRules {
    /// The extension runs only on the sites in the list, rather than everywhere else.
    pub only_listed: bool,
    pub sites: BTreeMap<String, SiteChoice>,
    /// Counts the edits, so that an answer from before the last one is known for what it is.
    pub revision: u64,
}

impl SiteRules {
    pub fn from_json(value: &Value) -> Self {
        let parse = |raw: &str| SiteChoice::ALL.into_iter().find(|choice| choice.wire() == raw);
        Self {
            only_listed: value.get("onlyListed").and_then(Value::as_bool).unwrap_or(false),
            sites: value
                .get("sites")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(site, choice)| Some((site.clone(), parse(choice.as_str()?)?)))
                .collect(),
            revision: value.get("revision").and_then(Value::as_u64).unwrap_or(0),
        }
    }

    pub fn to_json(&self) -> Value {
        let sites: serde_json::Map<String, Value> = self
            .sites
            .iter()
            .map(|(site, choice)| (site.clone(), json!(choice.wire())))
            .collect();
        json!({ "onlyListed": self.only_listed, "sites": sites, "revision": self.revision })
    }

    /// What holds for a site no rule covers.
    pub fn default_choice(&self) -> SiteChoice {
        if self.only_listed {
            SiteChoice::Off
        } else {
            SiteChoice::On
        }
    }

    /// What adding a site to the list means.
    pub fn listed_choice(&self) -> SiteChoice {
        if self.only_listed {
            SiteChoice::On
        } else {
            SiteChoice::Off
        }
    }

    pub fn choice_for(&self, site: &str) -> SiteChoice {
        self.sites.get(site).copied().unwrap_or_else(|| self.inherited(site))
    }

    /// What would hold for `site` without a rule of its own.
    pub fn inherited(&self, site: &str) -> SiteChoice {
        parents(site)
            .find_map(|parent| self.sites.get(parent).copied())
            .unwrap_or_else(|| self.default_choice())
    }

    fn shows(&self, site: &str) -> bool {
        self.sites
            .get(site)
            .is_some_and(|choice| *choice != self.inherited(site))
    }

    pub fn set(&mut self, site: &str, choice: SiteChoice) {
        // What was unseen below the site would otherwise turn up as exceptions to it that the user never made.
        let unseen: Vec<String> = self
            .sites
            .keys()
            .filter(|key| !self.shows(key) && parents(key).any(|parent| parent == site))
            .cloned()
            .collect();
        for key in unseen {
            self.sites.remove(&key);
        }
        self.sites.insert(site.to_string(), choice);
        self.revision += 1;
    }

    pub fn remove(&mut self, site: &str) {
        self.sites.remove(site);
        self.revision += 1;
    }

    pub fn set_only_listed(&mut self, only_listed: bool) {
        self.only_listed = only_listed;
        self.revision += 1;
    }

    /// The list as the user sees it: by name, each exception right after the site it is one to.
    pub fn rows(&self) -> Vec<SiteRow> {
        let shown: Vec<&String> = self.sites.keys().filter(|site| self.shows(site)).collect();
        let above = |site: &str| {
            parents(site)
                .find(|parent| shown.iter().any(|s| s == parent))
                .map(str::to_string)
        };
        let mut rows = Vec::new();
        let mut waiting: Vec<&String> = shown
            .iter()
            .rev()
            .filter(|site| above(site).is_none())
            .copied()
            .collect();
        while let Some(site) = waiting.pop() {
            rows.push(SiteRow {
                site: site.clone(),
                choice: self.sites[site],
                inherited: self.inherited(site),
                under: above(site),
            });
            waiting.extend(
                shown
                    .iter()
                    .rev()
                    .filter(|other| above(other).as_ref() == Some(site))
                    .copied(),
            );
        }
        rows
    }

    /// Where the extension runs, in a sentence without its full stop.
    pub fn sentence(&self) -> String {
        let rows = self.rows();
        let named = |choice: SiteChoice| {
            let sites: Vec<String> = rows
                .iter()
                .filter(|row| row.under.is_none() && row.choice == choice)
                .map(|row| display_site(&row.site))
                .collect();
            match sites.as_slice() {
                [] => None,
                [one] => Some(one.clone()),
                [one, two] => Some(format!("{one} and {two}")),
                more => Some(format!("{} websites", more.len())),
            }
        };
        let click = named(SiteChoice::Click);
        if self.only_listed {
            return match (named(SiteChoice::On), click) {
                (None, None) => "Runs nowhere until you add a website".to_string(),
                (Some(on), None) => format!("Runs only on {on}"),
                (None, Some(click)) => format!("Runs only when clicked, on {click}"),
                (Some(on), Some(click)) => format!("Runs only on {on}, and when clicked on {click}"),
            };
        }
        match (named(SiteChoice::Off), click) {
            (None, None) => "Runs on every website".to_string(),
            (Some(off), None) => format!("Runs on every website except {off}"),
            (None, Some(click)) => format!("Runs on every website, but only when clicked on {click}"),
            (Some(off), Some(click)) => {
                format!("Runs on every website except {off}, and only when clicked on {click}")
            }
        }
    }
}

/// The sites whose rules also cover `site`, the closest first: `a.b.com` is covered by `b.com`, `localhost:3000` by
/// `localhost`. A whole ending (`com`) covers nothing.
fn parents(site: &str) -> impl Iterator<Item = &str> {
    let (host, port) = split_port(site);
    let numbers = host.starts_with('[') || host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let own_host = port.is_some().then_some(host);
    let above = std::iter::successors(Some(host), |host| host.split_once('.').map(|(_, parent)| parent))
        .skip(1)
        .take_while(move |parent| !numbers && (parent.contains('.') || *parent == "localhost"));
    // A rule may name a port at any height: `app.localhost:3000` is under `localhost:3000`.
    own_host.into_iter().chain(above.flat_map(move |parent| {
        let with_port = port.map(|port| &site[site.len() - port.len() - 1 - parent.len()..]);
        with_port.into_iter().chain(std::iter::once(parent))
    }))
}

/// A site's host and its port, if it names one.
fn split_port(site: &str) -> (&str, Option<&str>) {
    match site.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => (host, Some(port)),
        _ => (site, None),
    }
}

/// The website a page belongs to, as a rule names it. `None` for a page that is no website's.
pub fn site_of(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    match url.scheme() {
        "file" => Some(FILES.to_string()),
        "http" | "https" => site_of_parsed(&url),
        _ => None,
    }
}

fn site_of_parsed(url: &url::Url) -> Option<String> {
    let host = url.host_str()?.trim_end_matches('.');
    let host = host
        .strip_prefix("www.")
        .filter(|rest| rest.contains('.'))
        .unwrap_or(host);
    (!host.is_empty()).then(|| match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

/// A site as people read it: `münchen.de` rather than `xn--mnchen-3ya.de`.
pub fn display_site(site: &str) -> String {
    if site == FILES {
        return "files on this computer".to_string();
    }
    let (host, port) = split_port(site);
    let mut name = url::quirks::domain_to_unicode(host);
    if name.is_empty() {
        name = host.to_string();
    }
    match port {
        Some(port) => format!("{name}:{port}"),
        None => name,
    }
}

/// Reads websites the user typed or pasted: names, whole addresses or patterns like `*.example.com`, one or several with
/// commas, spaces or lines between. `Err` is the first piece that names no website.
pub fn parse_sites(input: &str) -> Result<Vec<String>, String> {
    let mut sites = Vec::new();
    for piece in input
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
        .filter(|p| !p.is_empty())
    {
        let site = parse_site(piece).ok_or_else(|| piece.to_string())?;
        if !sites.contains(&site) {
            sites.push(site);
        }
    }
    Ok(sites)
}

fn parse_site(piece: &str) -> Option<String> {
    let lower = piece.to_lowercase();
    if lower.starts_with("file:") {
        return Some(FILES.to_string());
    }
    let (scheme, rest) = lower.split_once("://").unwrap_or(("", &lower));
    if !matches!(scheme, "" | "*" | "http" | "https" | "ws" | "wss" | "ftp") {
        return None;
    }
    let rest = rest.strip_prefix("*.").unwrap_or(rest);
    if rest.split(['/', '?', '#']).next()?.contains(['*', '@']) {
        return None;
    }
    let scheme = if matches!(scheme, "" | "*") { "https" } else { scheme };
    let url = url::Url::parse(&format!("{scheme}://{rest}")).ok()?;
    let site = site_of_parsed(&url)?;
    // A bare word is a search more often than a machine on the network: that one takes its port or its `http://`. And
    // `2024` is not the address the URL standard makes of it.
    let named = site.contains(['.', ':']) || site == "localhost" || lower.contains("://");
    let made_up = matches!(url.host(), Some(url::Host::Ipv4(ip)) if !rest.starts_with(&ip.to_string()));
    (named && !made_up).then_some(site)
}

/// The websites an extension names itself (`*://*.example.com/*` among its permissions), which are the ones a user is
/// likely to want it on.
pub fn sites_named_by(ext: &ExtensionInfo) -> Vec<String> {
    let mut sites: Vec<String> = Vec::new();
    for permission in &ext.permissions {
        if let Some((_, rest)) = permission.split_once("://")
            && let Some(host) = rest.split('/').next().filter(|host| !host.is_empty() && *host != "*")
            && let Some(site) = parse_site(host)
            && !sites.contains(&site)
        {
            sites.push(site);
        }
    }
    sites
}

#[cfg(test)]
mod tests {
    use super::SiteChoice::{Click, Off, On};
    use super::*;

    fn rules(only_listed: bool, sites: &[(&str, SiteChoice)]) -> SiteRules {
        SiteRules {
            only_listed,
            sites: sites.iter().map(|(site, choice)| (site.to_string(), *choice)).collect(),
            revision: 0,
        }
    }

    fn listed(rules: &SiteRules) -> Vec<(String, SiteChoice, Option<String>)> {
        rules
            .rows()
            .into_iter()
            .map(|row| (row.site, row.choice, row.under))
            .collect()
    }

    #[test]
    fn reads_what_people_type_and_paste() {
        let one = |input: &str| parse_sites(input).map(|sites| sites.join("|"));
        for (input, site) in [
            ("youtube.com", "youtube.com"),
            ("  WWW.YouTube.com ", "youtube.com"),
            ("https://www.youtube.com/watch?v=1&t=2#x", "youtube.com"),
            ("*.example.com", "example.com"),
            ("*://*.example.com/*", "example.com"),
            ("docs.google.com/document", "docs.google.com"),
            ("localhost:3000", "localhost:3000"),
            ("localhost", "localhost"),
            ("http://wiki/", "wiki"),
            ("192.168.1.1", "192.168.1.1"),
            ("[::1]:8080", "[::1]:8080"),
            ("münchen.de", "xn--mnchen-3ya.de"),
            ("file:///home/me/page.html", FILES),
            ("example.com.", "example.com"),
            ("https://example.com:443/", "example.com"),
        ] {
            assert_eq!(one(input), Ok(site.to_string()), "{input}");
        }
        assert_eq!(
            one("a.com, b.com\nwww.a.com  c.com;"),
            Ok("a.com|b.com|c.com".to_string())
        );
        assert_eq!(one("   "), Ok(String::new()));
        for bad in [
            "youtube",
            "2024",
            "*",
            "a*.com",
            "about:blank",
            "chrome://settings",
            "me@example.com",
            "ex ample!.com",
        ] {
            assert!(parse_sites(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_sites("a.com nope b.com"), Err("nope".to_string()));
    }

    #[test]
    fn the_closest_rule_decides() {
        let r = rules(
            false,
            &[
                ("google.com", Off),
                ("docs.google.com", On),
                ("localhost:3000", Off),
                ("1.1", Off),
            ],
        );
        assert_eq!(r.choice_for("mail.google.com"), Off);
        assert_eq!(r.choice_for("a.docs.google.com"), On);
        assert_eq!(r.choice_for("notgoogle.com"), On);
        assert_eq!(r.choice_for("app.localhost:3000"), Off);
        assert_eq!(r.choice_for("localhost:8080"), On);
        assert_eq!(r.choice_for("192.168.1.1"), On, "an address of numbers has no parts");
        assert_eq!(rules(false, &[("localhost", Off)]).choice_for("localhost:8080"), Off);
        assert_eq!(
            parents("a.b.com:81").collect::<Vec<_>>(),
            ["a.b.com", "b.com:81", "b.com"]
        );
    }

    #[test]
    fn exceptions_sit_under_their_site() {
        let r = rules(
            false,
            &[
                ("google.com", Off),
                ("docs.google.com", On),
                ("a.com", Click),
                ("z.com", On),
            ],
        );
        assert_eq!(
            listed(&r),
            [
                ("a.com".to_string(), Click, None),
                ("google.com".to_string(), Off, None),
                ("docs.google.com".to_string(), On, Some("google.com".to_string())),
            ],
            "z.com says what holds anyway"
        );
    }

    #[test]
    fn turning_the_list_round_and_back_loses_nothing() {
        let mut r = rules(false, &[("bank.com", Off), ("shop.com", Click)]);
        let before = r.rows();
        r.set_only_listed(true);
        assert_eq!(listed(&r), [("shop.com".to_string(), Click, None)]);
        r.set("youtube.com", On);
        r.set_only_listed(false);
        assert_eq!(r.rows(), before);
        assert_eq!(r.revision, 3);
    }

    #[test]
    fn a_new_rule_does_not_bring_up_unseen_ones() {
        let mut r = rules(false, &[("docs.google.com", On), ("evil.google.com", Off)]);
        r.set("google.com", Click);
        assert_eq!(
            listed(&r),
            [
                ("google.com".to_string(), Click, None),
                ("evil.google.com".to_string(), Off, Some("google.com".to_string())),
            ]
        );
        r.remove("google.com");
        assert_eq!(r.choice_for("google.com"), On);
    }

    #[test]
    fn says_where_it_runs() {
        assert_eq!(rules(false, &[]).sentence(), "Runs on every website");
        assert_eq!(
            rules(false, &[("a.com", Off)]).sentence(),
            "Runs on every website except a.com"
        );
        let three = [
            ("a.com", Off),
            ("b.com", Off),
            ("c.com", Off),
            ("x.c.com", On),
            ("d.com", Click),
        ];
        assert_eq!(
            rules(false, &three).sentence(),
            "Runs on every website except 3 websites, and only when clicked on d.com"
        );
        assert_eq!(rules(true, &[]).sentence(), "Runs nowhere until you add a website");
        assert_eq!(
            rules(true, &[("a.com", On), ("b.com", On)]).sentence(),
            "Runs only on a.com and b.com"
        );
        assert_eq!(
            rules(true, &[("a.com", Click)]).sentence(),
            "Runs only when clicked, on a.com"
        );
    }

    #[test]
    fn names_a_page_and_reads_well() {
        assert_eq!(site_of("https://www.youtube.com/watch").as_deref(), Some("youtube.com"));
        assert_eq!(site_of("http://localhost:3000/").as_deref(), Some("localhost:3000"));
        assert_eq!(site_of("file:///a.html").as_deref(), Some(FILES));
        assert_eq!(site_of("about:newtab"), None);
        assert_eq!(site_of("chrome-extension://abc/x.html"), None);
        assert_eq!(display_site("xn--mnchen-3ya.de:81"), "münchen.de:81");
        assert_eq!(display_site("[::1]:80"), "[::1]:80");
    }

    #[test]
    fn json_goes_there_and_back() {
        let r = SiteRules {
            revision: 4,
            ..rules(true, &[("a.com", On), ("b.com", Click), ("c.com", Off)])
        };
        assert_eq!(SiteRules::from_json(&r.to_json()), r);
        assert_eq!(SiteRules::from_json(&Value::Null), SiteRules::default());
    }

    #[test]
    fn suggests_the_sites_an_extension_names() {
        let mut ext = crate::modules::sample_extensions().remove(0);
        ext.permissions = [
            "tabs",
            "<all_urls>",
            "*://*/*",
            "*://*.youtube.com/*",
            "https://www.youtube.com/*",
            "file:///*",
        ]
        .map(str::to_string)
        .to_vec();
        assert_eq!(sites_named_by(&ext), ["youtube.com"]);
    }
}
