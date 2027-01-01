// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The browsing history kept in the profile: every visit the engine reports, as the old Zendia's (Firefox's)
//! Places kept them, read by the Library's History section and the address bar.
//!
//! The file, `history.jsonl`, is a log: each visit, title change and removal is a line appended as it happens, so
//! a visit costs one short write. Reading it replays the log; when the log has grown well past what it describes,
//! it is rewritten as one line per page.
//!
//! What is not kept follows Firefox's `canAddURI`: internal and scripting addresses (`about:`, `data:`, `blob:`,
//! `javascript:`, `view-source:`, `file:` stays), and a reload is not a new visit. Each page keeps its 20 latest
//! visit times (what Firefox Sync's history engine carries) and its total count.

use crate::model::{HistoryEntry, HistoryEntryId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;

pub const HISTORY_FILE: &str = "history.jsonl";
/// Visit times kept per page.
pub const VISITS_KEPT: usize = 20;

/// One page in the history.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub url: String,
    #[serde(default)]
    pub title: String,
    /// Latest visits first, seconds since the epoch.
    #[serde(default)]
    pub visits: Vec<u64>,
    #[serde(default)]
    pub visit_count: u32,
}

/// A line of the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum LogLine {
    Visit {
        url: String,
        #[serde(default)]
        title: Option<String>,
        at: u64,
    },
    Title {
        url: String,
        title: String,
    },
    /// A whole page, as a compacted log writes it.
    Place(Place),
    Remove {
        url: String,
    },
    /// Every visit since `since` goes (Clear browsing data, "last hour").
    ClearSince {
        since: u64,
    },
    /// Every visit from `since` to `until`, both included, goes (an extension's `history.deleteRange`).
    ClearRange {
        since: u64,
        until: u64,
    },
    ClearAll,
}

/// Whether visits to `url` are kept.
pub fn is_recordable(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or_default().to_ascii_lowercase();
    !matches!(
        scheme.as_str(),
        "about"
            | "data"
            | "blob"
            | "javascript"
            | "view-source"
            | "chrome"
            | "resource"
            | "moz-extension"
            | "chrome-extension"
            | "zendia"
    ) && !url.is_empty()
}

/// The history, in memory, with its log.
#[derive(Debug, Default)]
pub struct HistoryStore {
    path: Option<PathBuf>,
    places: BTreeMap<String, Place>,
    /// Stable ids for the model's entries, by URL.
    ids: BTreeMap<String, u64>,
    next_id: u64,
    lines: usize,
}

impl HistoryStore {
    /// Reads the log at `path` (none yet is an empty history) and compacts it when it has grown.
    pub fn open(path: Option<PathBuf>) -> Self {
        let mut store = Self {
            path: path.clone(),
            next_id: 1,
            ..Self::default()
        };
        if let Some(path) = &path
            && let Ok(text) = std::fs::read_to_string(path)
        {
            for line in text.lines() {
                if let Ok(entry) = serde_json::from_str::<LogLine>(line) {
                    store.apply(entry);
                    store.lines += 1;
                }
            }
        }
        if store.lines > store.places.len() * 3 + 64 {
            store.compact();
        }
        store
    }

    fn apply(&mut self, line: LogLine) {
        match line {
            LogLine::Visit { url, title, at } => {
                let place = self.places.entry(url.clone()).or_insert_with(|| Place {
                    url: url.clone(),
                    title: String::new(),
                    visits: Vec::new(),
                    visit_count: 0,
                });
                if let Some(title) = title.filter(|t| !t.is_empty()) {
                    place.title = title;
                }
                place.visits.insert(0, at);
                place.visits.truncate(VISITS_KEPT);
                place.visit_count += 1;
                self.id_for(&url);
            }
            LogLine::Title { url, title } => {
                if let Some(place) = self.places.get_mut(&url) {
                    place.title = title;
                }
            }
            LogLine::Place(place) => {
                let url = place.url.clone();
                self.places.insert(url.clone(), place);
                self.id_for(&url);
            }
            LogLine::Remove { url } => {
                self.places.remove(&url);
            }
            LogLine::ClearSince { since } => self.forget_visits(|at| at >= since),
            LogLine::ClearRange { since, until } => self.forget_visits(|at| (since..=until).contains(&at)),
            LogLine::ClearAll => self.places.clear(),
        }
    }

