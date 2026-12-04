// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Torrent RSS feeds and the rules that take items from them. The server fetches and parses feeds; everything here is
//! pure: which feeds are due, which items a rule takes, and the history that keeps an episode from being taken twice.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zendia_download_protocol::torrent::FeedItem;

/// A feed the user subscribed to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssFeed {
    pub id: u64,
    pub url: String,
    /// From the feed once fetched; the user may rename it.
    #[serde(default)]
    pub title: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Minutes between fetches.
    #[serde(default = "default_interval")]
    pub interval_mins: u32,
    #[serde(default)]
    pub last_fetch_unix: Option<u64>,
    #[serde(default)]
    pub last_error: Option<String>,
    /// The items of the last fetch, newest first.
    #[serde(default)]
    pub items: Vec<FeedItem>,
}

fn yes() -> bool {
    true
}

fn default_interval() -> u32 {
    30
}

impl RssFeed {
    pub fn new(id: u64, url: &str) -> Self {
        Self {
            id,
            url: url.trim().to_string(),
            title: String::new(),
            enabled: true,
            interval_mins: default_interval(),
            last_fetch_unix: None,
            last_error: None,
            items: Vec::new(),
        }
    }
}

/// A rule that takes matching items of some feeds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssRule {
    pub id: u64,
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Feeds it watches; empty watches all.
    #[serde(default)]
    pub feed_ids: Vec<u64>,
    /// Words that must all be in the title (case does not matter). `a|b` takes either; `*` stands for any text.
    #[serde(default)]
    pub must_contain: String,
    /// Words of which none may be in the title.
    #[serde(default)]
    pub must_not_contain: String,
    /// Episodes to take: `S01E01-S01E10`, `S02` (a whole season), `S01E05-` (from then on), comma-separated.
    #[serde(default)]
    pub episode_filter: String,
    /// Take each episode once, even when several releases of it appear.
    #[serde(default = "yes")]
    pub smart_episodes: bool,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    /// Add what it takes paused.
    #[serde(default)]
    pub add_paused: bool,
}

/// What a rule took, so it is not taken again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssHistoryEntry {
    pub rule_id: u64,
    pub feed_id: u64,
    pub item_id: String,
    pub title: String,
    /// `S01E02` for an episode the smart filter tracks.
    #[serde(default)]
    pub episode: Option<String>,
    pub taken_at_unix: u64,
}

/// Feeds, rules and history. Persisted in `<profile>/downloads/rss.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RssState {
    #[serde(default)]
    pub feeds: Vec<RssFeed>,
    #[serde(default)]
    pub rules: Vec<RssRule>,
    #[serde(default)]
    pub history: Vec<RssHistoryEntry>,
    #[serde(default = "one")]
    pub next_id: u64,
}

fn one() -> u64 {
    1
}

impl Default for RssState {
    fn default() -> Self {
        Self {
            feeds: Vec::new(),
            rules: Vec::new(),
            history: Vec::new(),
            next_id: 1,
        }
    }
}

/// An item a rule decided to take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RssPick {
    pub rule_id: u64,
    pub feed_id: u64,
    pub item: FeedItem,
    pub folder: Option<String>,
    pub category: Option<String>,
    pub paused: bool,
}

/// History older than this many entries is dropped, oldest first.
const HISTORY_LIMIT: usize = 2000;

impl RssState {
    pub fn allocate_id(&mut self) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    /// Feeds whose next fetch is due at `now`.
    pub fn due_feeds(&self, now: u64) -> Vec<(u64, String)> {
        self.feeds
            .iter()
            .filter(|f| f.enabled)
            .filter(|f| {
                f.last_fetch_unix
                    .is_none_or(|last| now >= last + u64::from(f.interval_mins.max(1)) * 60)
            })
            .map(|f| (f.id, f.url.clone()))
            .collect()
    }

