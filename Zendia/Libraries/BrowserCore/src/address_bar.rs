/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Address bar URL-or-search classification, result providers and ranking, and command palette fuzzy matching.
//!
//! All result computation lives in `BrowserCore` so both the Freya UI and `UI/Headless` share identical behavior.

use crate::commands::CommandDescriptor;
use crate::contributions::{ContributionId, ContributionSource, PaletteEntry};
use crate::model::{BookmarkId, BrowserModel, FolderId, HistoryEntryId, SpaceId, TabId, TabKind, ThemeScheme};
use std::collections::HashSet;
use std::net::Ipv4Addr;
use zendia_keymap::KeyTable;

/// Default search URL template when no engine is configured.
pub const DEFAULT_SEARCH_ENGINE_NAME: &str = "Google";
pub const DEFAULT_SEARCH_ENGINE_URL: &str = "https://www.google.com/search?q=%s";
pub const DEFAULT_SEARCH_SUGGESTIONS_URL: &str = "https://www.google.com/complete/search?client=chrome&q=%s";

/// Maximum address bar popup rows (`browser.urlbar.maxRichResults` in Firefox 160).
pub const MAX_RICH_RESULTS: usize = 10;
/// Maximum characters before low-result search suggestion suppression kicks in (`maxCharsForSearchSuggestions`).
pub const MAX_CHARS_FOR_SEARCH_SUGGESTIONS: usize = 100;
/// Remote suggestion timeout in milliseconds (`browser.search.suggest.timeout`).
pub const REMOTE_SUGGESTIONS_TIMEOUT_MS: u64 = 500;
/// Minimum interval between consecutive remote suggestion requests (`Autocomplete.cpp`).
pub const REMOTE_SUGGESTIONS_THROTTLE_MS: u64 = 100;
/// Maximum remote suggestions shown alongside competing local results (Firefox flex 4 ratio).
pub const MAX_REMOTE_SUGGESTIONS_MIXED: usize = 4;

/// Known built-in search engines matching Ladybird's `Libraries/LibWebView/SearchEngine.cpp`.
const BUILTIN_SEARCH_ENGINES: &[(&str, &str, Option<&str>)] = &[
    (
        "Google",
        "https://www.google.com/search?q=%s",
        Some("https://www.google.com/complete/search?client=chrome&q=%s"),
    ),
    (
        "DuckDuckGo",
        "https://duckduckgo.com/?q=%s",
        Some("https://duckduckgo.com/ac/?q=%s&type=list"),
    ),
    (
        "Kagi",
        "https://kagi.com/search?q=%s",
        Some("https://kagisuggest.com/api/autosuggest?q=%s"),
    ),
    (
        "Bing",
        "https://www.bing.com/search?q=%s",
        Some("https://www.bing.com/osjson.aspx?query=%s"),
    ),
    (
        "Brave",
        "https://search.brave.com/search?q=%s",
        Some("https://search.brave.com/api/suggest?q=%s"),
    ),
    (
        "Ecosia",
        "https://ecosia.org/search?q=%s",
        Some("https://ac.ecosia.org/autocomplete?q=%s&type=list"),
    ),
    ("Mojeek", "https://www.mojeek.com/search?q=%s", None),
    (
        "Qwant",
        "https://www.qwant.com/?q=%s&t=web",
        Some("https://api.qwant.com/api/suggest/?client=opensearch&q=%s"),
    ),
    (
        "Startpage",
        "https://startpage.com/search?q=%s",
        Some("https://www.startpage.com/osuggestions?q=%s"),
    ),
    (
        "Yahoo",
        "https://search.yahoo.com/search?p=%s",
        Some("https://search.yahoo.com/sugg/gossip/gossip-us-ura/?output=fxjson&command=%s"),
    ),
    (
        "Yandex",
        "https://yandex.com/search/?text=%s",
        Some("https://suggest.yandex.com/suggest-ff.cgi?part=%s&uil=en&v=3"),
    ),
];

/// Schemes accepted without an authority/host component.
const SCHEMES_WITHOUT_HOST: &[&str] = &["about", "data", "file", "javascript", "blob", "view-source", "mailto"];

/// Known explicit URL schemes with `scheme://` authority.
const SCHEMES_WITH_AUTHORITY: &[&str] = &[
    "http",
    "https",
    "ftp",
    "ftps",
    "file",
    "ws",
    "wss",
    "ladybird",
    "chrome-extension",
    "moz-extension",
];

// Fuzzy scoring constants matching Zen's action provider ranking.
const EXACT_MATCH_SCORE: i32 = 1_000_000;
const PREFIX_MATCH_SCORE: i32 = 100_000;
const INLINE_ACTION_MIN_SCORE: i32 = 92;
const PALETTE_MIN_SCORE: i32 = 30;

/// Profile setting describing the active default search engine owned by `BrowserCore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEngine {
    pub name: String,
    /// Search URL template containing `%s` where the encoded query is substituted.
    pub search_url: String,
    /// Optional OpenSearch suggestions URL template containing `%s`.
    pub suggestions_url: Option<String>,
}

impl Default for SearchEngine {
    fn default() -> Self {
        Self {
            name: DEFAULT_SEARCH_ENGINE_NAME.to_string(),
            search_url: DEFAULT_SEARCH_ENGINE_URL.to_string(),
            suggestions_url: Some(DEFAULT_SEARCH_SUGGESTIONS_URL.to_string()),
        }
    }
}

impl SearchEngine {
    pub fn new(name: impl Into<String>, search_url: impl Into<String>) -> Self {
        let name = name.into();
        let search_url = search_url.into();
        let suggestions_url = BUILTIN_SEARCH_ENGINES
            .iter()
            .find(|(builtin_name, _, _)| builtin_name.eq_ignore_ascii_case(&name))
            .and_then(|(_, _, sug)| sug.map(str::to_string));
        Self {
            name,
            search_url,
            suggestions_url,
        }
    }

    pub fn with_suggestions_url(mut self, suggestions_url: Option<String>) -> Self {
        self.suggestions_url = suggestions_url.filter(|u| !u.trim().is_empty());
        self
    }

    /// Infers a [`SearchEngine`] name from a configured search URL template (such as Ladybird's settings).
    pub fn from_url(search_url: &str) -> Self {
        let trimmed = search_url.trim();
        if trimmed.is_empty() {
            return Self::default();
        }
        let lower = trimmed.to_ascii_lowercase();
        for &(name, template, suggestions) in BUILTIN_SEARCH_ENGINES {
            if lower == template.to_ascii_lowercase() || lower.contains(&format!("{}.", name.to_ascii_lowercase())) {
                return Self {
                    name: name.to_string(),
                    search_url: trimmed.to_string(),
                    suggestions_url: suggestions.map(str::to_string),
                };
            }
        }
        Self {
            name: "Web".to_string(),
            search_url: trimmed.to_string(),
            suggestions_url: None,
        }
    }

    /// Lists Zendia's built-in search engine presets.
    pub fn builtin_engines() -> Vec<Self> {
        BUILTIN_SEARCH_ENGINES
            .iter()
            .map(|&(name, url, sug)| Self {
                name: name.to_string(),
                search_url: url.to_string(),
                suggestions_url: sug.map(str::to_string),
            })
            .collect()
    }

    /// Whether it's one of [`Self::builtin_engines`], which the engine knows by their names too.
    pub fn is_builtin(&self) -> bool {
        BUILTIN_SEARCH_ENGINES.iter().any(|(name, _, _)| *name == self.name)
    }

    /// Whether this search engine has a configured suggestions endpoint.
    pub fn supports_suggestions(&self) -> bool {
        self.suggestions_url.as_deref().is_some_and(|u| u.contains("%s"))
    }

    /// Builds a navigable search URL by percent-encoding `query` into `search_url`.
    pub fn search_url_for(&self, query: &str) -> String {
        let encoded = form_url_encode(query.trim());
        if self.search_url.contains("%s") {
            self.search_url.replace("%s", &encoded)
        } else {
            format!("{}{encoded}", self.search_url)
        }
    }
}

/// Latest remote search suggestions fetched for the address bar.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchSuggestionsState {
    pub query: String,
    pub engine_name: String,
    pub items: Vec<String>,
    /// Tracks a long query (`> MAX_CHARS_FOR_SEARCH_SUGGESTIONS`) that returned 0 remote suggestions so extending it
    /// avoids redundant network requests (`UrlbarProviderSearchSuggestions._lastLowResultsSearchSuggestion`).
    pub last_low_results_query: Option<String>,
}

/// Firefox's `looksLikeUrl` check (`UrlbarProviderSearchSuggestions.sys.mjs:58-67`): single word without spaces
/// containing `/`, `@`, `:`, `[`, or `.`.
pub fn looks_like_url_for_suggestions(input: &str) -> bool {
    let trimmed = input.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return false;
    }
    trimmed.contains('/')
        || trimmed.contains('@')
        || trimmed.contains(':')
        || trimmed.contains('[')
        || trimmed.contains('.')
}

/// Decides whether remote search suggestions should be fetched for `query` under Firefox 160's rules
/// (`UrlbarProviderSearchSuggestions.sys.mjs` + `UrlbarQueryContext.mjs`), returning the sanitized query to send.
pub fn should_fetch_search_suggestions(
    query: &str,
    filter: AddressBarFilter,
    is_private: bool,
    settings: &crate::settings::BrowserSettings,
    engine: &SearchEngine,
    last_low_results_query: Option<&str>,
) -> Option<String> {
    if !matches!(filter, AddressBarFilter::All | AddressBarFilter::Search) {
        return None;
    }
    if !settings.search_suggestions_enabled {
        return None;
    }
    if is_private && !settings.search_suggestions_in_private {
        return None;
    }
    if !engine.supports_suggestions() {
        return None;
    }

    let trimmed = query.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_CHARS_FOR_SEARCH_SUGGESTIONS {
        return None;
    }
    // Engine token aliases (`@google ...`) are handled locally without querying the default engine.
    if filter == AddressBarFilter::All && trimmed.starts_with('@') {
        return None;
    }

    let in_search_mode = filter == AddressBarFilter::Search;
    if !in_search_mode {
        // Firefox `UrlbarQueryContext.allowRemoteResults`: single-character queries don't fetch remote suggestions.
        if trimmed.chars().count() < 2 {
            return None;
        }
        // Avoid disclosing URLs, origins, intranet hosts, or credentials to search engines.
        if looks_like_url_for_suggestions(trimmed) {
            return None;
        }
        if matches!(
            classify_location_input(trimmed, engine),
            Some(LocationInputKind::Url { .. })
        ) {
            return None;
        }
        if let Some(low) = last_low_results_query
            && trimmed.len() > low.len()
            && trimmed.starts_with(low)
        {
            return None;
        }
    }

    Some(trimmed.to_string())
}

/// Parses an OpenSearch JSON suggestion payload (`["query", ["sug1", "sug2", ...]]`), applying Firefox's filters
/// (drops URL-like suggestions, empty entries, exact duplicates of `query`, and duplicate suggestions).
pub fn parse_opensearch_suggestions(body: &[u8], query: &str) -> Vec<String> {
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = json.as_array() else {
        return Vec::new();
    };
    let Some(list) = arr.get(1).and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let query_lower = query.trim().to_ascii_lowercase();
    let mut seen = HashSet::new();
    seen.insert(query_lower);

    let mut out = Vec::new();
    for item in list {
        let Some(raw) = item.as_str() else {
            continue;
        };
        let cleaned = raw.trim();
        if cleaned.is_empty() || looks_like_url_for_suggestions(cleaned) {
            continue;
        }
        let lower = cleaned.to_ascii_lowercase();
        if seen.insert(lower) {
            out.push(cleaned.to_string());
        }
    }
    out
}

