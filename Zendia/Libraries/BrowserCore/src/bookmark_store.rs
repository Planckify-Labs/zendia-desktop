// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Persistence of bookmarks and bookmark folders in `<profile>/bookmarks.json`.

use crate::model::{Bookmark, BookmarkFolder, BookmarkId, SpaceId, root_bookmark_folders};
use crate::settings::zendia_profile_dir;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const BOOKMARK_STORE_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BookmarkStoreRecord {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub folders: Vec<StoredFolder>,
    #[serde(default)]
    pub bookmarks: Vec<StoredBookmark>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFolder {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub parent: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredBookmark {
    pub id: u64,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub favicon: Option<String>,
    #[serde(default)]
    pub folder_id: u64,
    #[serde(default)]
    pub spaces: Vec<u64>,
    #[serde(default)]
    pub created_at_unix: u64,
}

/// `<profile>/bookmarks.json`, or `$ZENDIA_PROFILE_DIR/bookmarks.json` when that is set.
pub fn bookmark_store_profile_path() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("ZENDIA_PROFILE_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir).join("bookmarks.json"));
    }
    zendia_profile_dir().map(|dir| dir.join("bookmarks.json"))
}

pub fn record_from(folders: &[BookmarkFolder], bookmarks: &[Bookmark]) -> BookmarkStoreRecord {
    BookmarkStoreRecord {
        version: BOOKMARK_STORE_VERSION,
        folders: folders
            .iter()
            .filter(|folder| folder.parent.is_some())
            .map(|folder| StoredFolder {
                id: folder.id,
                title: folder.title.clone(),
                parent: folder.parent,
            })
            .collect(),
        bookmarks: bookmarks
            .iter()
            .map(|bookmark| StoredBookmark {
                id: bookmark.id.0,
                url: bookmark.url.clone(),
                title: bookmark.title.clone(),
                favicon: bookmark.favicon.clone(),
                folder_id: bookmark.folder_id,
                spaces: bookmark.spaces.iter().map(|space| space.0).collect(),
                created_at_unix: bookmark.created_at_unix,
            })
            .collect(),
    }
}

/// The folders (the three roots first) and bookmarks of `record`. A bookmark whose folder is gone moves to the
/// toolbar.
pub fn model_from(record: &BookmarkStoreRecord) -> (Vec<BookmarkFolder>, Vec<Bookmark>) {
    let mut folders = root_bookmark_folders();
    folders.extend(record.folders.iter().filter(|f| f.id > 3).map(|f| BookmarkFolder {
        id: f.id,
        title: f.title.clone(),
        parent: f.parent,
    }));
    let title_of = |id: u64| folders.iter().find(|f| f.id == id).map(|f| f.title.clone());
    let bookmarks = record
        .bookmarks
        .iter()
        .map(|b| {
            let folder_id = if title_of(b.folder_id).is_some() {
                b.folder_id
            } else {
                crate::model::BOOKMARKS_TOOLBAR
            };
            Bookmark {
                id: BookmarkId(b.id),
                url: b.url.clone(),
                title: b.title.clone(),
                favicon: b.favicon.clone(),
                folder: title_of(folder_id),
                created_at_unix: b.created_at_unix,
                folder_id,
                spaces: b.spaces.iter().map(|id| SpaceId(*id)).collect(),
            }
        })
        .collect();
    (folders, bookmarks)
}

/// Writes `record` atomically (`.tmp`, sync, rename).
pub fn save_bookmark_store_to(path: &Path, record: &BookmarkStoreRecord) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create `{}`: {e}", parent.display()))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| format!("serialize bookmarks: {e}"))?;
    let mut file = File::create(&tmp).map_err(|e| format!("create `{}`: {e}", tmp.display()))?;
    file.write_all(&bytes)
        .map_err(|e| format!("write `{}`: {e}", tmp.display()))?;
    file.sync_all().map_err(|e| format!("sync `{}`: {e}", tmp.display()))?;
    drop(file);
    fs::rename(&tmp, path).map_err(|e| format!("rename `{}`: {e}", tmp.display()))
}

/// Reads `path`; `None` when there is no file yet.
pub fn load_bookmark_store_from(path: &Path) -> Result<Option<BookmarkStoreRecord>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(path).map_err(|e| format!("read `{}`: {e}", path.display()))?;
    let record: BookmarkStoreRecord =
        serde_json::from_slice(&bytes).map_err(|e| format!("parse `{}`: {e}", path.display()))?;
    if record.version > BOOKMARK_STORE_VERSION {
        return Err(format!("unsupported future bookmarks.json version {}", record.version));
    }
    Ok(Some(record))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_folders_and_bookmarks() {
        let mut folders = root_bookmark_folders();
        folders.push(BookmarkFolder {
            id: 4,
            title: "Reading".to_string(),
            parent: Some(crate::model::OTHER_BOOKMARKS),
        });
        let bookmarks = vec![Bookmark {
            id: BookmarkId(9),
            url: "https://example.com/".to_string(),
            title: "Example".to_string(),
            favicon: None,
            folder: Some("Reading".to_string()),
            created_at_unix: 5,
            folder_id: 4,
            spaces: vec![SpaceId(2)],
        }];
        let record = record_from(&folders, &bookmarks);
        assert_eq!(model_from(&record), (folders, bookmarks));

        let dir = std::env::temp_dir().join(format!("zendia-bookmarks-{}", std::process::id()));
        let path = dir.join("bookmarks.json");
        save_bookmark_store_to(&path, &record).unwrap();
        assert_eq!(load_bookmark_store_from(&path).unwrap(), Some(record));
        let _ = fs::remove_dir_all(dir);
    }
}
