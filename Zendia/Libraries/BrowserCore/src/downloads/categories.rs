// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Categories (by file extension, each with its own folder), where a new download is saved, what happens when the
//! same address is added twice, and the list's filters.

use crate::model::{Download, DownloadKind, DownloadStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A category: a name, the extensions it takes, and an optional folder for them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Category {
    /// Stable id: `compressed`, `documents`, `music`, `programs`, `video`, `images`, `other`, or `user-<n>`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Absolute, or relative to the main downloads folder (`Music`). `None` saves into the main folder.
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub built_in: bool,
}

fn exts(list: &[&str]) -> Vec<String> {
    list.iter().map(|e| e.to_string()).collect()
}

/// The built-in categories, in the order the list shows them. `Other` comes last and takes everything else.
pub fn built_in_categories() -> Vec<Category> {
    let c = |id: &str, name: &str, list: &[&str]| Category {
        id: id.to_string(),
        name: name.to_string(),
        extensions: exts(list),
        folder: None,
        built_in: true,
    };
    vec![
        c(
            "compressed",
            "Compressed",
            &[
                "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "lz", "lzma", "cab", "arj",
                "iso", "img", "dmg",
            ],
        ),
        c(
            "documents",
            "Documents",
            &[
                "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "epub", "mobi", "xls", "xlsx", "ods", "csv", "ppt",
                "pptx", "odp",
            ],
        ),
        c(
            "music",
            "Music",
            &[
                "mp3", "flac", "ogg", "opus", "m4a", "aac", "wav", "wma", "aiff", "ape", "mka",
            ],
        ),
        c(
            "programs",
            "Programs",
            &[
                "exe",
                "msi",
                "msix",
                "deb",
                "rpm",
                "apk",
                "appimage",
                "flatpakref",
                "pkg",
                "run",
                "sh",
                "jar",
                "bin",
            ],
        ),
        c(
            "video",
            "Video",
            &[
                "mp4", "mkv", "webm", "avi", "mov", "wmv", "flv", "m4v", "mpg", "mpeg", "ts", "3gp", "ogv",
            ],
        ),
        c(
            "images",
            "Images",
            &[
                "jpg", "jpeg", "png", "gif", "webp", "avif", "bmp", "tif", "tiff", "svg", "heic", "ico", "raw",
            ],
        ),
        c("other", "Other", &[]),
    ]
}

/// The extension that decides a category: `.tar.gz` counts as `gz`, an upper-case name as lower case.
pub fn category_extension(file_name: &str) -> String {
    file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e.len() <= 12 && !e.contains('/'))
        .unwrap_or_default()
}

/// The category a file name falls in. User categories are tried before built-in ones; `other` takes the rest.
pub fn category_for<'a>(categories: &'a [Category], file_name: &str) -> Option<&'a Category> {
    let ext = category_extension(file_name);
    let wants = |c: &&Category| !ext.is_empty() && c.extensions.iter().any(|e| e.eq_ignore_ascii_case(&ext));
    categories
        .iter()
        .filter(|c| !c.built_in)
        .find(wants)
        .or_else(|| categories.iter().filter(|c| c.built_in).find(wants))
        .or_else(|| categories.iter().find(|c| c.id == "other"))
}

/// The folder a new download of `file_name` goes to: its category's folder when it has one (relative folders sit
/// inside the main folder), otherwise the main folder.
pub fn save_folder(categories: &[Category], main_folder: &Path, file_name: &str) -> PathBuf {
    match category_for(categories, file_name).and_then(|c| c.folder.as_deref()) {
        Some(folder) => category_dir(folder, main_folder),
        None => main_folder.to_path_buf(),
    }
}

/// A category's folder on disk: absolute, from the home folder (`~/`), or inside the main folder.
pub fn category_dir(folder: &str, main_folder: &Path) -> PathBuf {
    if Path::new(folder).is_absolute() {
        PathBuf::from(folder)
    } else if let Some(rest) = folder.strip_prefix("~/") {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|h| PathBuf::from(h).join(rest))
            .unwrap_or_else(|| main_folder.join(rest))
    } else {
        main_folder.join(folder)
    }
}