/// Classification of raw text entered into the address bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocationInputKind {
    Url {
        normalized_url: String,
        display_url: String,
    },
    Search {
        query: String,
        search_url: String,
    },
}

/// Percent-encodes a query string in `application/x-www-form-urlencoded` format (` ` -> `+`).
fn form_url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for &byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            b' ' => out.push('+'),
            other => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(other >> 4) as usize] as char);
                out.push(HEX[(other & 0x0F) as usize] as char);
            }
        }
    }
    out
}

fn host_part(location: &str) -> &str {
    let end = location.find(['/', '?', '#']).unwrap_or(location.len());
    let authority = &location[..end];
    if authority.starts_with('[') {
        return authority.find(']').map(|idx| &authority[..=idx]).unwrap_or(authority);
    }
    if let Some((host, port)) = authority.rsplit_once(':')
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
    {
        return host;
    }
    authority
}

fn is_local_host(location: &str) -> bool {
    let host = host_part(location);
    let lower = host.to_ascii_lowercase();
    lower == "localhost"
        || lower.ends_with(".localhost")
        || host.parse::<Ipv4Addr>().is_ok()
        || (host.starts_with('[') && host.ends_with(']') && host.contains(':'))
}

fn looks_like_address(location: &str) -> bool {
    if location.contains(char::is_whitespace) {
        return false;
    }
    let host = host_part(location);
    if host.is_empty() {
        return false;
    }
    if is_local_host(location) {
        return true;
    }
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    // Reject invalid host characters while permitting standard DNS labels and punycode/IDN non-ASCII chars.
    host.chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '.' || !c.is_ascii())
}

fn parse_explicit_scheme(location: &str) -> Option<&str> {
    let (scheme, rest) = location.split_once(':')?;
    if scheme.is_empty() {
        return None;
    }
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    let lower = scheme.to_ascii_lowercase();
    if rest.starts_with("//") && SCHEMES_WITH_AUTHORITY.contains(&lower.as_str()) {
        return Some(scheme);
    }
    if SCHEMES_WITHOUT_HOST.contains(&lower.as_str()) || lower == "ladybird" {
        return Some(scheme);
    }
    None
}

/// Decides whether `input` should navigate directly to a URL or search using `engine`.
pub fn classify_location_input(input: &str, engine: &SearchEngine) -> Option<LocationInputKind> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(scheme) = parse_explicit_scheme(trimmed) {
        let lower_scheme = scheme.to_ascii_lowercase();
        let rest = &trimmed[scheme.len()..];
        let normalized_url = format!("{lower_scheme}{rest}");
        let display_url = trimmed.to_string();
        return Some(LocationInputKind::Url {
            normalized_url,
            display_url,
        });
    }

    if trimmed.starts_with('/') && !trimmed.contains(char::is_whitespace) {
        let normalized_url = format!("file://{trimmed}");
        return Some(LocationInputKind::Url {
            normalized_url: normalized_url.clone(),
            display_url: normalized_url,
        });
    }

    if looks_like_address(trimmed) {
        let scheme = if is_local_host(trimmed) { "http" } else { "https" };
        let normalized_url = format!("{scheme}://{trimmed}");
        return Some(LocationInputKind::Url {
            normalized_url,
            display_url: trimmed.to_string(),
        });
    }

    Some(LocationInputKind::Search {
        query: trimmed.to_string(),
        search_url: engine.search_url_for(trimmed),
    })
}

/// Resolves typed address bar text into the final URL to load using `engine`.
pub fn resolve_navigation_url(input: &str, engine: &SearchEngine) -> Option<String> {
    match classify_location_input(input, engine)? {
        LocationInputKind::Url { normalized_url, .. } => Some(normalized_url),
        LocationInputKind::Search { search_url, .. } => Some(search_url),
    }
}

/// Ladybird's internal pages that only work when the UI answers them as web UI pages (`about:history`,
/// `about:downloads`, `about:bookmarks`; upstream Qt registers them). Zendia shows the same data in the Library, so
/// going to one of them opens that Library section instead of an empty page.
pub fn internal_page_library_section(url: &str) -> Option<crate::library::LibrarySection> {
    let page = url.trim().strip_prefix("about:")?;
    let page = page.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    match page.as_str() {
        "history" => Some(crate::library::LibrarySection::History),
        "downloads" => Some(crate::library::LibrarySection::Downloads),
        "bookmarks" => Some(crate::library::LibrarySection::Bookmarks),
        _ => None,
    }
}

/// Returns true when `url` is `about:profiles` (with optional query/fragment), matching Firefox's profile manager page.
pub fn is_about_profiles(url: &str) -> bool {
    let Some(page) = url.trim().strip_prefix("about:") else {
        return false;
    };
    let page = page.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    page == "profiles"
}

/// Resolves clipboard text for `url.paste` (`p` / `P`), matching the old fork's `ZendiaNavigation.sys.mjs`:
/// trims surrounding whitespace, rejects empty or multi-line text, classifies URL vs search with `engine`, and allows
/// only `http://` and `https://` destinations.
pub fn resolve_clipboard_paste_url(raw: &str, engine: &SearchEngine) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\n') || trimmed.contains('\r') {
        return None;
    }
    let resolved = resolve_navigation_url(trimmed, engine)?;
    if resolved.starts_with("http://") || resolved.starts_with("https://") {
        Some(resolved)
    } else {
        None
    }
}

fn strip_bidi_and_controls(raw: &str) -> String {
    raw.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                )
        })
        .collect()
}

/// Formats a URL for concise display inside the in-sidebar address bar (Zen's domain-only single-toolbar style),
/// stripping URL userinfo (`https://trusted.example@evil.example`) and Unicode bidi overrides to prevent origin spoofing.
pub fn display_url_for_sidebar(url: &str) -> String {
    let cleaned = strip_bidi_and_controls(url);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "about:blank" || trimmed == "about:newtab" {
        return String::new();
    }
    if trimmed.len() >= 8
        && trimmed[..8].eq_ignore_ascii_case("https://")
        && let Ok(parsed) = url::Url::parse(trimmed)
        && let Some(host) = parsed.host_str()
    {
        let bare = host.strip_prefix("www.").unwrap_or(host);
        return match parsed.port() {
            Some(port) => format!("{bare}:{port}"),
            None => bare.to_string(),
        };
    }
    if trimmed.len() >= 7
        && trimmed[..7].eq_ignore_ascii_case("http://")
        && let Ok(parsed) = url::Url::parse(trimmed)
        && (!parsed.username().is_empty() || parsed.password().is_some())
        && let Some(host) = parsed.host_str()
    {
        let host_port = match parsed.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_string(),
        };
        let path = parsed.path().strip_suffix('/').unwrap_or(parsed.path());
        let mut out = format!("http://{host_port}{path}");
        if let Some(q) = parsed.query() {
            out.push('?');
            out.push_str(q);
        }
        return out;
    }
    let without_slash = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if let Some(rest) = without_slash.strip_prefix("https://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        let domain = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        return domain.strip_prefix("www.").unwrap_or(domain).to_string();
    }
    without_slash.to_string()
}

/// Formats a URL for secondary result row display (e.g. `https://www.wikipedia.org/` -> `wikipedia.org`),
/// stripping URL userinfo and Unicode bidi overrides to prevent origin spoofing.
pub fn display_url_for_result(url: &str) -> String {
    let cleaned = strip_bidi_and_controls(url);
    let trimmed = cleaned.trim();
    if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
        && let Ok(parsed) = url::Url::parse(trimmed)
        && (!parsed.username().is_empty() || parsed.password().is_some())
        && let Some(host) = parsed.host_str()
    {
        let bare = host.strip_prefix("www.").unwrap_or(host);
        let mut out = match parsed.port() {
            Some(port) => format!("{bare}:{port}"),
            None => bare.to_string(),
        };
        out.push_str(parsed.path());
        if let Some(q) = parsed.query() {
            out.push('?');
            out.push_str(q);
        }
        if let Some(f) = parsed.fragment() {
            out.push('#');
            out.push_str(f);
        }
        return out.strip_suffix('/').unwrap_or(&out).to_string();
    }
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let without_www = without_scheme.strip_prefix("www.").unwrap_or(without_scheme);
    without_www.strip_suffix('/').unwrap_or(without_www).to_string()
}

/// Semantic filter applied when opening the floating address bar from a restricted vim key (`<leader>,`,
/// `<leader>fb`, `<leader>fr`, `find.bookmarks`, `<leader>/`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AddressBarFilter {
    /// Standard omnibox searching URLs, default search engine, open tabs, bookmarks, history, and inline actions.
    #[default]
    All,
    /// Open tabs across all spaces (`<leader>,`, `<leader>fb`, `find.tabs`).
    Tabs,
    /// Browsing history (`<leader>fr`, `find.recent`).
    History,
    /// Bookmarks (`find.bookmarks`).
    Bookmarks,
    /// Forced web search using the default search engine (`<leader>/`, `search.web`).
    Search,
}

impl AddressBarFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Tabs => "tabs",
            Self::History => "history",
            Self::Bookmarks => "bookmarks",
            Self::Search => "search",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "all" => Some(Self::All),
            "tabs" | "openpage" => Some(Self::Tabs),
            "history" | "recent" => Some(Self::History),
            "bookmarks" | "bookmark" => Some(Self::Bookmarks),
            "search" | "web" => Some(Self::Search),
            _ => None,
        }
    }

    /// Label shown on the leading mode chip in the floating address bar, or `None` for standard `All` mode.
    pub fn chip_label(self, engine: &SearchEngine) -> Option<String> {
        match self {
            Self::All => None,
            Self::Tabs => Some("Tabs".to_string()),
            Self::History => Some("History".to_string()),
            Self::Bookmarks => Some("Bookmarks".to_string()),
            Self::Search => Some(engine.name.clone()),
        }
    }
}

/// Semantic kind of one row returned by the address bar result providers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddressBarResultKind {
    Search {
        query: String,
        engine_name: String,
        search_url: String,
    },
    NavigateUrl {
        url: String,
        display_url: String,
    },
    SwitchToTab {
        tab_id: TabId,
        space_id: Option<SpaceId>,
        space_name: Option<String>,
        url: String,
    },
    SyncedTab {
        url: String,
        device_id: String,
        device_name: String,
        device_type: crate::sync::SyncDeviceType,
    },
    History {
        entry_id: HistoryEntryId,
        url: String,
    },
    Bookmark {
        bookmark_id: BookmarkId,
        url: String,
    },
    Folder {
        folder_id: FolderId,
        space_id: SpaceId,
        space_name: String,
    },
    Action {
        command: String,
        command_args: Vec<(String, String)>,
        shortcut_hint: Option<String>,
    },
}

