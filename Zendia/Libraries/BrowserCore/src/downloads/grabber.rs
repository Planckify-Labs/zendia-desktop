// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The link grabber: links gathered from a page, a selection, the clipboard, a list file or Click'n'Load, grouped
//! into packages (split archives and files of the same name together), each with a folder and ticks; filters by
//! type and size; and a look-up of each link (name, size, online) before anything is downloaded.

use crate::downloads::archives::archive_stem;
use crate::downloads::categories::{Category, category_for};
use crate::model::DownloadId;
use serde::{Deserialize, Serialize};
use url::Url;
use zendia_download_protocol::grabber::{ClickNLoadPackage, ZipListing};
use zendia_download_protocol::volumes;

/// Where a link's look-up stands.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Lookup {
    #[default]
    Waiting,
    Checking,
    Online,
    Offline {
        reason: String,
    },
}

/// One link in the grabber.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrabItem {
    pub id: u64,
    pub url: String,
    pub name: String,
    /// Below the package folder (with folders, for site sets and server folders).
    pub path: String,
    pub size: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub cookie: Option<String>,
    pub checked: bool,
    pub lookup: Lookup,
}

/// A package: links that go together, into one folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrabPackage {
    pub id: u64,
    pub name: String,
    pub expanded: bool,
    /// Where the links came from: a page, "Clipboard", a site, a Click'n'Load page.
    pub source: String,
    pub items: Vec<GrabItem>,
    /// Passwords that came with the package (Click'n'Load); tried first on its archives.
    #[serde(default)]
    pub passwords: Vec<String>,
    /// Waiting for the server to list a folder or site set.
    #[serde(default)]
    pub expanding: Option<u64>,
    #[serde(default)]
    pub note: Option<String>,
}

impl GrabPackage {
    pub fn checked(&self) -> usize {
        self.items.iter().filter(|i| i.checked).count()
    }

    pub fn known_size(&self) -> u64 {
        self.items.iter().filter(|i| i.checked).filter_map(|i| i.size).sum()
    }
}

/// The grabber's filters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GrabFilters {
    /// Category ids to show; empty shows all.
    pub categories: Vec<String>,
    pub min_bytes: Option<u64>,
    pub max_bytes: Option<u64>,
    pub words: String,
    pub hide_offline: bool,
}

/// A ZIP on a server whose entries are being chosen.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZipPick {
    pub request_id: u64,
    pub url: String,
    pub name: String,
    pub entries: Vec<ZipListing>,
    pub chosen: Vec<usize>,
    pub loading: bool,
    pub error: Option<String>,
    pub total_bytes: u64,
}

/// A Click'n'Load package waiting for the person's answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClickNLoadOffer {
    pub id: u64,
    pub package: ClickNLoadPackage,
}

/// Everything the grabber holds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrabberState {
    pub packages: Vec<GrabPackage>,
    pub filters: GrabFilters,
    pub zip: Option<ZipPick>,
    pub offers: Vec<ClickNLoadOffer>,
    /// Whether the Click'n'Load listener is up, and why not when it failed.
    pub click_n_load: Option<bool>,
    pub click_n_load_error: Option<String>,
    pub next_id: u64,
}

impl GrabberState {
    pub fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn item_mut(&mut self, id: u64) -> Option<&mut GrabItem> {
        self.packages
            .iter_mut()
            .flat_map(|p| p.items.iter_mut())
            .find(|i| i.id == id)
    }

    pub fn total_checked(&self) -> usize {
        self.packages.iter().map(GrabPackage::checked).sum()
    }
}

/// The file name a link stands for: its last path part, decoded; the host when it has none.
pub fn name_of(url: &str) -> String {
    let Ok(u) = Url::parse(url) else {
        return url.chars().take(80).collect();
    };
    let last = u
        .path_segments()
        .and_then(|mut s| s.next_back().map(str::to_string))
        .filter(|s| !s.is_empty())
        .map(|s| {
            percent_encoding::percent_decode_str(&s)
                .decode_utf8_lossy()
                .into_owned()
        });
    last.unwrap_or_else(|| u.host_str().unwrap_or("download").to_string())
}