    /// Drops the visits `forget` picks, and the pages left without any.
    fn forget_visits(&mut self, forget: impl Fn(u64) -> bool) {
        self.places.retain(|_, place| {
            let before = place.visits.len();
            place.visits.retain(|at| !forget(*at));
            let removed = (before - place.visits.len()) as u32;
            place.visit_count = place.visit_count.saturating_sub(removed);
            !place.visits.is_empty()
        });
    }

    fn id_for(&mut self, url: &str) -> u64 {
        if let Some(id) = self.ids.get(url) {
            return *id;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.ids.insert(url.to_string(), id);
        id
    }

    fn append(&mut self, line: LogLine) {
        self.apply(line.clone());
        let Some(path) = &self.path else {
            return;
        };
        let Ok(text) = serde_json::to_string(&line) else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let mut options = std::fs::OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(path) {
            Ok(mut file) => {
                let _ = writeln!(file, "{text}");
                self.lines += 1;
            }
            Err(error) => eprintln!("zendia: could not write history: {error}"),
        }
        if self.lines > self.places.len() * 3 + 64 {
            self.compact();
        }
    }

    /// Rewrites the log as one line per page.
    fn compact(&mut self) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let mut text = String::new();
        for place in self.places.values() {
            if let Ok(line) = serde_json::to_string(&LogLine::Place(place.clone())) {
                text.push_str(&line);
                text.push('\n');
            }
        }
        if crate::passwords::write_private(&path, text.as_bytes()).is_ok() {
            self.lines = self.places.len();
        }
    }

    /// A page was visited. Returns whether the history changed.
    pub fn visit(&mut self, url: &str, title: Option<&str>, at: u64, reload: bool) -> bool {
        if !is_recordable(url) {
            return false;
        }
        if reload && self.places.contains_key(url) {
            return false;
        }
        self.append(LogLine::Visit {
            url: url.to_string(),
            title: title.map(str::to_string),
            at,
        });
        true
    }

    /// A visited page's title became known or changed.
    pub fn retitle(&mut self, url: &str, title: &str) -> bool {
        match self.places.get(url) {
            Some(place) if place.title != title && !title.is_empty() => {
                self.append(LogLine::Title {
                    url: url.to_string(),
                    title: title.to_string(),
                });
                true
            }
            _ => false,
        }
    }

    pub fn remove(&mut self, url: &str) {
        if self.places.contains_key(url) {
            self.append(LogLine::Remove { url: url.to_string() });
        }
    }

    /// Forgets every page of `host` and its subdomains ("Forget About This Site").
    pub fn forget_site(&mut self, host: &str) {
        let urls: Vec<String> = self
            .places
            .keys()
            .filter(|url| {
                crate::history::extract_host(url).is_some_and(|h| h == host || h.ends_with(&format!(".{host}")))
            })
            .cloned()
            .collect();
        for url in urls {
            self.remove(&url);
        }
    }

    /// Forgets visits since `since`, or everything.
    pub fn clear(&mut self, since: Option<u64>) {
        match since {
            Some(since) => self.append(LogLine::ClearSince { since }),
            None => {
                self.append(LogLine::ClearAll);
                self.compact();
            }
        }
    }

    /// Forgets the visits from `since` to `until`, both included. Returns the pages that are gone altogether.
    pub fn clear_range(&mut self, since: u64, until: u64) -> Vec<String> {
        let before: Vec<String> = self.places.keys().cloned().collect();
        self.append(LogLine::ClearRange { since, until });
        before
            .into_iter()
            .filter(|url| !self.places.contains_key(url))
            .collect()
    }

    /// Forgets the visits of one day in `tz` (`day_index` as `history::day_index` counts).
    pub fn clear_day(&mut self, day_index: i64, tz: &jiff::tz::TimeZone) {
        let urls: Vec<String> = self
            .places
            .values()
            .filter(|place| {
                place
                    .visits
                    .first()
                    .is_some_and(|at| crate::history::day_index(*at, tz) == day_index)
            })
            .map(|place| place.url.clone())
            .collect();
        for url in urls {
            self.remove(&url);
        }
    }

    pub fn places(&self) -> impl Iterator<Item = &Place> {
        self.places.values()
    }

    /// The entries the Library and the address bar show: one per page, latest visit first.
    pub fn entries(&self) -> Vec<HistoryEntry> {
        let mut entries: Vec<HistoryEntry> = self
            .places
            .values()
            .map(|place| HistoryEntry {
                id: HistoryEntryId(self.ids.get(&place.url).copied().unwrap_or(0)),
                url: place.url.clone(),
                title: place.title.clone(),
                visited_at_unix: place.visits.first().copied().unwrap_or(0),
                visit_count: place.visit_count,
            })
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.visited_at_unix));
        entries
    }

    pub fn url_of(&self, id: HistoryEntryId) -> Option<String> {
        self.ids.iter().find(|(_, v)| **v == id.0).map(|(url, _)| url.clone())
    }
}