/// One ranked result row computed by `BrowserCore` for the address bar dropdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddressBarResult {
    pub id: String,
    pub kind: AddressBarResultKind,
    pub title: String,
    pub subtitle: Option<String>,
    pub icon: Option<String>,
    pub score: i32,
    /// True for the primary heuristic top row (search or direct URL) that receives Zen's accent selection highlight.
    pub heuristic: bool,
    pub shortcut_hint: Option<String>,
    /// Trailing action chip text (such as `"Switch to Tab"` or `"Open"`).
    pub badge_text: Option<String>,
    /// Optional accent RGB tint for the trailing action pill (used for workspace switch pills).
    pub badge_accent: Option<(u8, u8, u8)>,
}

/// One filtered and ranked item computed by `BrowserCore` for the command palette / Actions mode.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedPaletteItem {
    pub id: String,
    pub title: String,
    pub detail: Option<String>,
    pub category: String,
    pub icon: Option<String>,
    pub command: String,
    pub command_args: Vec<(String, String)>,
    pub shortcut_hint: Option<String>,
    pub badge_text: Option<String>,
    pub badge_accent: Option<(u8, u8, u8)>,
    pub score: i32,
}

/// VS Code / Zen-style fuzzy match scorer.
///
/// Exact case-insensitive matches score `1_000_000`, prefix matches score `100_000 + query.len()`, and ordered
/// subsequence matches earn bonuses for word boundaries and consecutive runs. Returns `0` when `query` is not a
/// subsequence of `target`.
pub fn fuzzy_score(target: &str, query: &str) -> i32 {
    let target_trim = target.trim();
    let query_trim = query.trim();
    if target_trim.is_empty() || query_trim.is_empty() {
        return 0;
    }
    if target_trim.is_ascii() && query_trim.is_ascii() {
        let target_bytes = target_trim.as_bytes();
        let query_bytes = query_trim.as_bytes();
        if query_bytes.len() > target_bytes.len() {
            return 0;
        }
        if target_bytes.len() == query_bytes.len() && target_bytes.eq_ignore_ascii_case(query_bytes) {
            return EXACT_MATCH_SCORE;
        }
        if target_bytes[..query_bytes.len()].eq_ignore_ascii_case(query_bytes) {
            return PREFIX_MATCH_SCORE + query_bytes.len() as i32;
        }

        let mut score: i32 = 0;
        let mut query_idx = 0usize;
        let mut last_match: Option<usize> = None;
        let mut consecutive = 0i32;

        for (target_idx, &b) in target_bytes.iter().enumerate() {
            if query_idx < query_bytes.len() && b.eq_ignore_ascii_case(&query_bytes[query_idx]) {
                let mut bonus = 10;
                if target_idx == 0 || matches!(target_bytes[target_idx - 1], b' ' | b'-' | b'_' | b'.' | b'/' | b':') {
                    bonus += 15;
                }
                if last_match.is_some_and(|prev| prev + 1 == target_idx) {
                    consecutive += 1;
                    bonus += 20 * consecutive;
                } else {
                    consecutive = 0;
                }
                if let Some(prev) = last_match {
                    let distance = (target_idx - prev) as i32;
                    bonus -= (distance - 1).min(10);
                }
                score += bonus;
                last_match = Some(target_idx);
                query_idx += 1;
            }
        }

        return if query_idx == query_bytes.len() {
            score.max(1)
        } else {
            0
        };
    }

    let target_chars: Vec<char> = target_trim.to_lowercase().chars().collect();
    let query_chars: Vec<char> = query_trim.to_lowercase().chars().collect();
    if query_chars.len() > target_chars.len() {
        return 0;
    }
    if target_chars == query_chars {
        return EXACT_MATCH_SCORE;
    }
    if target_chars.starts_with(&query_chars) {
        return PREFIX_MATCH_SCORE + query_chars.len() as i32;
    }

    let mut score: i32 = 0;
    let mut query_idx = 0usize;
    let mut last_match: Option<usize> = None;
    let mut consecutive = 0i32;

    for (target_idx, &ch) in target_chars.iter().enumerate() {
        if query_idx < query_chars.len() && ch == query_chars[query_idx] {
            let mut bonus = 10;
            if target_idx == 0 || matches!(target_chars[target_idx - 1], ' ' | '-' | '_' | '.' | '/' | ':') {
                bonus += 15;
            }
            if last_match.is_some_and(|prev| prev + 1 == target_idx) {
                consecutive += 1;
                bonus += 20 * consecutive;
            } else {
                consecutive = 0;
            }
            if let Some(prev) = last_match {
                let distance = (target_idx - prev) as i32;
                bonus -= (distance - 1).min(10);
            }
            score += bonus;
            last_match = Some(target_idx);
            query_idx += 1;
        }
    }

    if query_idx == query_chars.len() {
        score.max(1)
    } else {
        0
    }
}

fn token_match_score(tokens: &[String], title: &str, url: &str) -> i32 {
    if tokens.is_empty() {
        return 0;
    }
    let title_lower = title.to_lowercase();
    let url_lower = url.to_lowercase();
    let combined = format!("{title_lower} {url_lower}");
    if !tokens.iter().all(|tok| combined.contains(tok.as_str())) {
        return 0;
    }
    let mut score = 200;
    let joined = tokens.join(" ");
    if title_lower == joined {
        score += 400;
    } else if title_lower.starts_with(&joined) {
        score += 250;
    } else if title_lower.contains(&joined) {
        score += 140;
    }
    let display = display_url_for_result(url).to_lowercase();
    if display.starts_with(&joined) {
        score += 220;
    } else if url_lower.contains(&joined) {
        score += 90;
    }
    score
}

fn normalize_url_key(url: &str) -> String {
    url.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn shortcut_display_rank(sequence: &zendia_keymap::KeySequence) -> u8 {
    let Some(first) = sequence.strokes().first() else {
        return 100;
    };
    let is_super = first.modifiers.contains(zendia_keymap::KeyModifiers::SUPER);
    let is_fn_key = matches!(first.key, zendia_keymap::KeyCode::F(_));
    match (is_super, is_fn_key) {
        (false, false) => 0,
        (false, true) => 1,
        (true, false) => 2,
        (true, true) => 3,
    }
}

/// Resolves a human-readable shortcut for `(command, args)` from `key_table`, preferring bindings whose arguments
/// match `args` when a command has multiple bindings (such as `navigation.reload` with and without `bypass_cache`).
pub fn shortcut_for_command_with_args(
    key_table: &KeyTable,
    command: &str,
    args: &[(String, String)],
) -> Option<String> {
    let mut best_exact: Option<(u8, String)> = None;
    let mut best_fallback: Option<(u8, String)> = None;
    for binding in key_table.bindings() {
        if binding.invocation.command != command {
            continue;
        }
        let binding_args = binding.invocation.args_as_pairs();
        let rank = shortcut_display_rank(&binding.keys);
        if binding_args == args || (args.is_empty() && binding_args.is_empty()) {
            if best_exact.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank) {
                best_exact = Some((rank, binding.keys.display_human()));
            }
        } else if args.is_empty() && best_fallback.as_ref().is_none_or(|(best_rank, _)| rank < *best_rank) {
            best_fallback = Some((rank, binding.keys.display_human()));
        }
    }
    best_exact.or(best_fallback).map(|(_, display)| display)
}

/// Computes ranked address bar results for `query` from the browser core model (open tabs across all spaces,
/// bookmarks, browsing history, default search engine, URL classification, and inline quick actions).
pub fn query_address_bar(
    model: &BrowserModel,
    query: &str,
    key_table: Option<&KeyTable>,
    max_results: usize,
) -> Vec<AddressBarResult> {
    query_address_bar_filtered(model, query, AddressBarFilter::All, key_table, max_results)
}