    /// Stores a fetch's items and returns what the rules take from them, recording it in the history.
    pub fn take_new_items(&mut self, feed_id: u64, title: &str, items: Vec<FeedItem>, now: u64) -> Vec<RssPick> {
        let Some(feed) = self.feeds.iter_mut().find(|f| f.id == feed_id) else {
            return Vec::new();
        };
        if feed.title.is_empty() && !title.is_empty() {
            feed.title = title.to_string();
        }
        feed.last_fetch_unix = Some(now);
        feed.last_error = None;
        feed.items = items.clone();

        let mut picks = Vec::new();
        // Oldest first, so the first release of an episode wins.
        for item in items.iter().rev() {
            let Some(_) = item.torrent.as_ref() else {
                continue;
            };
            for rule in self.rules.iter().filter(|r| r.enabled) {
                if !rule.feed_ids.is_empty() && !rule.feed_ids.contains(&feed_id) {
                    continue;
                }
                if self
                    .history
                    .iter()
                    .any(|h| h.rule_id == rule.id && h.item_id == item.id)
                {
                    continue;
                }
                if !rule_matches(rule, &item.title) {
                    continue;
                }
                let episode = parse_episode(&item.title).map(|e| e.key());
                if rule.smart_episodes
                    && let Some(key) = &episode
                    && self
                        .history
                        .iter()
                        .any(|h| h.rule_id == rule.id && h.episode.as_ref() == Some(key))
                {
                    continue;
                }
                self.history.push(RssHistoryEntry {
                    rule_id: rule.id,
                    feed_id,
                    item_id: item.id.clone(),
                    title: item.title.clone(),
                    episode: if rule.smart_episodes { episode } else { None },
                    taken_at_unix: now,
                });
                picks.push(RssPick {
                    rule_id: rule.id,
                    feed_id,
                    item: item.clone(),
                    folder: rule.folder.clone(),
                    category: rule.category.clone(),
                    paused: rule.add_paused,
                });
            }
        }
        if self.history.len() > HISTORY_LIMIT {
            let extra = self.history.len() - HISTORY_LIMIT;
            self.history.drain(..extra);
        }
        picks
    }

    pub fn feed_failed(&mut self, feed_id: u64, message: String, now: u64) {
        if let Some(feed) = self.feeds.iter_mut().find(|f| f.id == feed_id) {
            feed.last_fetch_unix = Some(now);
            feed.last_error = Some(message);
        }
    }
}

/// Whether a title passes a rule's word and episode filters.
pub fn rule_matches(rule: &RssRule, title: &str) -> bool {
    let lower = title.to_lowercase();
    let words = |text: &str| -> Vec<String> { text.split_whitespace().map(|w| w.to_lowercase()).collect() };
    let must = words(&rule.must_contain);
    if !must
        .iter()
        .all(|term| term.split('|').any(|alt| wildcard_contains(&lower, alt)))
    {
        return false;
    }
    if words(&rule.must_not_contain)
        .iter()
        .any(|term| term.split('|').any(|alt| wildcard_contains(&lower, alt)))
    {
        return false;
    }
    let filter = rule.episode_filter.trim();
    if filter.is_empty() {
        return true;
    }
    let Some(episode) = parse_episode(title) else {
        return false;
    };
    EpisodeFilter::parse(filter).is_some_and(|f| f.accepts(&episode))
}

/// `pattern` with `*` for any run of characters, found anywhere in `text`.
fn wildcard_contains(text: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return true;
    }
    let pieces: Vec<&str> = pattern.split('*').collect();
    let mut rest = text;
    for piece in &pieces {
        if piece.is_empty() {
            continue;
        }
        // Each piece is searched for after the one before; the pattern as a whole is not anchored.
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    true
}

/// A season and episode found in a title. `episode` is `None` for a whole-season pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Episode {
    pub season: u32,
    pub episode: Option<u32>,
    /// The last episode of a double episode such as `S01E01E02`.
    pub last: Option<u32>,
}

impl Episode {
    pub fn key(&self) -> String {
        match (self.episode, self.last) {
            (Some(e), Some(l)) if l != e => format!("S{:02}E{:02}-E{:02}", self.season, e, l),
            (Some(e), _) => format!("S{:02}E{:02}", self.season, e),
            (None, _) => format!("S{:02}", self.season),
        }
    }
}