/// The categories with the folder each one saves to: when downloads are sorted into folders, a category without a
/// folder of its own gets one named after it inside the main folder (`Video`, `Music`, …); `Other` stays in the main
/// folder.
pub fn with_folders(categories: &[Category], sorted: bool) -> Vec<Category> {
    let mut cats = categories.to_vec();
    if sorted {
        for c in &mut cats {
            if c.id != "other" && c.folder.as_deref().is_none_or(|f| f.trim().is_empty()) {
                let name: String = c
                    .name
                    .trim()
                    .chars()
                    .map(|ch| {
                        if matches!(ch, '/' | '\\') || ch.is_control() {
                            '-'
                        } else {
                            ch
                        }
                    })
                    .collect();
                if !name.is_empty() && name != "." && name != ".." {
                    c.folder = Some(name);
                }
            }
        }
    }
    cats
}

/// The folders galleries and torrents go to when downloads are sorted into folders.
pub const GALLERIES_FOLDER: &str = "Galleries";
pub const TORRENTS_FOLDER: &str = "Torrents";

/// What to do when an address is already in the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuplicatePolicy {
    /// Ask each time.
    #[default]
    Ask,
    /// Download again under a numbered name (`file (1).zip`).
    Number,
    /// Resume the unfinished one, or show the finished one.
    ResumeExisting,
    /// Open the file already downloaded.
    OpenExisting,
}

/// What adding a known address leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DuplicateOutcome {
    /// Not in the list (or only cancelled or failed copies): add it.
    New,
    /// Ask, naming the existing row.
    Ask { existing: crate::model::DownloadId },
    /// Add it again with a numbered name.
    Number,
    /// Resume this unfinished row.
    Resume { existing: crate::model::DownloadId },
    /// Open the finished file of this row.
    Open { existing: crate::model::DownloadId },
}

fn same_address(a: &str, b: &str) -> bool {
    let strip = |s: &str| {
        s.trim()
            .trim_end_matches('/')
            .split('#')
            .next()
            .unwrap_or_default()
            .to_string()
    };
    strip(a) == strip(b)
}

/// Decides what adding `url` does under `policy`.
pub fn duplicate_outcome(downloads: &[Download], url: &str, policy: DuplicatePolicy) -> DuplicateOutcome {
    let Some(existing) = downloads
        .iter()
        .filter(|d| !matches!(d.status, DownloadStatus::Cancelled | DownloadStatus::Failed { .. }))
        .filter(|d| same_address(&d.url, url) || d.final_url.as_deref().is_some_and(|f| same_address(f, url)))
        .max_by_key(|d| d.added_at_unix)
    else {
        return DuplicateOutcome::New;
    };
    let finished = existing.status == DownloadStatus::Completed;
    match policy {
        DuplicatePolicy::Ask => DuplicateOutcome::Ask { existing: existing.id },
        DuplicatePolicy::Number => DuplicateOutcome::Number,
        DuplicatePolicy::ResumeExisting if finished => DuplicateOutcome::Open { existing: existing.id },
        DuplicatePolicy::ResumeExisting => DuplicateOutcome::Resume { existing: existing.id },
        DuplicatePolicy::OpenExisting if finished => DuplicateOutcome::Open { existing: existing.id },
        DuplicatePolicy::OpenExisting => DuplicateOutcome::Resume { existing: existing.id },
    }
}

/// A status filter of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusFilter {
    /// Downloading, starting, waiting to retry, or queued.
    Active,
    Paused,
    Finished,
    /// Failed, damaged or cancelled.
    Problems,
}

impl StatusFilter {
    pub const ALL: [StatusFilter; 4] = [Self::Active, Self::Paused, Self::Finished, Self::Problems];