/// Computes ranked address bar results restricted to `filter` (`NAV-18`).
pub fn query_address_bar_filtered(
    model: &BrowserModel,
    query: &str,
    filter: AddressBarFilter,
    key_table: Option<&KeyTable>,
    max_results: usize,
) -> Vec<AddressBarResult> {
    if max_results == 0 {
        return Vec::new();
    }

    let trimmed = query.trim();
    let tokens: Vec<String> = trimmed.split_whitespace().map(|part| part.to_lowercase()).collect();

    match filter {
        AddressBarFilter::Search => {
            if trimmed.is_empty() {
                return Vec::new();
            }
            let mut out = vec![AddressBarResult {
                id: format!("search:{trimmed}"),
                kind: AddressBarResultKind::Search {
                    query: trimmed.to_string(),
                    engine_name: model.search_engine.name.clone(),
                    search_url: model.search_engine.search_url_for(trimmed),
                },
                title: trimmed.to_string(),
                subtitle: Some(format!("Search with {}", model.search_engine.name)),
                icon: Some("search".to_string()),
                score: EXACT_MATCH_SCORE,
                heuristic: true,
                shortcut_hint: None,
                badge_text: None,
                badge_accent: None,
            }];
            let suggestions = matching_remote_suggestions(model, trimmed);
            for suggestion in suggestions.into_iter().take(max_results.saturating_sub(1)) {
                out.push(AddressBarResult {
                    id: format!("suggest:{suggestion}"),
                    kind: AddressBarResultKind::Search {
                        query: suggestion.clone(),
                        engine_name: model.search_engine.name.clone(),
                        search_url: model.search_engine.search_url_for(&suggestion),
                    },
                    title: suggestion,
                    subtitle: Some(format!("Search with {}", model.search_engine.name)),
                    icon: Some("search".to_string()),
                    score: 500,
                    heuristic: false,
                    shortcut_hint: None,
                    badge_text: None,
                    badge_accent: None,
                });
            }
            return out;
        }
        AddressBarFilter::Tabs => {
            let active_tab_id = model.active_tab;
            let active_space_id = model.active_space;
            let mut candidate_tabs: Vec<_> = model.tabs.iter().collect();
            candidate_tabs.sort_by_key(|tab| {
                let is_active = Some(tab.id) == active_tab_id;
                let same_space = tab.space_id == active_space_id || tab.space_id.is_none();
                (is_active, !same_space, tab.id.0)
            });
            let mut out = Vec::new();
            for tab in candidate_tabs {
                if model.is_glance_tab(tab.id) {
                    continue;
                }
                if tab.url.is_empty() || tab.url == "about:blank" || tab.url == "about:newtab" {
                    continue;
                }
                let title = tab.display_title();
                let match_score = if tokens.is_empty() {
                    200
                } else {
                    let s = token_match_score(&tokens, &title, &tab.url);
                    if s == 0 {
                        continue;
                    }
                    s
                };
                let space_name = tab
                    .space_id
                    .filter(|&sid| Some(sid) != active_space_id)
                    .and_then(|sid| model.space(sid))
                    .map(|space| space.name.clone());
                let space_bonus = if tab.space_id == active_space_id || tab.space_id.is_none() {
                    60
                } else {
                    0
                };
                out.push(AddressBarResult {
                    id: format!("tab:{}", tab.id.0),
                    kind: AddressBarResultKind::SwitchToTab {
                        tab_id: tab.id,
                        space_id: tab.space_id,
                        space_name: space_name.clone(),
                        url: tab.url.clone(),
                    },
                    title,
                    subtitle: Some(space_name.unwrap_or_else(|| display_url_for_result(&tab.url))),
                    icon: tab.favicon.clone().or_else(|| Some("globe".to_string())),
                    score: 800 + match_score + space_bonus,
                    heuristic: false,
                    shortcut_hint: None,
                    badge_text: Some("Switch to Tab".to_string()),
                    badge_accent: None,
                });
            }
            if model.sync.sync_enabled && model.sync.engines.tabs {
                for device in &model.sync.synced_tabs {
                    let device_icon = match device.device_type {
                        crate::sync::SyncDeviceType::Mobile => "device-phone",
                        crate::sync::SyncDeviceType::Tablet => "device-tablet",
                        _ => "device-desktop",
                    };
                    for remote_tab in &device.tabs {
                        if remote_tab.url.is_empty() {
                            continue;
                        }
                        let title = if remote_tab.title.trim().is_empty() {
                            display_url_for_result(&remote_tab.url)
                        } else {
                            remote_tab.title.clone()
                        };
                        let match_score = if tokens.is_empty() {
                            160
                        } else {
                            let s = token_match_score(&tokens, &title, &remote_tab.url);
                            if s == 0 {
                                continue;
                            }
                            s
                        };
                        out.push(AddressBarResult {
                            id: format!("synced-tab:{}:{}", device.device_id, remote_tab.url),
                            kind: AddressBarResultKind::SyncedTab {
                                url: remote_tab.url.clone(),
                                device_id: device.device_id.clone(),
                                device_name: device.device_name.clone(),
                                device_type: device.device_type,
                            },
                            title,
                            subtitle: Some(display_url_for_result(&remote_tab.url)),
                            icon: Some(device_icon.to_string()),
                            score: 700 + match_score,
                            heuristic: false,
                            shortcut_hint: None,
                            badge_text: Some(device.device_name.clone()),
                            badge_accent: None,
                        });
                    }
                }
            }
            out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            out.truncate(max_results);
            return out;
        }
        AddressBarFilter::History => {
            let mut history: Vec<_> = model.history.iter().collect();
            history.sort_by(|a, b| {
                b.visited_at_unix
                    .cmp(&a.visited_at_unix)
                    .then_with(|| b.visit_count.cmp(&a.visit_count))
            });
            let mut seen_urls = HashSet::new();
            let mut out = Vec::new();
            for entry in history {
                let match_score = if tokens.is_empty() {
                    200
                } else {
                    let s = token_match_score(&tokens, &entry.title, &entry.url);
                    if s == 0 {
                        continue;
                    }
                    s
                };
                if !seen_urls.insert(normalize_url_key(&entry.url)) {
                    continue;
                }
                let visit_bonus = (entry.visit_count as i32 * 4).min(120);
                out.push(AddressBarResult {
                    id: format!("history:{}", entry.id.0),
                    kind: AddressBarResultKind::History {
                        entry_id: entry.id,
                        url: entry.url.clone(),
                    },
                    title: entry.title.clone(),
                    subtitle: Some(display_url_for_result(&entry.url)),
                    icon: Some("history".to_string()),
                    score: 400 + match_score + visit_bonus,
                    heuristic: false,
                    shortcut_hint: None,
                    badge_text: None,
                    badge_accent: None,
                });
            }
            if !tokens.is_empty() {
                out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            }
            out.truncate(max_results);
            return out;
        }
        AddressBarFilter::Bookmarks => {
            let mut seen_urls = HashSet::new();
            let mut out = Vec::new();
            for bookmark in &model.bookmarks {
                let match_score = if tokens.is_empty() {
                    200
                } else {
                    let s = token_match_score(&tokens, &bookmark.title, &bookmark.url);
                    if s == 0 {
                        continue;
                    }
                    s
                };
                if !seen_urls.insert(normalize_url_key(&bookmark.url)) {
                    continue;
                }
                out.push(AddressBarResult {
                    id: format!("bookmark:{}", bookmark.id.0),
                    kind: AddressBarResultKind::Bookmark {
                        bookmark_id: bookmark.id,
                        url: bookmark.url.clone(),
                    },
                    title: bookmark.title.clone(),
                    subtitle: Some(display_url_for_result(&bookmark.url)),
                    icon: bookmark.favicon.clone().or_else(|| Some("bookmark".to_string())),
                    score: 600 + match_score,
                    heuristic: false,
                    shortcut_hint: None,
                    badge_text: None,
                    badge_accent: None,
                });
            }
            if !tokens.is_empty() {
                out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            }
            out.truncate(max_results);
            return out;
        }
        AddressBarFilter::All => {}
    }

    // Empty query: show top sites / bookmarks and most-visited history entries (as Zen's floating empty bar does).
    if trimmed.is_empty() {
        let mut results = Vec::new();
        let mut seen_urls = HashSet::new();

        for bookmark in &model.bookmarks {
            let key = normalize_url_key(&bookmark.url);
            if !seen_urls.insert(key) {
                continue;
            }
            results.push(AddressBarResult {
                id: format!("bookmark:{}", bookmark.id.0),
                kind: AddressBarResultKind::Bookmark {
                    bookmark_id: bookmark.id,
                    url: bookmark.url.clone(),
                },
                title: bookmark.title.clone(),
                subtitle: Some(display_url_for_result(&bookmark.url)),
                icon: bookmark.favicon.clone().or_else(|| Some("bookmark".to_string())),
                score: 500,
                heuristic: false,
                shortcut_hint: None,
                badge_text: None,
                badge_accent: None,
            });
            if results.len() >= max_results {
                return results;
            }
        }

        let mut history: Vec<_> = model.history.iter().collect();
        history.sort_by(|a, b| {
            b.visit_count
                .cmp(&a.visit_count)
                .then_with(|| b.visited_at_unix.cmp(&a.visited_at_unix))
        });

        for entry in history {
            let key = normalize_url_key(&entry.url);
            if !seen_urls.insert(key) {
                continue;
            }
            results.push(AddressBarResult {
                id: format!("history:{}", entry.id.0),
                kind: AddressBarResultKind::History {
                    entry_id: entry.id,
                    url: entry.url.clone(),
                },
                title: entry.title.clone(),
                subtitle: Some(display_url_for_result(&entry.url)),
                icon: Some("history".to_string()),
                score: 300 + entry.visit_count as i32,
                heuristic: false,
                shortcut_hint: None,
                badge_text: None,
                badge_accent: None,
            });
            if results.len() >= max_results {
                break;
            }
        }

        return results;
    }

    let mut results = Vec::new();
    let mut seen_urls = HashSet::new();

    // 1. Primary heuristic row: direct URL navigation or default search engine query.
    if let Some(classified) = classify_location_input(trimmed, &model.search_engine) {
        match classified {
            LocationInputKind::Url {
                normalized_url,
                display_url,
            } => {
                seen_urls.insert(normalize_url_key(&normalized_url));
                results.push(AddressBarResult {
                    id: format!("url:{normalized_url}"),
                    kind: AddressBarResultKind::NavigateUrl {
                        url: normalized_url,
                        display_url: display_url.clone(),
                    },
                    title: display_url,
                    subtitle: Some("Visit".to_string()),
                    icon: Some("globe".to_string()),
                    score: EXACT_MATCH_SCORE,
                    heuristic: true,
                    shortcut_hint: None,
                    badge_text: None,
                    badge_accent: None,
                });
            }
            LocationInputKind::Search { query, search_url } => {
                results.push(AddressBarResult {
                    id: format!("search:{query}"),
                    kind: AddressBarResultKind::Search {
                        query: query.clone(),
                        engine_name: model.search_engine.name.clone(),
                        search_url,
                    },
                    title: query,
                    subtitle: Some(format!("Search with {}", model.search_engine.name)),
                    icon: Some("search".to_string()),
                    score: EXACT_MATCH_SCORE,
                    heuristic: true,
                    shortcut_hint: None,
                    badge_text: None,
                    badge_accent: None,
                });
            }
        }
    }

    let tokens: Vec<String> = trimmed.split_whitespace().map(|part| part.to_lowercase()).collect();

    let mut secondary = Vec::new();

    // 2. Open tabs across ALL spaces ("Switch to Tab").
    let active_tab_id = model.active_tab;
    let active_space_id = model.active_space;
    let mut seen_tab_urls = HashSet::new();

    // Order active-space tabs before other spaces so active-space matches win deduplication.
    let mut candidate_tabs: Vec<_> = model.tabs.iter().collect();
    candidate_tabs.sort_by_key(|tab| {
        let same_space = tab.space_id == active_space_id || tab.space_id.is_none();
        (!same_space, tab.id.0)
    });

    for tab in candidate_tabs {
        if Some(tab.id) == active_tab_id {
            continue;
        }
        if tab.url.is_empty() || tab.url == "about:blank" || tab.url == "about:newtab" {
            continue;
        }
        let title = tab.display_title();
        let match_score = token_match_score(&tokens, &title, &tab.url);
        if match_score == 0 {
            continue;
        }
        let url_key = normalize_url_key(&tab.url);
        if !seen_tab_urls.insert(url_key.clone()) {
            continue;
        }
        seen_urls.insert(url_key);
        let space_name = tab
            .space_id
            .filter(|&sid| Some(sid) != active_space_id)
            .and_then(|sid| model.space(sid))
            .map(|space| space.name.clone());
        let space_bonus = if tab.space_id == active_space_id || tab.space_id.is_none() {
            60
        } else {
            0
        };
        secondary.push(AddressBarResult {
            id: format!("tab:{}", tab.id.0),
            kind: AddressBarResultKind::SwitchToTab {
                tab_id: tab.id,
                space_id: tab.space_id,
                space_name: space_name.clone(),
                url: tab.url.clone(),
            },
            title,
            subtitle: space_name,
            icon: tab.favicon.clone().or_else(|| Some("globe".to_string())),
            score: 800 + match_score + space_bonus,
            heuristic: false,
            shortcut_hint: None,
            badge_text: Some("Switch to Tab".to_string()),
            badge_accent: None,
        });
    }

    // 2a. Remote synced tabs across connected Firefox/Zendia devices.
    if model.sync.sync_enabled && model.sync.engines.tabs {
        for device in &model.sync.synced_tabs {
            let device_icon = match device.device_type {
                crate::sync::SyncDeviceType::Mobile => "device-phone",
                crate::sync::SyncDeviceType::Tablet => "device-tablet",
                _ => "device-desktop",
            };
            for remote_tab in &device.tabs {
                if remote_tab.url.is_empty() {
                    continue;
                }
                let title = if remote_tab.title.trim().is_empty() {
                    display_url_for_result(&remote_tab.url)
                } else {
                    remote_tab.title.clone()
                };
                let match_score = token_match_score(&tokens, &title, &remote_tab.url);
                if match_score == 0 {
                    continue;
                }
                let url_key = normalize_url_key(&remote_tab.url);
                if !seen_urls.insert(url_key) {
                    continue;
                }
                secondary.push(AddressBarResult {
                    id: format!("synced-tab:{}:{}", device.device_id, remote_tab.url),
                    kind: AddressBarResultKind::SyncedTab {
                        url: remote_tab.url.clone(),
                        device_id: device.device_id.clone(),
                        device_name: device.device_name.clone(),
                        device_type: device.device_type,
                    },
                    title,
                    subtitle: Some(display_url_for_result(&remote_tab.url)),
                    icon: Some(device_icon.to_string()),
                    score: 700 + match_score,
                    heuristic: false,
                    shortcut_hint: None,
                    badge_text: Some(device.device_name.clone()),
                    badge_accent: None,
                });
            }
        }
    }

    // 2b. Sidebar folders (matching ZenUBSidebarProvider.#addFolders).
    for folder in &model.folders {
        let space_name = model
            .space(folder.space_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "Space".to_string());
        let match_score = token_match_score(&tokens, &folder.name, &space_name);
        if match_score == 0 {
            continue;
        }
        let space_accent = model
            .space(folder.space_id)
            .and_then(|s| s.gradient.stops.first().copied());
        secondary.push(AddressBarResult {
            id: format!("folder:{}", folder.id.0),
            kind: AddressBarResultKind::Folder {
                folder_id: folder.id,
                space_id: folder.space_id,
                space_name: space_name.clone(),
            },
            title: folder.name.clone(),
            subtitle: Some(match model.folder_parent(folder.id) {
                Some(parent) => format!("{space_name} / {}", model.folder_path(parent)),
                None => format!("{space_name} / Folder"),
            }),
            icon: Some(if folder.icon.is_empty() {
                "folder".to_string()
            } else {
                folder.icon.clone()
            }),
            score: 650 + match_score,
            heuristic: false,
            shortcut_hint: None,
            badge_text: Some("Open".to_string()),
            badge_accent: space_accent,
        });
    }

    // 3. Bookmarks.
    for bookmark in &model.bookmarks {
        let match_score = token_match_score(&tokens, &bookmark.title, &bookmark.url);
        if match_score == 0 {
            continue;
        }
        let url_key = normalize_url_key(&bookmark.url);
        if !seen_urls.insert(url_key) {
            continue;
        }
        secondary.push(AddressBarResult {
            id: format!("bookmark:{}", bookmark.id.0),
            kind: AddressBarResultKind::Bookmark {
                bookmark_id: bookmark.id,
                url: bookmark.url.clone(),
            },
            title: bookmark.title.clone(),
            subtitle: Some(display_url_for_result(&bookmark.url)),
            icon: bookmark.favicon.clone().or_else(|| Some("bookmark".to_string())),
            score: 600 + match_score,
            heuristic: false,
            shortcut_hint: None,
            badge_text: None,
            badge_accent: None,
        });
    }

    // 4. Browsing history.
    for entry in &model.history {
        let match_score = token_match_score(&tokens, &entry.title, &entry.url);
        if match_score == 0 {
            continue;
        }
        let url_key = normalize_url_key(&entry.url);
        if !seen_urls.insert(url_key) {
            continue;
        }
        let visit_bonus = (entry.visit_count as i32 * 4).min(120);
        secondary.push(AddressBarResult {
            id: format!("history:{}", entry.id.0),
            kind: AddressBarResultKind::History {
                entry_id: entry.id,
                url: entry.url.clone(),
            },
            title: entry.title.clone(),
            subtitle: Some(display_url_for_result(&entry.url)),
            icon: Some("history".to_string()),
            score: 400 + match_score + visit_bonus,
            heuristic: false,
            shortcut_hint: None,
            badge_text: None,
            badge_accent: None,
        });
    }

    // 5. Inline quick actions (matching ZenUBActionsProvider: >= 3 chars, non-protocol, high score),
    //    including dynamic workspace-switch ("Focus on <Space>") and extension actions.
    let url_heuristic = matches!(
        results.first().map(|r| &r.kind),
        Some(AddressBarResultKind::NavigateUrl { .. })
    );
    // An address typed stays the result Enter goes to; a learned action leads only over a search.
    let mut prioritized_action = url_heuristic;
    // Actions keep their own places, as Zen's suggested indexes: right after the first result, lower for actions
    // passed over, whatever else fills the list.
    let mut placed_actions: Vec<(usize, AddressBarResult)> = Vec::new();
    if trimmed.len() >= 3 && parse_explicit_scheme(trimmed).is_none() {
        let mut action_matches: Vec<(i32, AddressBarResult)> = Vec::new();
        for entry in &model.contributions.palette_entries {
            if !is_palette_entry_available(model, entry) {
                continue;
            }
            let score = fuzzy_score(&entry.title, trimmed);
            if score > INLINE_ACTION_MIN_SCORE {
                let shortcut_hint = key_table
                    .and_then(|table| shortcut_for_command_with_args(table, &entry.command, &entry.command_args))
                    .or_else(|| entry.shortcut_hint.clone());
                action_matches.push((
                    score,
                    AddressBarResult {
                        id: format!("action:{}", entry.id.as_str()),
                        kind: AddressBarResultKind::Action {
                            command: entry.command.clone(),
                            command_args: entry.command_args.clone(),
                            shortcut_hint: shortcut_hint.clone(),
                        },
                        title: entry.title.clone(),
                        subtitle: Some("Action".to_string()),
                        icon: entry.icon.clone().or_else(|| Some("run".to_string())),
                        score: 350 + score.min(300),
                        heuristic: false,
                        shortcut_hint,
                        badge_text: None,
                        badge_accent: None,
                    },
                ));
            }
        }
        let asked = asked_profile_action(model, trimmed, false);
        let asked_id = asked.as_ref().map(|item| item.id.clone());
        let others = dynamic_space_and_extension_actions(model)
            .into_iter()
            .filter(|item| Some(&item.id) != asked_id.as_ref())
            .map(|item| (fuzzy_score(&item.title, trimmed), item));
        let asked = asked.map(|item| (EXACT_MATCH_SCORE, item));
        for (score, dyn_item) in asked.into_iter().chain(others) {
            if score > INLINE_ACTION_MIN_SCORE {
                action_matches.push((
                    score,
                    AddressBarResult {
                        id: format!("action:{}", dyn_item.id),
                        kind: AddressBarResultKind::Action {
                            command: dyn_item.command,
                            command_args: dyn_item.command_args,
                            shortcut_hint: None,
                        },
                        title: dyn_item.title,
                        subtitle: dyn_item.detail,
                        icon: dyn_item.icon,
                        score: 360 + score.min(300),
                        heuristic: false,
                        shortcut_hint: None,
                        badge_text: dyn_item.badge_text,
                        badge_accent: dyn_item.badge_accent,
                    },
                ));
            }
        }
        // What the bar learned (Zen's results learner): actions you use come first, as the result Enter runs, and
        // actions you keep passing over sink.
        let learner = &model.results_learner;
        action_matches.sort_by(|a, b| {
            learner
                .score(&b.1.id)
                .cmp(&learner.score(&a.1.id))
                .then_with(|| b.0.cmp(&a.0))
                .then_with(|| a.1.title.cmp(&b.1.title))
        });
        for (_, mut item) in action_matches.into_iter().take(2) {
            if learner.prioritized(&item.id) && !prioritized_action {
                item.heuristic = true;
                prioritized_action = true;
                if let Some(search) = results.first_mut() {
                    search.heuristic = false;
                }
                results.insert(0, item);
                continue;
            }
            let place = 1 + learner.sink(&item.id) as usize + placed_actions.len();
            placed_actions.push((place, item));
        }
    }

    secondary.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    let remaining = max_results.saturating_sub(results.len() + placed_actions.len());

    // Merge remote search suggestions following Firefox's muxing rules:
    // - Only when the heuristic wasn't a direct URL navigation, suggestions are enabled (and allowed for private tabs),
    //   and suggestions match the current query.
    // - Flex budget: up to MAX_REMOTE_SUGGESTIONS_MIXED when competing with local results, expanding to fill unused
    //   slots up to `remaining` when there are fewer local results.
    let active_is_private = model.active_tab.is_some_and(|id| model.private_tabs.contains(&id));
    let allow_suggestions = model.settings.search_suggestions_enabled
        && (!active_is_private || model.settings.search_suggestions_in_private)
        && !url_heuristic;
    let remote = if allow_suggestions {
        matching_remote_suggestions(model, trimmed)
    } else {
        Vec::new()
    };

    if remote.is_empty() {
        results.extend(secondary.into_iter().take(remaining));
    } else {
        let remote_budget = if secondary.is_empty() {
            remaining
        } else {
            let local_need = secondary
                .len()
                .min(remaining.saturating_sub(MAX_REMOTE_SUGGESTIONS_MIXED));
            remaining.saturating_sub(local_need)
        };
        let taken_remote: Vec<AddressBarResult> = remote
            .into_iter()
            .take(remote_budget)
            .enumerate()
            .map(|(idx, suggestion)| AddressBarResult {
                id: format!("suggest:{suggestion}"),
                kind: AddressBarResultKind::Search {
                    query: suggestion.clone(),
                    engine_name: model.search_engine.name.clone(),
                    search_url: model.search_engine.search_url_for(&suggestion),
                },
                title: suggestion,
                subtitle: Some(format!("Search with {}", model.search_engine.name)),
                icon: Some("search".to_string()),
                score: 500 - idx as i32,
                heuristic: false,
                shortcut_hint: None,
                badge_text: None,
                badge_accent: None,
            })
            .collect();
        let local_slots = remaining.saturating_sub(taken_remote.len());
        results.extend(taken_remote);
        results.extend(secondary.into_iter().take(local_slots));
    }
    for (place, item) in placed_actions {
        let at = place.min(results.len());
        results.insert(at, item);
    }
    results
}