/// What links of the same package share: a split set's key, else the name without archive extensions or a
/// trailing number (`ep01`, `part 2`), lowercased.
pub fn package_key(name: &str) -> String {
    if let Some(v) = volumes::volume_of(name, &[]) {
        return v.key;
    }
    let stem = archive_stem(name);
    let stem = match stem.rsplit_once('.') {
        Some((s, ext)) if !s.is_empty() && ext.len() <= 5 => s.to_string(),
        _ => stem,
    };
    stem.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == '_' || c == '-' || c == '.')
        .to_ascii_lowercase()
}

/// The name shown for a package of `names`.
fn package_name(names: &[String]) -> String {
    let first = &names[0];
    if let Some(v) = volumes::volume_of(first, &[]) {
        return archive_stem(&v.stem);
    }
    let stem = archive_stem(first);
    let stem = match stem.rsplit_once('.') {
        Some((s, ext)) if !s.is_empty() && ext.len() <= 5 => s.to_string(),
        _ => stem,
    };
    let trimmed = stem.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ' || c == '_' || c == '-' || c == '.');
    if trimmed.is_empty() { stem } else { trimmed.to_string() }
}

/// Groups links into packages: links sharing a [`package_key`] form one; the rest go together into one named
/// `others` (the source's label).
pub fn group_links(urls: &[String], others: &str) -> Vec<(String, Vec<String>)> {
    let mut groups: Vec<(String, Vec<String>, Vec<String>)> = Vec::new();
    for url in urls {
        let name = name_of(url);
        let key = package_key(&name);
        match groups.iter_mut().find(|g| g.0 == key && !key.is_empty()) {
            Some(g) => {
                if !g.1.contains(url) {
                    g.1.push(url.clone());
                    g.2.push(name);
                }
            }
            None => groups.push((key, vec![url.clone()], vec![name])),
        }
    }
    let mut out = Vec::new();
    let mut loose = Vec::new();
    for (_, urls, names) in groups {
        if urls.len() > 1 {
            out.push((package_name(&names), urls));
        } else {
            loose.extend(urls);
        }
    }
    if !loose.is_empty() {
        out.push((others.to_string(), loose));
    }
    out
}

/// Whether the server should list `url` (a folder, or a site set) rather than look it up as one file.
pub fn needs_expanding(url: &str) -> bool {
    let Ok(u) = Url::parse(url) else {
        return false;
    };
    let host = u.host_str().unwrap_or_default().to_ascii_lowercase();
    let segs: Vec<&str> = u
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    match host.as_str() {
        "huggingface.co" => segs.len() >= 2 && !segs.contains(&"resolve") && !segs.contains(&"blob"),
        "github.com" => {
            segs.len() == 2
                || matches!(segs.get(2), Some(&"releases") | Some(&"tags") | Some(&"tree"))
                    && !segs.contains(&"download")
        }
        "drive.google.com" => segs.contains(&"folders"),
        "gofile.io" => segs.first() == Some(&"d"),
        "archive.org" | "www.archive.org" => segs.first() == Some(&"details"),
        h if h.ends_with("mediafire.com") => segs.first() == Some(&"folder"),
        _ => {
            (u.scheme().starts_with("http") || u.scheme().starts_with("ftp"))
                && u.path().ends_with('/')
                && u.query().is_none()
        }
    }
}

/// Whether `url` names a ZIP whose entries can be chosen.
pub fn is_zip(url: &str) -> bool {
    name_of(url).to_ascii_lowercase().ends_with(".zip") && (url.starts_with("http://") || url.starts_with("https://"))
}