    pub fn label(self) -> &'static str {
        match self {
            Self::Active => "Active",
            Self::Paused => "Paused",
            Self::Finished => "Finished",
            Self::Problems => "Problems",
        }
    }

    pub fn matches(self, d: &Download) -> bool {
        match self {
            Self::Active => matches!(
                d.status,
                DownloadStatus::InProgress
                    | DownloadStatus::Probing
                    | DownloadStatus::Queued
                    | DownloadStatus::Verifying
                    | DownloadStatus::WaitingToRetry { .. }
            ),
            Self::Paused => d.status == DownloadStatus::Paused,
            Self::Finished => d.status == DownloadStatus::Completed,
            Self::Problems => matches!(
                d.status,
                DownloadStatus::Failed { .. } | DownloadStatus::Damaged { .. } | DownloadStatus::Cancelled
            ),
        }
    }
}

/// The D3 filters on top of D0's file groups and time: status, category, queue, kind, and words found in the name,
/// the address or the description.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListFilter {
    pub statuses: Vec<StatusFilter>,
    pub categories: Vec<String>,
    pub queues: Vec<String>,
    pub kinds: Vec<DownloadKind>,
    pub words: String,
}

impl ListFilter {
    pub fn is_active(&self) -> bool {
        !self.statuses.is_empty()
            || !self.categories.is_empty()
            || !self.queues.is_empty()
            || !self.kinds.is_empty()
            || !self.words.trim().is_empty()
    }