fn matching_remote_suggestions(model: &BrowserModel, trimmed_query: &str) -> Vec<String> {
    let state = &model.search_suggestions;
    if state.items.is_empty() || state.engine_name != model.search_engine.name {
        return Vec::new();
    }
    let q_lower = trimmed_query.to_ascii_lowercase();
    let stored_lower = state.query.trim().to_ascii_lowercase();
    if stored_lower.is_empty() {
        return Vec::new();
    }
    // Exact query match shows all suggestions; while typing ahead, keep suggestions that still start with the new text
    // (matching Ladybird's `drop_remote_suggestions_for_other_text`).
    let exact = stored_lower == q_lower;
    state
        .items
        .iter()
        .filter(|s| {
            let lower = s.to_ascii_lowercase();
            lower != q_lower && (exact || lower.starts_with(&q_lower))
        })
        .cloned()
        .collect()
}

fn palette_entry(
    id: &str,
    title: &str,
    detail: &str,
    category: &str,
    icon: &str,
    command: &str,
    command_args: Vec<(String, String)>,
) -> PaletteEntry {
    PaletteEntry {
        id: ContributionId::new(id),
        title: title.to_string(),
        detail: Some(detail.to_string()),
        category: category.to_string(),
        icon: Some(icon.to_string()),
        command: command.to_string(),
        command_args,
        shortcut_hint: None,
        source: ContributionSource::BuiltIn,
    }
}