/// Finds `S01E02` (also `S01E01E02`, `s1e2`), `1x02`, or a season pack `S01`, in a title.
pub fn parse_episode(title: &str) -> Option<Episode> {
    let bytes = title.as_bytes();
    let digits = |from: usize| -> (u32, usize) {
        let mut end = from;
        while end < bytes.len() && bytes[end].is_ascii_digit() && end - from < 4 {
            end += 1;
        }
        (title[from..end].parse().unwrap_or(0), end)
    };
    let boundary = |at: usize| at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
    for i in 0..bytes.len() {
        if !boundary(i) {
            continue;
        }
        // SxxEyy
        if bytes[i].eq_ignore_ascii_case(&b's') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
            let (season, after) = digits(i + 1);
            if bytes.get(after).is_some_and(|b| b.eq_ignore_ascii_case(&b'e'))
                && bytes.get(after + 1).is_some_and(u8::is_ascii_digit)
            {
                let (episode, mut end) = digits(after + 1);
                let mut last = None;
                while bytes
                    .get(end)
                    .is_some_and(|b| b.eq_ignore_ascii_case(&b'e') || *b == b'-')
                    && bytes
                        .get(end + 1)
                        .is_some_and(|b| b.is_ascii_digit() || b.eq_ignore_ascii_case(&b'e'))
                {
                    let start = if bytes[end + 1].eq_ignore_ascii_case(&b'e') {
                        end + 2
                    } else {
                        end + 1
                    };
                    if !bytes.get(start).is_some_and(u8::is_ascii_digit) {
                        break;
                    }
                    let (more, next) = digits(start);
                    last = Some(more);
                    end = next;
                }
                return Some(Episode {
                    season,
                    episode: Some(episode),
                    last,
                });
            }
            if bytes.get(after).is_none_or(|b| !b.is_ascii_alphanumeric()) {
                return Some(Episode {
                    season,
                    episode: None,
                    last: None,
                });
            }
        }
        // 1x02
        if bytes[i].is_ascii_digit() {
            let (season, after) = digits(i);
            if after - i <= 2
                && bytes.get(after).is_some_and(|b| b.eq_ignore_ascii_case(&b'x'))
                && bytes.get(after + 1).is_some_and(u8::is_ascii_digit)
            {
                let (episode, end) = digits(after + 1);
                if end - (after + 1) >= 2 && bytes.get(end).is_none_or(|b| !b.is_ascii_alphanumeric()) {
                    return Some(Episode {
                        season,
                        episode: Some(episode),
                        last: None,
                    });
                }
            }
        }
    }
    None
}

/// A parsed episode filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpisodeFilter {
    ranges: Vec<EpisodeRange>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EpisodeRange {
    from: (u32, u32),
    /// Inclusive; `None` is open-ended.
    to: Option<(u32, u32)>,
}

impl EpisodeFilter {
    /// Parses `S01E01-S01E10, S02, S03E05-`. `None` when any part is not understood.
    pub fn parse(text: &str) -> Option<Self> {
        let mut ranges = Vec::new();
        for part in text.split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
            let (left, right) = match part.split_once('-') {
                Some((l, r)) => (l.trim(), Some(r.trim())),
                None => (part, None),
            };
            let start = parse_episode(left)?;
            let from = (start.season, start.episode.unwrap_or(0));
            let to = match right {
                // A single episode or a whole season.
                None => Some((start.season, start.episode.unwrap_or(u32::MAX))),
                Some("") => None,
                Some(r) => {
                    let end = parse_episode(r)?;
                    Some((end.season, end.episode.unwrap_or(u32::MAX)))
                }
            };
            ranges.push(EpisodeRange { from, to });
        }
        (!ranges.is_empty()).then_some(Self { ranges })
    }

    pub fn accepts(&self, episode: &Episode) -> bool {
        let first = (episode.season, episode.episode.unwrap_or(0));
        let last = (episode.season, episode.last.or(episode.episode).unwrap_or(u32::MAX));
        self.ranges
            .iter()
            .any(|r| first >= r.from && r.to.is_none_or(|to| last <= to))
    }
}

pub fn rss_path(profile_downloads_dir: &Path) -> PathBuf {
    profile_downloads_dir.join("rss.json")
}

pub fn load_rss(path: &Path) -> Result<RssState, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RssState::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