    /// Whether a row passes: every non-empty part must match (within a part, any choice matches).
    pub fn matches(&self, d: &Download, categories: &[Category]) -> bool {
        if !self.statuses.is_empty() && !self.statuses.iter().any(|s| s.matches(d)) {
            return false;
        }
        if !self.categories.is_empty() {
            let cat = d
                .category
                .clone()
                .or_else(|| category_for(categories, &d.filename).map(|c| c.id.clone()))
                .unwrap_or_default();
            if !self.categories.contains(&cat) {
                return false;
            }
        }
        if !self.queues.is_empty() {
            let queue = d
                .queue_id
                .clone()
                .unwrap_or_else(|| super::queues::MAIN_QUEUE.to_string());
            if !self.queues.contains(&queue) {
                return false;
            }
        }
        if !self.kinds.is_empty() && !self.kinds.contains(&d.kind) {
            return false;
        }
        let haystack = format!("{} {} {}", d.filename, d.url, d.description).to_lowercase();
        self.words
            .split_whitespace()
            .all(|w| haystack.contains(&w.to_lowercase()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DownloadId;

    #[test]
    fn sorted_downloads_get_a_folder_per_category() {
        let mut cats = built_in_categories();
        cats[0].folder = Some("/srv/archives".into());
        cats.push(Category {
            id: "c1".into(),
            name: "Disk/images".into(),
            extensions: vec!["iso".into()],
            folder: None,
            built_in: false,
        });
        let main = Path::new("/home/me/Downloads");
        let sorted = with_folders(&cats, true);
        assert_eq!(save_folder(&sorted, main, "talk.mp4"), main.join("Video"));
        assert_eq!(save_folder(&sorted, main, "song.m4a"), main.join("Music"));
        assert_eq!(save_folder(&sorted, main, "a.pdf"), main.join("Documents"));
        assert_eq!(
            save_folder(&sorted, main, "a.zip"),
            PathBuf::from("/srv/archives"),
            "a folder set stays"
        );
        assert_eq!(
            save_folder(&sorted, main, "x.unknown"),
            main.to_path_buf(),
            "Other stays in the main folder"
        );
        // A category of one's own is asked first: its files go to its folder.
        assert_eq!(save_folder(&sorted, main, "debian.iso"), main.join("Disk-images"));
        let mine = sorted.iter().find(|c| c.id == "c1").unwrap();
        assert_eq!(
            mine.folder.as_deref(),
            Some("Disk-images"),
            "no path separator in a folder name"
        );
        let flat = with_folders(&built_in_categories(), false);
        assert_eq!(
            save_folder(&flat, main, "talk.mp4"),
            main.to_path_buf(),
            "off: all in the main folder"
        );
    }

    #[test]
    fn categories_by_extension_with_user_ones_first() {
        let mut cats = built_in_categories();
        assert_eq!(category_for(&cats, "a.TAR.GZ").unwrap().id, "compressed");
        assert_eq!(category_for(&cats, "Song.FLAC").unwrap().id, "music");
        assert_eq!(category_for(&cats, "noext").unwrap().id, "other");
        assert_eq!(category_for(&cats, "weird.xyz").unwrap().id, "other");
        cats.push(Category {
            id: "user-1".into(),
            name: "Disk images".into(),
            extensions: exts(&["iso", "img"]),
            folder: Some("/srv/isos".into()),
            built_in: false,
        });
        assert_eq!(category_for(&cats, "debian.iso").unwrap().id, "user-1");
        let main = Path::new("/home/me/Downloads");
        assert_eq!(save_folder(&cats, main, "debian.iso"), PathBuf::from("/srv/isos"));
        assert_eq!(save_folder(&cats, main, "a.zip"), main.to_path_buf());
        cats[2].folder = Some("Music".into());
        assert_eq!(save_folder(&cats, main, "x.mp3"), main.join("Music"));
    }

    fn row(id: u64, url: &str, status: DownloadStatus, added: u64) -> Download {
        Download {
            id: DownloadId(id),
            url: url.to_string(),
            filename: "a.zip".into(),
            status,
            added_at_unix: added,
            ..Download::default()
        }
    }

    #[test]
    fn duplicates_follow_the_policy() {
        let rows = vec![
            row(1, "https://x/a.zip", DownloadStatus::Completed, 10),
            row(2, "https://y/b.zip", DownloadStatus::Paused, 20),
            row(
                3,
                "https://z/c.zip",
                DownloadStatus::Failed { reason: String::new() },
                30,
            ),
        ];
        assert_eq!(
            duplicate_outcome(&rows, "https://q/new", DuplicatePolicy::Ask),
            DuplicateOutcome::New
        );
        assert_eq!(
            duplicate_outcome(&rows, "https://z/c.zip", DuplicatePolicy::Ask),
            DuplicateOutcome::New,
            "a failed copy does not count"
        );
        assert_eq!(
            duplicate_outcome(&rows, "https://x/a.zip#frag", DuplicatePolicy::Ask),
            DuplicateOutcome::Ask {
                existing: DownloadId(1)
            }
        );
        assert_eq!(
            duplicate_outcome(&rows, "https://x/a.zip", DuplicatePolicy::ResumeExisting),
            DuplicateOutcome::Open {
                existing: DownloadId(1)
            }
        );
        assert_eq!(
            duplicate_outcome(&rows, "https://y/b.zip/", DuplicatePolicy::ResumeExisting),
            DuplicateOutcome::Resume {
                existing: DownloadId(2)
            }
        );
        assert_eq!(
            duplicate_outcome(&rows, "https://y/b.zip", DuplicatePolicy::Number),
            DuplicateOutcome::Number
        );
    }

    #[test]
    fn filters_combine_status_category_queue_and_words() {
        let cats = built_in_categories();
        let mut a = row(1, "https://x/Holiday.mp4", DownloadStatus::InProgress, 1);
        a.filename = "Holiday.mp4".into();
        a.description = "beach trip".into();
        let mut b = row(2, "https://x/report.pdf", DownloadStatus::Completed, 2);
        b.filename = "report.pdf".into();
        b.queue_id = Some("night".into());
        let filter = ListFilter {
            statuses: vec![StatusFilter::Active],
            categories: vec!["video".into()],
            words: "BEACH".into(),
            ..ListFilter::default()
        };
        assert!(filter.matches(&a, &cats));
        assert!(!filter.matches(&b, &cats));
        let by_queue = ListFilter {
            queues: vec!["night".into()],
            ..ListFilter::default()
        };
        assert!(by_queue.matches(&b, &cats));
        assert!(
            !by_queue.matches(&a, &cats),
            "a row without a queue is in the main queue"
        );
    }
}