/// Built-in palette contributions covering Zen's global actions (in Zen's top order) and Zendia panels.
pub fn builtin_palette_entries() -> Vec<PaletteEntry> {
    vec![
        palette_entry(
            "zen.action.toggle_compact_mode",
            "Toggle Compact Mode",
            "Hide or reveal toolbars and sidebar chrome",
            "View",
            "sidebar",
            "layout.toggle_compact_mode",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.open_theme_picker",
            "Open Theme Picker",
            "Customize the active space's gradient and theme",
            "Appearance",
            "palette",
            "theme.picker.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.open_library",
            "Open Library",
            "Browse spaces, downloads, history, and media",
            "Library",
            "library",
            "library.toggle",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.new_split_view",
            "New Split View",
            "Open a new split pane alongside the current page",
            "Layout",
            "split",
            "split.new_empty",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.unsplit_view",
            "Expand Current View",
            "Unsplit the active split view into separate tabs",
            "Layout",
            "unsplit",
            "split.unsplit",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.new_space",
            "New Space",
            "Create a new workspace",
            "Spaces",
            "new-space",
            "space.create_form.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.share_page",
            "Share Link…",
            "Create a share link for the current page",
            "Share",
            "share",
            "share.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.new_folder",
            "New Folder",
            "Create a tab folder in the active space",
            "Tabs",
            "new-folder",
            "folder.create",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.collapse_all_folders",
            "Collapse All Folders",
            "Collapse every tab folder in the active space",
            "Tabs",
            "chevron-up",
            "folder.collapse_all",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.expand_all_folders",
            "Expand All Folders",
            "Expand every tab folder in the active space",
            "Tabs",
            "chevron-down",
            "folder.expand_all",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.copy_current_url",
            "Copy Current URL",
            "Copy the active tab's address to the clipboard",
            "Navigation",
            "link",
            "address_bar.copy_current_url",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.settings",
            "Settings",
            "Open Zendia browser settings",
            "Application",
            "settings",
            "settings.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.import_browser_data",
            "Import Browser Data…",
            "Import bookmarks, history, passwords, and spaces from another browser or file",
            "Application",
            "import",
            "import.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.make_default_browser",
            "Make Zendia Default Browser",
            "Register Zendia as the operating system's default web browser",
            "Application",
            "default-browser",
            "default_browser.set",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.open_private_window",
            "Open Private Window",
            "Open a new private browsing window",
            "Window",
            "private-window",
            "window.new_private",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.new_profile",
            "New Profile",
            "Make a separate browser, with its own spaces, logins, extensions and settings",
            "Profiles",
            "account",
            "profiles.new",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.open_new_window",
            "Open New Window",
            "Open a new browser window",
            "Window",
            "window",
            "window.new",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.new_blank_window",
            "New Blank Window",
            "Open a new unsynced blank window",
            "Window",
            "window",
            "window.new_blank",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.pin_tab",
            "Pin Tab",
            "Pin the active tab to the current space",
            "Tabs",
            "pin",
            "tab.pin",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.unpin_tab",
            "Unpin Tab",
            "Unpin the active tab back to normal tabs",
            "Tabs",
            "unpin",
            "tab.unpin",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.open_space_routing",
            "Open Space Routing",
            "Configure automatic URL routing rules for spaces",
            "Spaces",
            "space-routing",
            "space_routing.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.next_space",
            "Next Space",
            "Switch to the next workspace",
            "Spaces",
            "chevron-right",
            "space.next",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.previous_space",
            "Previous Space",
            "Switch to the previous workspace",
            "Spaces",
            "chevron-left",
            "space.previous",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.close_tab",
            "Close Tab",
            "Close the active tab",
            "Tabs",
            "close",
            "tab.close",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.reopen_closed_tab",
            "Reopen Closed Tab",
            "Restore the most recently closed tab",
            "Tabs",
            "history",
            "tab.reopen_closed",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.duplicate_tab",
            "Duplicate Current Tab",
            "Open a duplicate of the active tab",
            "Tabs",
            "duplicate-tab",
            "tab.duplicate",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.reload_tab",
            "Reload Tab",
            "Reload the active tab",
            "Navigation",
            "reload",
            "navigation.reload",
            vec![("bypass_cache".to_string(), "false".to_string())],
        ),
        palette_entry(
            "zen.action.reload_tab_without_cache",
            "Reload Tab Without Cache",
            "Reload the active tab ignoring cached resources",
            "Navigation",
            "reload",
            "navigation.reload",
            vec![("bypass_cache".to_string(), "true".to_string())],
        ),
        palette_entry(
            "zen.action.next_tab",
            "Next Tab",
            "Switch to the next tab",
            "Tabs",
            "chevron-right",
            "tab.next",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.previous_tab",
            "Previous Tab",
            "Switch to the previous tab",
            "Tabs",
            "chevron-left",
            "tab.previous",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.capture_screenshot",
            "Capture Screenshot",
            "Capture a screenshot of the current page",
            "Page",
            "screenshot",
            "site.screenshot",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.toggle_tabs_on_right",
            "Toggle Tabs on Right",
            "Move the vertical sidebar between left and right",
            "View",
            "panel-right",
            "sidebar.toggle_side",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.add_to_essentials",
            "Add to Essentials",
            "Pin the active tab to the essentials grid",
            "Tabs",
            "add-to-essentials",
            "tab.add_to_essentials",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.remove_from_essentials",
            "Remove from Essentials",
            "Remove the active tab from the essentials grid",
            "Tabs",
            "remove-from-essentials",
            "tab.remove_from_essentials",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.find_in_page",
            "Find in Page",
            "Search text in the current page",
            "Page",
            "find-in-page",
            "page.find",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.manage_extensions",
            "Manage Extensions",
            "Open installed extensions and add-ons",
            "Extensions",
            "extension",
            "extensions.open",
            Vec::new(),
        ),
        palette_entry(
            "zen.action.theme_auto",
            "Switch to Automatic Appearance",
            "Follow the operating system color scheme",
            "Appearance",
            "auto-appearance",
            "theme.set",
            vec![("scheme".to_string(), "system".to_string())],
        ),
        palette_entry(
            "zen.action.theme_light",
            "Switch to Light Mode",
            "Use the Tokyonight Day light theme",
            "Appearance",
            "light",
            "theme.set",
            vec![("scheme".to_string(), "light".to_string())],
        ),
        palette_entry(
            "zen.action.theme_dark",
            "Switch to Dark Mode",
            "Use the Tokyonight Moon dark theme",
            "Appearance",
            "dark",
            "theme.set",
            vec![("scheme".to_string(), "dark".to_string())],
        ),
        palette_entry(
            "zen.action.print",
            "Print",
            "Print the current page",
            "Page",
            "print",
            "page.print",
            Vec::new(),
        ),
        palette_entry(
            "zendia.palette.new_tab",
            "New Tab",
            "Open a new tab in the current space",
            "Tabs",
            "new-tab",
            "tab.new",
            Vec::new(),
        ),
        palette_entry(
            "zendia.palette.download_url",
            "Download URL...",
            "Download a file directly from any HTTP or HTTPS address",
            "Downloads",
            "downloads",
            "download.prompt_url",
            Vec::new(),
        ),
        palette_entry(
            "zendia.palette.toggle_chat",
            "Toggle Agent Panel",
            "Open or close the active agent conversation",
            "Agents",
            "agent",
            "agent.toggle",
            Vec::new(),
        ),
        palette_entry(
            "zendia.palette.toggle_agents",
            "Toggle Agents Panel",
            "Open or close the cross-window agents roster panel",
            "Agents",
            "agents",
            "agents.toggle",
            Vec::new(),
        ),
        palette_entry(
            "zendia.palette.toggle_webchat",
            "Toggle Web Chat Panel",
            "Open ChatGPT, Gemini, or another chat site",
            "Web chat",
            "web-chat",
            "webchat.toggle",
            Vec::new(),
        ),
        palette_entry(
            "zendia.palette.show_onboarding",
            "Show onboarding",
            "Go through the first run again, from the beginning",
            "General",
            "help",
            "onboarding.restart",
            Vec::new(),
        ),
    ]
}

fn default_icon_for_command(name: &str) -> &'static str {
    if name.starts_with("tab.") {
        "tab"
    } else if name.starts_with("navigation.") {
        "globe"
    } else if name.starts_with("space.") {
        "spaces"
    } else if name.starts_with("folder.") {
        "folder"
    } else if name.starts_with("site.") {
        "permissions"
    } else if name.starts_with("sidebar.") || name.starts_with("layout.") {
        "sidebar"
    } else if name.starts_with("theme.") {
        "palette"
    } else if name.starts_with("zoom.") {
        "zoom-in"
    } else if name.starts_with("vim.") {
        "keyboard"
    } else if name.starts_with("address_bar.") || name.starts_with("location.") || name.starts_with("palette.") {
        "search"
    } else {
        "run"
    }
}

/// Evaluates Zen's context-aware `isAvailable` rules against the current browser model.
pub fn is_palette_entry_available(model: &BrowserModel, entry: &PaletteEntry) -> bool {
    let active_tab = model.active_tab();
    let has_active_tab = active_tab.is_some();
    let active_folders = model
        .active_space
        .map(|sid| model.folders_in_space(sid))
        .unwrap_or_default();

    match entry.id.as_str() {
        "zen.action.unsplit_view" => model.active_split_group().is_some(),
        "zen.action.collapse_all_folders" => active_folders.iter().any(|f| !f.collapsed),
        "zen.action.expand_all_folders" => active_folders.iter().any(|f| f.collapsed),
        "zen.action.pin_tab" => active_tab.is_some_and(|t| t.kind == TabKind::Normal),
        "zen.action.unpin_tab" => active_tab.is_some_and(|t| t.kind == TabKind::Pinned),
        "zen.action.add_to_essentials" => active_tab.is_some_and(|t| t.kind != TabKind::Essential),
        "zen.action.remove_from_essentials" => active_tab.is_some_and(|t| t.kind == TabKind::Essential),
        "zen.action.next_space" | "zen.action.previous_space" => model.spaces.len() > 1,
        "zen.action.theme_auto" => model.theme.scheme != ThemeScheme::System,
        "zen.action.theme_light" => model.theme.scheme != ThemeScheme::Light,
        "zen.action.theme_dark" => model.theme.scheme != ThemeScheme::Dark,
        "zen.action.close_tab"
        | "zen.action.duplicate_tab"
        | "zen.action.capture_screenshot"
        | "zen.action.find_in_page"
        | "zen.action.print" => has_active_tab,
        _ => true,
    }
}

/// Synthesizes dynamic workspace-switch (`Focus on <Space>`), profile-switch (`Switch to <Profile>`) and enabled
/// extension (`Extension <Name>`) actions, matching Zen's `ZenUBActionsProvider`.
fn dynamic_space_and_extension_actions(model: &BrowserModel) -> Vec<ResolvedPaletteItem> {
    let mut out = Vec::new();
    for space in &model.spaces {
        if Some(space.id) == model.active_space {
            continue;
        }
        let accent = space.gradient.stops.first().copied();
        out.push(ResolvedPaletteItem {
            id: format!("zen.action.space.{}", space.id.0),
            title: format!("Focus on {}", space.name),
            detail: Some(format!("Switch to workspace {}", space.name)),
            category: "Spaces".to_string(),
            icon: Some(space.icon.clone()),
            command: "space.switch".to_string(),
            command_args: vec![("space_id".to_string(), space.id.0.to_string())],
            shortcut_hint: None,
            badge_text: Some(space.name.clone()),
            badge_accent: accent,
            score: 0,
        });
    }
    let others = model
        .profile_manager
        .profiles
        .iter()
        .filter(|profile| !profile.is_active);
    out.extend(others.map(profile_action));
    for ext in &model.extensions {
        if !ext.enabled {
            continue;
        }
        out.push(ResolvedPaletteItem {
            id: format!("zen.action.extension.{}", ext.id.0),
            title: format!("Extension {}", ext.name),
            detail: Some(format!("Run {} extension action", ext.name)),
            category: "Extensions".to_string(),
            icon: Some(ext.icon.clone()),
            command: "extension.invoke_action".to_string(),
            command_args: vec![("extension_id".to_string(), ext.id.0.clone())],
            shortcut_hint: None,
            badge_text: Some("Extension".to_string()),
            badge_accent: None,
            score: 0,
        });
    }
    out
}