/// `<profile>/history.jsonl`, or `$ZENDIA_PROFILE_DIR/history.jsonl` when that is set.
pub fn history_profile_path() -> Option<PathBuf> {
    crate::autofill::profile_file(HISTORY_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        std::env::temp_dir()
            .join(format!("zendia-history-{}", crate::passwords::new_guid()))
            .join(HISTORY_FILE)
    }

    #[test]
    fn visits_persist_and_count() {
        let path = temp();
        let mut store = HistoryStore::open(Some(path.clone()));
        assert!(store.visit("https://a.test/", Some("A"), 100, false));
        assert!(store.visit("https://a.test/", None, 200, false));
        assert!(
            !store.visit("https://a.test/", None, 300, true),
            "a reload is not a visit"
        );
        assert!(!store.visit("about:blank", None, 300, false));
        assert!(!store.visit("data:text/html,x", None, 300, false));
        store.retitle("https://a.test/", "A page");
        let reopened = HistoryStore::open(Some(path.clone()));
        let entries = reopened.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].visit_count, 2);
        assert_eq!(entries[0].visited_at_unix, 200);
        assert_eq!(entries[0].title, "A page");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn clearing_removes_recent_visits_and_whole_sites() {
        let path = temp();
        let mut store = HistoryStore::open(Some(path.clone()));
        store.visit("https://a.test/", None, 100, false);
        store.visit("https://a.test/", None, 5000, false);
        store.visit("https://b.test/", None, 5000, false);
        store.visit("https://www.c.test/x", None, 50, false);
        store.clear(Some(1000));
        let entries = store.entries();
        assert_eq!(entries.len(), 2, "b only had recent visits");
        assert_eq!(
            entries
                .iter()
                .find(|e| e.url == "https://a.test/")
                .unwrap()
                .visited_at_unix,
            100
        );
        store.forget_site("c.test");
        assert_eq!(HistoryStore::open(Some(path.clone())).entries().len(), 1);
        store.clear(None);
        assert!(HistoryStore::open(Some(path.clone())).entries().is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn clearing_a_range_keeps_the_visits_around_it() {
        let path = temp();
        let mut store = HistoryStore::open(Some(path.clone()));
        store.visit("https://a.test/", None, 100, false);
        store.visit("https://a.test/", None, 200, false);
        store.visit("https://a.test/", None, 300, false);
        store.visit("https://b.test/", None, 200, false);
        store.visit("https://c.test/", None, 301, false);
        assert_eq!(store.clear_range(200, 300), ["https://b.test/"]);
        // The same after replaying the log.
        for store in [store, HistoryStore::open(Some(path.clone()))] {
            let entries: Vec<_> = store
                .entries()
                .into_iter()
                .map(|e| (e.url, e.visited_at_unix, e.visit_count))
                .collect();
            assert_eq!(
                entries,
                [
                    ("https://c.test/".to_string(), 301, 1),
                    ("https://a.test/".to_string(), 100, 1)
                ]
            );
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn clearing_a_day_goes_by_the_time_zone() {
        let berlin = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        let unix = |time: &str| time.parse::<jiff::Timestamp>().unwrap().as_second() as u64;
        let path = temp();
        let mut store = HistoryStore::open(Some(path.clone()));
        // 23:30 on December 31 and 00:30 on January 1 in Berlin; both are December 31 in UTC.
        store.visit("https://old-year.test/", None, unix("2026-12-31T22:30:00Z"), false);
        let new_year = unix("2026-12-31T23:30:00Z");
        store.visit("https://new-year.test/", None, new_year, false);
        store.clear_day(crate::history::day_index(new_year, &berlin), &berlin);
        let urls: Vec<_> = store.entries().into_iter().map(|e| e.url).collect();
        assert_eq!(urls, ["https://old-year.test/"]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_log_compacts_when_it_grows() {
        let path = temp();
        let mut store = HistoryStore::open(Some(path.clone()));
        for at in 0..200 {
            store.visit("https://a.test/", None, at, false);
        }
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        assert!(lines < 100, "{lines} lines");
        let reopened = HistoryStore::open(Some(path.clone()));
        assert_eq!(reopened.entries()[0].visit_count, 200);
        assert_eq!(reopened.places().next().unwrap().visits.len(), VISITS_KEPT);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }
}