pub fn save_rss(path: &Path, state: &RssState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, title: &str) -> FeedItem {
        FeedItem {
            id: id.to_string(),
            title: title.to_string(),
            torrent: Some(format!("magnet:?xt=urn:btih:{id}")),
            ..FeedItem::default()
        }
    }

    #[test]
    fn episodes_are_found_in_common_title_styles() {
        let e = |t: &str| parse_episode(t).map(|e| e.key());
        assert_eq!(e("Some.Show.S01E02.1080p"), Some("S01E02".into()));
        assert_eq!(e("some show s1e2 720p"), Some("S01E02".into()));
        assert_eq!(e("Show S01E01E02 Double"), Some("S01E01-E02".into()));
        assert_eq!(e("Show 3x07 HDTV"), Some("S03E07".into()));
        assert_eq!(e("Show S02 Complete 1080p"), Some("S02".into()));
        assert_eq!(e("Show 1080p x264"), None);
        assert_eq!(e("Movie 2019 1920x1080"), None);
    }

    #[test]
    fn episode_filters_take_ranges_seasons_and_open_ends() {
        let f = EpisodeFilter::parse("S01E01-S01E10, S03, S04E05-").unwrap();
        let ep = |s: &str| parse_episode(s).unwrap();
        assert!(f.accepts(&ep("S01E01")));
        assert!(f.accepts(&ep("S01E10")));
        assert!(!f.accepts(&ep("S01E11")));
        assert!(!f.accepts(&ep("S02E01")));
        assert!(f.accepts(&ep("S03E09")));
        assert!(f.accepts(&ep("S03")), "a season pack of an included season");
        assert!(!f.accepts(&ep("S04E04")));
        assert!(f.accepts(&ep("S04E05")));
        assert!(f.accepts(&ep("S09E01")));
        assert!(EpisodeFilter::parse("rubbish").is_none());
    }

    #[test]
    fn words_wildcards_and_exclusions() {
        let rule = RssRule {
            must_contain: "some show 1080p|2160p".into(),
            must_not_contain: "cam hdts".into(),
            ..RssRule::default()
        };
        assert!(rule_matches(&rule, "Some.Show.S01E02.1080p.WEB"));
        assert!(rule_matches(&rule, "Some Show S01E02 2160p"));
        assert!(!rule_matches(&rule, "Some Show S01E02 720p"));
        assert!(!rule_matches(&rule, "Some Show 1080p CAM"));
        let wild = RssRule {
            must_contain: "some*show".into(),
            ..RssRule::default()
        };
        assert!(wild_ok(&wild));
        fn wild_ok(rule: &RssRule) -> bool {
            rule_matches(rule, "Some.Other.Show") && !rule_matches(rule, "Show Some")
        }
    }

    #[test]
    fn the_smart_filter_takes_each_episode_once_across_fetches() {
        let mut state = RssState::default();
        let feed_id = state.allocate_id();
        state.feeds.push(RssFeed::new(feed_id, "https://f/rss"));
        let rule_id = state.allocate_id();
        state.rules.push(RssRule {
            id: rule_id,
            name: "Some Show".into(),
            enabled: true,
            must_contain: "some show".into(),
            episode_filter: "S01E01-S01E10".into(),
            smart_episodes: true,
            folder: Some("/tv".into()),
            ..RssRule::default()
        });
        // Newest first, as feeds list them: two releases of E02.
        let first = state.take_new_items(
            feed_id,
            "Shows",
            vec![
                item("c", "Some Show S01E02 720p"),
                item("b", "Some Show S01E02 1080p"),
                item("a", "Some Show S01E01 1080p"),
                item("z", "Some Show S02E01 1080p"),
            ],
            100,
        );
        let titles: Vec<&str> = first.iter().map(|p| p.item.title.as_str()).collect();
        assert_eq!(titles, vec!["Some Show S01E01 1080p", "Some Show S01E02 1080p"]);
        assert_eq!(first[0].folder.as_deref(), Some("/tv"));
        assert_eq!(state.feeds[0].title, "Shows");

        // The next fetch repeats them and adds E03 plus a proper of E02: only E03 is new.
        let second = state.take_new_items(
            feed_id,
            "Shows",
            vec![
                item("e", "Some Show S01E02 PROPER 1080p"),
                item("d", "Some Show S01E03 1080p"),
                item("b", "Some Show S01E02 1080p"),
            ],
            200,
        );
        assert_eq!(second.len(), 1);
        assert_eq!(second[0].item.title, "Some Show S01E03 1080p");
        assert_eq!(state.history.len(), 3);
    }

    #[test]
    fn feeds_come_due_by_their_interval() {
        let mut state = RssState::default();
        let mut feed = RssFeed::new(1, "https://f");
        feed.interval_mins = 10;
        state.feeds.push(feed.clone());
        assert_eq!(state.due_feeds(1000).len(), 1, "never fetched");
        state.feeds[0].last_fetch_unix = Some(1000);
        assert!(state.due_feeds(1000 + 599).is_empty());
        assert_eq!(state.due_feeds(1000 + 600).len(), 1);
        state.feeds[0].enabled = false;
        assert!(state.due_feeds(5000).is_empty());
    }

    #[test]
    fn saved_feeds_round_trip() {
        let dir = std::env::temp_dir().join(format!("zendia-rss-{}", std::process::id()));
        let path = rss_path(&dir);
        let mut state = RssState::default();
        state.feeds.push(RssFeed::new(state.next_id, "https://f"));
        save_rss(&path, &state).unwrap();
        assert_eq!(load_rss(&path).unwrap(), state);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_rss(&path).unwrap(), RssState::default());
    }
}