/// What somebody asks for by typing `new profile work`: the name they typed, which may be empty. `loosely` takes any
/// word that starts like "profile", for where nothing but commands is typed.
fn asked_profile_name(query: &str, loosely: bool) -> Option<&str> {
    let (verb, rest) = query.trim().split_once(char::is_whitespace)?;
    if !["new", "add", "create"]
        .iter()
        .any(|known| verb.eq_ignore_ascii_case(known))
    {
        return None;
    }
    let rest = rest.trim_start();
    let (what, name) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let what = what.to_lowercase();
    let is_meant = what == "profile" || (loosely && what.len() >= 3 && "profile".starts_with(&what));
    is_meant.then(|| name.trim())
}

/// The profile that `new profile work` asks for: a new one, or the one that has the name.
fn asked_profile_action(model: &BrowserModel, query: &str, loosely: bool) -> Option<ResolvedPaletteItem> {
    let name = asked_profile_name(query, loosely).and_then(crate::profiles::clean_profile_name)?;
    if let Some(twin) = model.profile_manager.named(&name) {
        return Some(profile_action(twin));
    }
    let mut letters = name.chars();
    let name: String = letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default();
    Some(ResolvedPaletteItem {
        id: "zen.action.new_profile_named".to_string(),
        title: format!("New profile “{name}”"),
        detail: Some("Opens its window".to_string()),
        category: "Profiles".to_string(),
        icon: Some(model.profile_manager.look_for(&name).icon_name(&name)),
        command: "profiles.create".to_string(),
        command_args: vec![("name".to_string(), name)],
        shortcut_hint: None,
        badge_text: None,
        badge_accent: None,
        score: 0,
    })
}

fn profile_action(profile: &crate::profiles::ProfileSummary) -> ResolvedPaletteItem {
    let (title, detail) = if profile.is_active {
        (profile.name.clone(), "This window")
    } else if profile.in_use {
        (format!("Switch to {}", profile.name), "Open")
    } else {
        (format!("Switch to {}", profile.name), "Opens its window")
    };
    ResolvedPaletteItem {
        id: format!("zen.action.profile.{}", profile.id),
        title,
        detail: Some(detail.to_string()),
        category: "Profiles".to_string(),
        icon: Some(profile.look.icon_name(&profile.name)),
        command: "profiles.launch".to_string(),
        command_args: vec![("profile_id".to_string(), profile.id.clone())],
        shortcut_hint: None,
        badge_text: None,
        badge_accent: None,
        score: 0,
    }
}

