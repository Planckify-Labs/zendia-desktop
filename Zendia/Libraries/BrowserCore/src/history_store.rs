// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The browsing history kept in the profile: every visit the engine reports, as the old Zendia's (Firefox's)
//! Places kept them, read by the Library's History section and the address bar.
//!
//! The file, `history.jsonl`, is a log: each visit and title change is a line appended as it happens, so a visit costs
//! one short write. Reading it replays the log; when the log has grown well past what it describes, it is rewritten as
//! one line per page. Forgetting pages or visits rewrites it at once, so that what was forgotten is not left readable in
//! the file. Its line is appended first: should the rewrite fail, the pages stay forgotten and it is tried again.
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

impl LogLine {
    /// Whether the line forgets something that lines before it still name.
    fn forgets(&self) -> bool {
        matches!(
            self,
            Self::Remove { .. } | Self::ClearSince { .. } | Self::ClearRange { .. } | Self::ClearAll
        )
    }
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
    /// The file still holds lines about forgotten pages, and has to be rewritten.
    holds_forgotten: bool,
    /// The file is there but could not be read, so it may hold pages that are not in memory. Rewriting it would lose them.
    unread: bool,
    /// The file may end in the middle of a line, which the next line must not continue.
    ends_in_partial_line: bool,
}

impl HistoryStore {
    /// Reads the log at `path` (none yet is an empty history) and compacts it when it has grown.
    pub fn open(path: Option<PathBuf>) -> Self {
        let mut store = Self {
            path: path.clone(),
            next_id: 1,
            ..Self::default()
        };
        if let Some(path) = &path {
            match std::fs::read(path) {
                Ok(bytes) => {
                    store.ends_in_partial_line = bytes.last().is_some_and(|byte| *byte != b'\n');
                    // Line by line, as bytes: a damaged line costs only itself.
                    for line in bytes.split(|byte| *byte == b'\n') {
                        if let Ok(entry) = serde_json::from_slice::<LogLine>(line) {
                            store.holds_forgotten |= entry.forgets();
                            store.apply(entry);
                            store.lines += 1;
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    eprintln!("zendia: could not read history: {error}");
                    store.unread = true;
                    store.ends_in_partial_line = true;
                }
            }
        }
        store.compact_if_needed();
        store
    }

    /// Whether the store knows every page its file holds.
    pub fn is_complete(&self) -> bool {
        !self.unread
    }

    pub fn contains(&self, url: &str) -> bool {
        self.places.contains_key(url)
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
        self.append_all(vec![line]);
    }

    /// Applies `lines` and appends them to the log in one write, then rewrites the log at most once.
    fn append_all(&mut self, lines: Vec<LogLine>) {
        let mut text = String::new();
        let mut written = 0;
        for line in lines {
            if let Ok(json) = serde_json::to_string(&line) {
                text.push_str(&json);
                text.push('\n');
                written += 1;
            }
            self.holds_forgotten |= line.forgets();
            self.apply(line);
        }
        let Some(path) = &self.path else {
            return;
        };
        if self.ends_in_partial_line {
            text.insert(0, '\n');
        }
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
            Ok(mut file) => match file.write_all(text.as_bytes()) {
                Ok(()) => {
                    self.lines += written;
                    self.ends_in_partial_line = false;
                }
                Err(error) => {
                    eprintln!("zendia: could not write history: {error}");
                    self.ends_in_partial_line = true;
                }
            },
            Err(error) => eprintln!("zendia: could not write history: {error}"),
        }
        self.compact_if_needed();
    }

    /// Rewrites the log when it holds something forgotten, or has grown well past what it describes.
    fn compact_if_needed(&mut self) {
        if !self.unread && (self.holds_forgotten || self.lines > self.places.len() * 3 + 64) {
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
        match crate::passwords::write_private(&path, text.as_bytes()) {
            Ok(()) => {
                self.lines = self.places.len();
                self.holds_forgotten = false;
                self.ends_in_partial_line = false;
            }
            Err(error) => eprintln!("zendia: could not rewrite history: {error}"),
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
        self.remove_all(vec![url.to_string()]);
    }

    /// Forgets every page of `urls`, rewriting the file once.
    pub fn remove_all(&mut self, urls: Vec<String>) {
        let lines: Vec<LogLine> = urls
            .into_iter()
            .filter(|url| self.places.contains_key(url))
            .map(|url| LogLine::Remove { url })
            .collect();
        if lines.is_empty() {
            // Nothing new to forget, but the last rewrite may have failed.
            self.compact_if_needed();
        } else {
            self.append_all(lines);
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
        self.remove_all(urls);
    }

    /// Whether forgetting the visits `forget` picks would change the history, as far as it is known.
    fn has_visits(&self, forget: impl Fn(u64) -> bool) -> bool {
        self.unread
            || self
                .places
                .values()
                .any(|place| place.visits.iter().any(|at| forget(*at)))
    }

    /// Forgets visits since `since`, or everything.
    pub fn clear(&mut self, since: Option<u64>) {
        match since {
            Some(since) => {
                if self.has_visits(|at| at >= since) {
                    self.append(LogLine::ClearSince { since });
                } else {
                    self.compact_if_needed();
                }
            }
            None => {
                // Everything goes, so there is nothing in an unread file to keep.
                self.unread = false;
                self.append(LogLine::ClearAll);
            }
        }
    }

    /// Forgets the visits from `since` to `until`, both included. Returns the pages that are gone altogether.
    pub fn clear_range(&mut self, since: u64, until: u64) -> Vec<String> {
        if !self.has_visits(|at| (since..=until).contains(&at)) {
            self.compact_if_needed();
            return Vec::new();
        }
        let before: Vec<String> = self.places.keys().cloned().collect();
        self.append(LogLine::ClearRange { since, until });
        before
            .into_iter()
            .filter(|url| !self.places.contains_key(url))
            .collect()
    }

    /// Forgets the visits of one day (`day_index` as `history::day_index` counts).
    pub fn clear_day(&mut self, day_index: i64) {
        let urls: Vec<String> = self
            .places
            .values()
            .filter(|place| {
                place
                    .visits
                    .first()
                    .is_some_and(|at| crate::history::day_index(*at) == day_index)
            })
            .map(|place| place.url.clone())
            .collect();
        self.remove_all(urls);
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

    /// A store that visited a page of `gone.test` twice and one of `kept.test`, and its file.
    fn store_with_a_page_to_forget() -> (PathBuf, HistoryStore) {
        let path = temp();
        let mut store = HistoryStore::open(Some(path.clone()));
        store.visit("https://kept.test/", Some("Kept"), 100, false);
        store.visit("https://gone.test/a", Some("Secret"), 90_000, false);
        store.visit("https://gone.test/a", None, 90_010, false);
        (path, store)
    }

    #[test]
    fn forgotten_pages_leave_the_file_at_once() {
        type Forget = fn(&mut HistoryStore);
        let ways: [(&str, Forget); 6] = [
            ("remove", |store| store.remove("https://gone.test/a")),
            ("forget_site", |store| store.forget_site("gone.test")),
            ("clear since", |store| store.clear(Some(90_000))),
            ("clear_range", |store| {
                store.clear_range(90_000, 90_010);
            }),
            ("clear_day", |store| store.clear_day(1)),
            ("clear everything", |store| store.clear(None)),
        ];
        for (way, forget) in ways {
            let (path, mut store) = store_with_a_page_to_forget();
            forget(&mut store);
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains("gone.test") && !text.contains("Secret"), "{way}: {text}");
            let kept = way != "clear everything";
            assert_eq!(text.contains("kept.test"), kept, "{way}: {text}");
            let reopened = HistoryStore::open(Some(path.clone()));
            assert_eq!(reopened.entries().len(), usize::from(kept), "{way}");
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn opening_removes_what_older_versions_left_in_the_file() {
        let path = temp();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            concat!(
                r#"{"op":"visit","url":"https://gone.test/a","title":"Secret","at":100}"#,
                "\n",
                r#"{"op":"visit","url":"https://kept.test/","at":100}"#,
                "\n",
                r#"{"op":"remove","url":"https://gone.test/a"}"#,
                "\n",
            ),
        )
        .unwrap();
        let store = HistoryStore::open(Some(path.clone()));
        assert_eq!(store.entries().len(), 1);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("gone.test") && text.contains("kept.test"), "{text}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_failed_rewrite_keeps_the_page_forgotten_and_is_tried_again() {
        let (path, mut store) = store_with_a_page_to_forget();
        // A folder where the rewrite puts its temporary file makes it fail.
        let blocker = path.with_extension("json.tmp");
        std::fs::create_dir(&blocker).unwrap();
        store.remove("https://gone.test/a");
        assert!(std::fs::read_to_string(&path).unwrap().contains("gone.test"));
        assert_eq!(HistoryStore::open(Some(path.clone())).entries().len(), 1);
        std::fs::remove_dir(&blocker).unwrap();
        store.visit("https://new.test/", None, 90_020, false);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("gone.test") && text.contains("new.test"), "{text}");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn forgetting_again_repeats_a_failed_rewrite() {
        type Forget = fn(&mut HistoryStore);
        let ways: [Forget; 4] = [
            |store| store.remove("https://gone.test/a"),
            |store| store.forget_site("gone.test"),
            |store| store.clear(Some(90_000)),
            |store| {
                store.clear_range(90_000, 90_010);
            },
        ];
        for forget in ways {
            let (path, mut store) = store_with_a_page_to_forget();
            let blocker = path.with_extension("json.tmp");
            std::fs::create_dir(&blocker).unwrap();
            forget(&mut store);
            assert!(std::fs::read_to_string(&path).unwrap().contains("gone.test"));
            std::fs::remove_dir(&blocker).unwrap();
            forget(&mut store);
            assert!(!std::fs::read_to_string(&path).unwrap().contains("gone.test"));
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn a_partial_line_does_not_take_the_next_one_with_it() {
        let (path, store) = store_with_a_page_to_forget();
        drop(store);
        let mut text = std::fs::read_to_string(&path).unwrap();
        text.push_str(r#"{"op":"visit","url":"https://cut"#);
        std::fs::write(&path, text).unwrap();
        let mut store = HistoryStore::open(Some(path.clone()));
        store.visit("https://next.test/", None, 90_020, false);
        let reopened = HistoryStore::open(Some(path.clone()));
        assert!(reopened.contains("https://next.test/"));
        assert_eq!(reopened.entries().len(), 3);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_damaged_line_costs_only_itself() {
        let (path, store) = store_with_a_page_to_forget();
        drop(store);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes.extend_from_slice(b"{\"op\":\"visit\",\"url\":\"https://bad.test/\xff\",\"at\":1}\n");
        std::fs::write(&path, bytes).unwrap();
        let mut store = HistoryStore::open(Some(path.clone()));
        assert_eq!(store.entries().len(), 2);
        // Forgetting a page rewrites the file, which must not lose the others.
        store.remove("https://gone.test/a");
        assert_eq!(
            HistoryStore::open(Some(path.clone())).entries()[0].url,
            "https://kept.test/"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn an_unreadable_file_is_not_rewritten() {
        // Reading a folder fails, as reading a locked file does.
        let path = temp();
        std::fs::create_dir_all(&path).unwrap();
        let mut store = HistoryStore::open(Some(path.clone()));
        assert!(!store.is_complete());
        store.visit("https://a.test/", None, 100, false);
        store.remove("https://a.test/");
        assert!(path.is_dir());
        assert!(!path.with_extension("json.tmp").exists());
        // Clearing everything does replace it, once that is possible.
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, r#"{"op":"visit","url":"https://unseen.test/","at":1}"#).unwrap();
        store.clear(None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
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