/// Whether `item` shows under `filters`.
pub fn visible(item: &GrabItem, filters: &GrabFilters, categories: &[Category]) -> bool {
    if filters.hide_offline && matches!(item.lookup, Lookup::Offline { .. }) {
        return false;
    }
    if !filters.categories.is_empty() {
        let cat = category_for(categories, &item.name)
            .map(|c| c.id.clone())
            .unwrap_or_else(|| "other".into());
        if !filters.categories.contains(&cat) {
            return false;
        }
    }
    if let Some(size) = item.size
        && (filters.min_bytes.is_some_and(|m| size < m) || filters.max_bytes.is_some_and(|m| size > m))
    {
        return false;
    }
    let words = filters.words.trim().to_lowercase();
    words.is_empty()
        || words
            .split_whitespace()
            .all(|w| item.name.to_lowercase().contains(w) || item.url.to_lowercase().contains(w))
}

/// The folder a package's files go into, below the download folder: its name made safe.
pub fn package_folder(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim().trim_matches('.').to_string();
    if clean.is_empty() {
        "Package".into()
    } else {
        clean.chars().take(120).collect()
    }
}

/// The ids a started package's downloads got, to keep its passwords with them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartedPackage {
    pub name: String,
    pub downloads: Vec<DownloadId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_sets_and_same_names_make_packages() {
        let urls: Vec<String> = [
            "https://h.example/Movie.part1.rar",
            "https://h.example/Movie.part2.rar",
            "https://h.example/show_ep01.mkv",
            "https://h.example/show_ep02.mkv",
            "https://h.example/readme.txt",
            "https://h.example/backup.7z.001",
            "https://h.example/backup.7z.002",
            "https://h.example/a%20b.pdf",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let groups = group_links(&urls, "Other files");
        let names: Vec<(&str, usize)> = groups.iter().map(|(n, u)| (n.as_str(), u.len())).collect();
        assert_eq!(
            names,
            vec![("Movie", 2), ("show_ep", 2), ("backup", 2), ("Other files", 2)]
        );
        assert_eq!(name_of("https://h.example/a%20b.pdf"), "a b.pdf");
    }

    #[test]
    fn folders_and_site_sets_are_expanded() {
        for yes in [
            "https://mirror.example/pub/iso/",
            "ftp://ftp.example/pub/",
            "https://huggingface.co/org/model",
            "https://github.com/o/r/releases/tag/v1",
            "https://drive.google.com/drive/folders/1AbCdEfGhIjKlMnOp",
            "https://gofile.io/d/abc",
        ] {
            assert!(needs_expanding(yes), "{yes}");
        }
        for no in [
            "https://mirror.example/pub/iso/x.iso",
            "https://huggingface.co/o/m/resolve/main/a.bin",
            "https://github.com/o/r/releases/download/v1/a.zip",
            "https://example.org/?page=2/",
        ] {
            assert!(!needs_expanding(no), "{no}");
        }
        assert!(is_zip("https://h.example/files/pack.ZIP"));
    }

    #[test]
    fn filters_and_folders() {
        let item = GrabItem {
            id: 1,
            url: "https://h.example/v.mkv".into(),
            name: "v.mkv".into(),
            path: "v.mkv".into(),
            size: Some(2_000),
            sha256: None,
            cookie: None,
            checked: true,
            lookup: Lookup::Online,
        };
        let cats = crate::downloads::categories::built_in_categories();
        let mut f = GrabFilters::default();
        assert!(visible(&item, &f, &cats));
        f.categories = vec!["video".into()];
        assert!(visible(&item, &f, &cats));
        f.categories = vec!["music".into()];
        assert!(!visible(&item, &f, &cats));
        f.categories.clear();
        f.min_bytes = Some(5_000);
        assert!(!visible(&item, &f, &cats));
        assert_eq!(package_folder("a/b:c?"), "a_b_c_");
        assert_eq!(package_folder(".."), "Package");
    }
}