/// Builds and fuzzy-filters command palette items from contributed palette entries and all registered core commands,
/// resolving each item's shortcut from `key_table`.
pub fn query_palette(
    model: &BrowserModel,
    commands: &[CommandDescriptor],
    query: &str,
    key_table: Option<&KeyTable>,
) -> Vec<ResolvedPaletteItem> {
    let trimmed = query.trim();
    let score_fields = |title: &str, command: &str, detail: Option<&str>| -> i32 {
        let title_score = fuzzy_score(title, trimmed);
        let cmd_score = fuzzy_score(command, trimmed) / 2;
        let detail_score = detail.map(|d| fuzzy_score(d, trimmed) / 3).unwrap_or(0);
        title_score.max(cmd_score).max(detail_score)
    };

    let mut covered_commands: HashSet<&str> = HashSet::with_capacity(model.contributions.palette_entries.len() + 2);
    covered_commands.insert("tab.toggle_pin");
    covered_commands.insert("tab.toggle_essential");

    if trimmed.is_empty() {
        let mut items = Vec::with_capacity(model.contributions.palette_entries.len() + commands.len());

        // 1. Contributed palette entries (Zen global actions, extension palette contributions) in curated order.
        for entry in &model.contributions.palette_entries {
            if entry.command_args.is_empty() {
                covered_commands.insert(entry.command.as_str());
            }
            if !is_palette_entry_available(model, entry) {
                continue;
            }
            let shortcut_hint = key_table
                .and_then(|table| shortcut_for_command_with_args(table, &entry.command, &entry.command_args))
                .or_else(|| entry.shortcut_hint.clone());
            items.push(ResolvedPaletteItem {
                id: entry.id.as_str().to_string(),
                title: entry.title.clone(),
                detail: entry.detail.clone(),
                category: entry.category.clone(),
                icon: entry.icon.clone(),
                command: entry.command.clone(),
                command_args: entry.command_args.clone(),
                shortcut_hint,
                badge_text: None,
                badge_accent: None,
                score: 0,
            });
        }

        // 1b. Dynamic workspace-switch and extension actions.
        items.extend(dynamic_space_and_extension_actions(model));

        // 2. Remaining registered commands from the registry so every zero-arg/defaultable command is reachable.
        for desc in commands {
            if covered_commands.contains(desc.name.as_str()) {
                continue;
            }
            let has_required_arg = desc.arguments.iter().any(|arg| arg.required);
            if has_required_arg {
                continue;
            }
            let shortcut_hint = key_table.and_then(|table| shortcut_for_command_with_args(table, &desc.name, &[]));
            let category = desc
                .name
                .split('.')
                .next()
                .map(|c| {
                    let mut chars = c.chars();
                    match chars.next() {
                        Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                        None => "Command".to_string(),
                    }
                })
                .unwrap_or_else(|| "Command".to_string());
            items.push(ResolvedPaletteItem {
                id: format!("cmd:{}", desc.name),
                title: desc.title.clone(),
                detail: Some(desc.description.clone()),
                category,
                icon: Some(default_icon_for_command(&desc.name).to_string()),
                command: desc.name.clone(),
                command_args: Vec::new(),
                shortcut_hint,
                badge_text: None,
                badge_accent: None,
                score: 0,
            });
        }
        return items;
    }

    let mut filtered: Vec<(i32, usize, ResolvedPaletteItem)> = Vec::new();
    let mut seq = 0usize;

    // Asked for by name, it is what Enter does.
    let asked_id = if let Some(asked) = asked_profile_action(model, trimmed, true) {
        let id = asked.id.clone();
        filtered.push((i32::MAX, 0, asked));
        Some(id)
    } else {
        None
    };

    // 1. Score contributed palette entries before resolving shortcuts or cloning strings.
    for entry in &model.contributions.palette_entries {
        if entry.command_args.is_empty() {
            covered_commands.insert(entry.command.as_str());
        }
        if !is_palette_entry_available(model, entry) {
            continue;
        }
        let idx = seq;
        seq += 1;
        if asked_id.as_deref() == Some(entry.id.as_str()) {
            continue;
        }
        let best = score_fields(&entry.title, &entry.command, entry.detail.as_deref());
        if best <= PALETTE_MIN_SCORE {
            continue;
        }
        let shortcut_hint = key_table
            .and_then(|table| shortcut_for_command_with_args(table, &entry.command, &entry.command_args))
            .or_else(|| entry.shortcut_hint.clone());
        filtered.push((
            best,
            idx,
            ResolvedPaletteItem {
                id: entry.id.as_str().to_string(),
                title: entry.title.clone(),
                detail: entry.detail.clone(),
                category: entry.category.clone(),
                icon: entry.icon.clone(),
                command: entry.command.clone(),
                command_args: entry.command_args.clone(),
                shortcut_hint,
                badge_text: None,
                badge_accent: None,
                score: best,
            },
        ));
    }

    // 1b. Dynamic workspace-switch and extension actions.
    for mut item in dynamic_space_and_extension_actions(model) {
        let idx = seq;
        seq += 1;
        if asked_id.as_deref() == Some(item.id.as_str()) {
            continue;
        }
        let best = score_fields(&item.title, &item.command, item.detail.as_deref());
        if best > PALETTE_MIN_SCORE {
            item.score = best;
            filtered.push((best, idx, item));
        }
    }

    // 2. Score remaining registered commands before resolving shortcuts or allocating strings.
    for desc in commands {
        if covered_commands.contains(desc.name.as_str()) {
            continue;
        }
        let has_required_arg = desc.arguments.iter().any(|arg| arg.required);
        if has_required_arg {
            continue;
        }
        let idx = seq;
        seq += 1;
        if let Some(asked) = asked_id.as_deref()
            && asked.strip_prefix("cmd:") == Some(desc.name.as_str())
        {
            continue;
        }
        let best = score_fields(&desc.title, &desc.name, Some(desc.description.as_str()));
        if best <= PALETTE_MIN_SCORE {
            continue;
        }
        let shortcut_hint = key_table.and_then(|table| shortcut_for_command_with_args(table, &desc.name, &[]));
        let category = desc
            .name
            .split('.')
            .next()
            .map(|c| {
                let mut chars = c.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                    None => "Command".to_string(),
                }
            })
            .unwrap_or_else(|| "Command".to_string());
        filtered.push((
            best,
            idx,
            ResolvedPaletteItem {
                id: format!("cmd:{}", desc.name),
                title: desc.title.clone(),
                detail: Some(desc.description.clone()),
                category,
                icon: Some(default_icon_for_command(&desc.name).to_string()),
                command: desc.name.clone(),
                command_args: Vec::new(),
                shortcut_hint,
                badge_text: None,
                badge_accent: None,
                score: best,
            },
        ));
    }

    filtered.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    filtered.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::builtin_command_descriptors;
    use crate::stub::sample_model;

    #[test]
    fn actions_sit_after_the_first_result_whatever_the_suggestions() {
        let mut model = sample_model(true);
        model.search_suggestions = SearchSuggestionsState {
            query: "settings".into(),
            engine_name: model.search_engine.name.clone(),
            items: (0..8).map(|i| format!("settings {i}")).collect(),
            last_low_results_query: None,
        };
        let ids = |model: &BrowserModel| -> Vec<String> {
            query_address_bar(model, "settings", None, 10)
                .into_iter()
                .map(|r| r.id)
                .collect()
        };
        let neutral = ids(&model);
        assert_eq!(neutral.len(), 10);
        assert_eq!(neutral[1], "action:zen.action.settings", "{neutral:?}");
        for _ in 0..3 {
            model
                .results_learner
                .record(None, &["action:zen.action.settings".to_string()]);
        }
        assert_eq!(ids(&model)[4], "action:zen.action.settings", "three places lower");
    }

    #[test]
    fn a_profile_is_made_or_switched_to_by_name() {
        let mut model = sample_model(true);
        let profile = |id: &str, name: &str, is_active: bool| crate::profiles::ProfileSummary {
            id: id.to_string(),
            name: name.to_string(),
            look: Default::default(),
            path: String::new(),
            is_default: is_active,
            is_active,
            in_use: is_active,
        };
        model.profile_manager.profiles = vec![profile("a", "Personal", true), profile("b", "Work", false)];
        let commands = builtin_command_descriptors();
        let first = |query: &str| {
            let item = query_palette(&model, &commands, query, None).swap_remove(0);
            let argument = item.command_args.first().map(|(_, value)| value.clone());
            (item.title, item.command, argument.unwrap_or_default())
        };
        let made = |name: &str| (format!("New profile “{name}”"), "profiles.create".into(), name.into());
        let switched = || ("Switch to Work".into(), "profiles.launch".into(), "b".into());
        assert_eq!(first("new profile bank"), made("Bank"));
        assert_eq!(first("add prof élan vital"), made("Élan vital"));
        assert_eq!(first("New Profile WORK"), switched());
        assert_eq!(first("switch to work"), switched());
        assert_eq!(first("new profile").1, "profiles.new");

        // What is typed in the address bar may be a search, so Enter still searches.
        let results = query_address_bar(&model, "new profile bank", None, 10);
        assert!(results[0].id.starts_with("search:"), "{results:?}");
        assert_eq!(results[1].id, "action:zen.action.new_profile_named");
        let results = query_address_bar(&model, "new products bank", None, 10);
        assert!(results.iter().all(|result| !result.id.contains("profile_named")));
    }

    #[test]
    fn learned_actions_lead_and_passed_over_ones_sink() {
        let mut model = sample_model(true);
        let actions = |model: &BrowserModel, query: &str| -> Vec<(String, bool)> {
            query_address_bar(model, query, None, 12)
                .into_iter()
                .map(|r| (r.id, r.heuristic))
                .collect()
        };
        let before = actions(&model, "settings");
        assert!(before[0].0.starts_with("search:"), "{before:?}");
        let settings_id = before
            .iter()
            .map(|(id, _)| id.clone())
            .find(|id| id == "action:zen.action.settings")
            .expect("the Settings action matches");
        model
            .results_learner
            .record(Some(&settings_id), std::slice::from_ref(&settings_id));
        let after = actions(&model, "settings");
        assert_eq!(
            after[0],
            (settings_id.clone(), true),
            "the learned action is what Enter runs"
        );
        assert!(after.iter().filter(|(_, heuristic)| *heuristic).count() == 1);
        // A typed address stays first.
        let url = actions(&model, "settings.example.org");
        assert!(url[0].0.starts_with("url:"), "{url:?}");
    }

    #[test]
    fn palette_lists_each_title_once() {
        let model = sample_model(true);
        let items = query_palette(&model, &builtin_command_descriptors(), "", None);
        let mut seen = std::collections::HashSet::new();
        for item in &items {
            assert!(seen.insert(item.title.clone()), "`{}` is listed twice", item.title);
        }
    }

    #[test]
    fn classifies_urls_and_searches() {
        let engine = SearchEngine::default();

        assert_eq!(
            resolve_navigation_url("https://ladybird.org/docs", &engine),
            Some("https://ladybird.org/docs".to_string())
        );
        assert_eq!(
            resolve_navigation_url("ladybird.org", &engine),
            Some("https://ladybird.org".to_string())
        );
        assert_eq!(
            resolve_navigation_url("ladybird.org/news?x=1", &engine),
            Some("https://ladybird.org/news?x=1".to_string())
        );
        assert_eq!(
            resolve_navigation_url("localhost:8000", &engine),
            Some("http://localhost:8000".to_string())
        );
        assert_eq!(
            resolve_navigation_url("127.0.0.1:8080/page", &engine),
            Some("http://127.0.0.1:8080/page".to_string())
        );
        assert_eq!(
            resolve_navigation_url("[::1]:3000", &engine),
            Some("http://[::1]:3000".to_string())
        );
        assert_eq!(
            resolve_navigation_url("about:settings", &engine),
            Some("about:settings".to_string())
        );
        assert_eq!(
            resolve_navigation_url("data:text/html,<h1>Hi</h1>", &engine),
            Some("data:text/html,<h1>Hi</h1>".to_string())
        );
        assert_eq!(
            resolve_navigation_url("file:///tmp/test.html", &engine),
            Some("file:///tmp/test.html".to_string())
        );
        assert_eq!(
            resolve_navigation_url("/etc/hosts", &engine),
            Some("file:///etc/hosts".to_string())
        );
        assert_eq!(
            resolve_navigation_url("Architecture", &engine),
            Some("https://www.google.com/search?q=Architecture".to_string())
        );
        assert_eq!(
            resolve_navigation_url("hello world", &engine),
            Some("https://www.google.com/search?q=hello+world".to_string())
        );
        assert_eq!(resolve_navigation_url("   ", &engine), None);

        let ddg = SearchEngine::from_url("https://duckduckgo.com/?q=%s");
        assert_eq!(ddg.name, "DuckDuckGo");
        assert_eq!(
            resolve_navigation_url("rust lang", &ddg),
            Some("https://duckduckgo.com/?q=rust+lang".to_string())
        );
    }

    #[test]
    fn address_bar_provider_ranks_heuristic_tabs_bookmarks_history_and_actions() {
        let model = sample_model(true);
        let key_table = KeyTable::standard();

        // Empty query returns top sites / bookmarks and history.
        let empty = query_address_bar(&model, "", Some(&key_table), 6);
        assert!(!empty.is_empty());
        assert!(empty.iter().all(|r| !r.heuristic));

        // Query "Architecture": primary heuristic Search row first, then Switch to Tab row.
        let arch = query_address_bar(&model, "Architecture", Some(&key_table), 8);
        assert!(arch.len() >= 2);
        assert!(arch[0].heuristic);
        assert!(matches!(arch[0].kind, AddressBarResultKind::Search { .. }));
        assert_eq!(arch[0].subtitle.as_deref(), Some("Search with Google"));
        assert!(
            arch.iter()
                .any(|r| matches!(r.kind, AddressBarResultKind::SwitchToTab { .. })
                    && r.badge_text.as_deref() == Some("Switch to Tab"))
        );

        // Domain query produces a NavigateUrl heuristic row first.
        let url_rows = query_address_bar(&model, "zendia.local", Some(&key_table), 8);
        assert!(matches!(url_rows[0].kind, AddressBarResultKind::NavigateUrl { .. }));

        // Cross-space tab search finds tabs in Work space too.
        let cross_space = query_address_bar(&model, "HTML Living", Some(&key_table), 8);
        assert!(
            cross_space.iter().any(|r| matches!(
                &r.kind,
                AddressBarResultKind::SwitchToTab {
                    space_name: Some(name),
                    ..
                } if name == "Work"
            )),
            "expected Work space tab in cross-space results: {cross_space:?}"
        );
    }

    #[test]
    fn palette_filters_and_resolves_shortcuts_from_active_keymap() {
        let model = sample_model(true);
        let commands = builtin_command_descriptors();
        let key_table = KeyTable::standard();

        let all = query_palette(&model, &commands, "", Some(&key_table));
        assert!(all.len() >= 30);
        assert_eq!(all[0].title, "Toggle Compact Mode");
        assert_eq!(all[1].title, "Open Theme Picker");
        assert_eq!(all[2].title, "Open Library");
        assert_eq!(all[3].title, "New Split View");
        assert_eq!(all[4].title, "New Space");

        // Verify shortcuts come from the active keymap table.
        let close_tab = all.iter().find(|item| item.command == "tab.close").unwrap();
        assert_eq!(close_tab.shortcut_hint.as_deref(), Some("Ctrl+W"));

        let reload_hard = all
            .iter()
            .find(|item| item.title == "Reload Tab Without Cache")
            .unwrap();
        assert_eq!(reload_hard.shortcut_hint.as_deref(), Some("Ctrl+Shift+R"));

        // Exact & prefix matches outrank fuzzy matches.
        let filtered = query_palette(&model, &commands, "close tab", Some(&key_table));
        assert!(!filtered.is_empty());
        assert_eq!(filtered[0].title, "Close Tab");

        // No match returns empty.
        let none = query_palette(&model, &commands, "zzzznotacommand", Some(&key_table));
        assert!(none.is_empty());
    }

    #[test]
    fn fuzzy_scorer_prioritizes_exact_and_prefix_over_subsequence() {
        assert!(fuzzy_score("Close Tab", "close tab") > fuzzy_score("Reopen Closed Tab", "close tab"));
        assert!(fuzzy_score("Toggle Compact Mode", "toggle") > fuzzy_score("Sidebar Toggle", "toggle"));
        assert_eq!(fuzzy_score("New Space", "xyz"), 0);
    }

    #[test]
    fn address_bar_matches_folders_workspaces_and_extensions() {
        let model = sample_model(true);
        let key_table = KeyTable::standard();

        // Folder search (AR-04).
        let folder_name = model.folders[0].name.clone();
        let folder_hits = query_address_bar(&model, &folder_name, Some(&key_table), 8);
        assert!(
            folder_hits
                .iter()
                .any(|r| matches!(r.kind, AddressBarResultKind::Folder { .. })
                    && r.badge_text.as_deref() == Some("Open")),
            "expected folder match for `{folder_name}`: {folder_hits:?}"
        );

        // Workspace switch action (AR-05).
        let space_hits = query_address_bar(&model, "Focus on Work", Some(&key_table), 8);
        assert!(
            space_hits
                .iter()
                .any(|r| matches!(&r.kind, AddressBarResultKind::Action { command, .. } if command == "space.switch")),
            "expected space.switch inline action: {space_hits:?}"
        );

        // Extension action (AR-05).
        let ext_hits = query_address_bar(&model, "Extension uBlock", Some(&key_table), 8);
        assert!(
            ext_hits.iter().any(|r| matches!(
                &r.kind,
                AddressBarResultKind::Action { command, .. } if command == "extension.invoke_action"
            )),
            "expected extension.invoke_action inline action: {ext_hits:?}"
        );
    }

    #[test]
    fn palette_filters_context_aware_actions() {
        let mut model = sample_model(true);
        let commands = builtin_command_descriptors();
        let key_table = KeyTable::standard();

        // Default model: no active split, active tab is normal, theme is Dark.
        model.theme.scheme = ThemeScheme::Dark;
        let items = query_palette(&model, &commands, "", Some(&key_table));
        assert!(!items.iter().any(|i| i.id == "zen.action.unsplit_view"));
        assert!(items.iter().any(|i| i.title == "Pin Tab"));
        assert!(!items.iter().any(|i| i.title == "Unpin Tab"));
        assert!(items.iter().any(|i| i.title == "Add to Essentials"));
        assert!(!items.iter().any(|i| i.title == "Remove from Essentials"));
        assert!(!items.iter().any(|i| i.id == "zen.action.theme_dark"));
        assert!(items.iter().any(|i| i.id == "zen.action.theme_light"));
        assert!(items.iter().any(|i| i.title == "Focus on Work"));
    }

    #[test]
    fn internal_pages_map_to_library_sections() {
        use crate::library::LibrarySection;
        assert_eq!(
            internal_page_library_section("about:history"),
            Some(LibrarySection::History)
        );
        assert_eq!(
            internal_page_library_section(" about:downloads "),
            Some(LibrarySection::Downloads)
        );
        assert_eq!(
            internal_page_library_section("about:Bookmarks#x"),
            Some(LibrarySection::Bookmarks)
        );
        assert_eq!(internal_page_library_section("about:settings"), None);
        assert_eq!(internal_page_library_section("about:version"), None);
        assert_eq!(internal_page_library_section("https://example.com/about:history"), None);
    }

    #[test]
    fn display_urls_strip_userinfo_spoofing_and_bidi_controls() {
        assert_eq!(
            display_url_for_sidebar("https://www.wikipedia.org/wiki/Rust"),
            "wikipedia.org"
        );
        assert_eq!(
            display_url_for_sidebar("https://www.google.com:secret@evil.example/login"),
            "evil.example"
        );
        assert_eq!(
            display_url_for_sidebar("https://evil.example?https://google.com"),
            "evil.example"
        );
        assert_eq!(
            display_url_for_sidebar("http://www.google.com@evil.example/phish"),
            "http://evil.example/phish"
        );
        assert_eq!(
            display_url_for_sidebar("https://\u{202E}evil.example/path"),
            "evil.example"
        );
        assert_eq!(
            display_url_for_result("https://www.google.com@evil.example/login"),
            "evil.example/login"
        );
        assert_eq!(display_url_for_result("https://www.wikipedia.org/"), "wikipedia.org");
    }
}
