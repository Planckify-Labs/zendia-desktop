/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What a new profile can copy from the one it was made from. A profile shares nothing by itself, so each of these is
//! asked for on its first tab, and is a copy from then on.

use super::{ProfileEntry, ProfileLook, hub_profile_id};
use crate::address_bar::SearchEngine;
use crate::bookmark_store::BookmarkStoreRecord;
use crate::import::{ImportedBookmarkNode, ImportedBookmarkTree};
use crate::model::{BOOKMARKS_MENU, BOOKMARKS_TOOLBAR, OTHER_BOOKMARKS};
use crate::passwords::{Login, Logins, LoginsError, LoginsKey};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

/// Something that can be copied from another profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProfileItem {
    Settings,
    Extensions,
    Bookmarks,
    Passwords,
}

impl ProfileItem {
    pub const ALL: [Self; 4] = [Self::Settings, Self::Extensions, Self::Bookmarks, Self::Passwords];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Extensions => "extensions",
            Self::Bookmarks => "bookmarks",
            Self::Passwords => "passwords",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Settings => "Settings",
            Self::Extensions => "Extensions",
            Self::Bookmarks => "Bookmarks",
            Self::Passwords => "Passwords",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Extensions => "extension",
            Self::Bookmarks => "bookmark",
            Self::Passwords => "key",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        Self::ALL
            .into_iter()
            .find(|item| item.as_str().eq_ignore_ascii_case(raw))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CopyStep {
    #[default]
    Ready,
    Copying,
    /// How many came along. Settings come as one.
    Copied(usize),
    /// Why it didn't work, in a few words.
    Failed(String),
}

/// One thing there is to copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyOffer {
    pub item: ProfileItem,
    /// How many there are to copy.
    pub count: usize,
    pub step: CopyStep,
}

impl CopyOffer {
    /// What its tile says about it. `with_vim` is whether the settings bring vim mode.
    pub fn state_text(&self, with_vim: bool) -> String {
        match (&self.step, self.item) {
            (CopyStep::Copying, _) => "Copying".to_string(),
            (CopyStep::Failed(why), _) => why.clone(),
            (CopyStep::Copied(_), ProfileItem::Settings) => "Copied".to_string(),
            (CopyStep::Copied(count), _) => format!("{count} copied"),
            (CopyStep::Ready, ProfileItem::Settings) if with_vim => "With Vim mode".to_string(),
            (CopyStep::Ready, ProfileItem::Settings) => "Not copied".to_string(),
            (CopyStep::Ready, _) => format!("{} to copy", self.count),
        }
    }
}

/// A profile that was made and not used yet, and what it can copy from the one it was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewProfileStart {
    pub from_name: String,
    pub from_look: ProfileLook,
    /// Whether that profile uses vim mode, which its settings bring along.
    pub with_vim: bool,
    pub offers: Vec<CopyOffer>,
    /// The folder of that profile.
    pub from_dir: PathBuf,
}

impl NewProfileStart {
    /// What `giver` has to copy. What it has none of isn't offered.
    pub fn from_giver(giver: &ProfileEntry) -> Self {
        let source = CopySource::new(&giver.path);
        let count_of = |item| match item {
            ProfileItem::Settings => 1,
            ProfileItem::Extensions => source.extension_packages().len(),
            ProfileItem::Bookmarks => source.bookmarks().map_or(0, |record| record.bookmarks.len()),
            ProfileItem::Passwords => source.password_count(),
        };
        Self {
            from_name: giver.name.clone(),
            from_look: giver.look(),
            with_vim: source.uses_vim(),
            offers: ProfileItem::ALL
                .into_iter()
                .map(|item| CopyOffer {
                    item,
                    count: count_of(item),
                    step: CopyStep::Ready,
                })
                .filter(|offer| offer.count > 0)
                .collect(),
            from_dir: giver.path.clone(),
        }
    }

    pub fn offer_mut(&mut self, item: ProfileItem) -> Option<&mut CopyOffer> {
        self.offers.iter_mut().find(|offer| offer.item == item)
    }
}

/// Reads what lies in another profile's folder. It never writes there, so the browser that has the profile can go on.
pub struct CopySource {
    zendia_dir: PathBuf,
    engine_config: PathBuf,
    engine_data: PathBuf,
}

impl CopySource {
    pub fn new(profile_root: &Path) -> Self {
        let id = hub_profile_id(profile_root);
        let engine = |part: &str| {
            profile_root
                .join("engine")
                .join(part)
                .join("Ladybird")
                .join("Profiles")
                .join(&id)
        };
        Self {
            zendia_dir: profile_root.join(super::ZENDIA_SUBDIR),
            engine_config: engine("config"),
            engine_data: engine("data"),
        }
    }

    /// `name` among the profile's own files.
    pub fn file(&self, name: &str) -> PathBuf {
        self.zendia_dir.join(name)
    }

    pub fn uses_vim(&self) -> bool {
        crate::settings::load_vim_config_from(&self.file("vim.conf"))
            .is_some_and(|record| record.vim_enabled == Some(true))
    }

    /// The setting `name` as the engine keeps it, as JSON.
    pub fn engine_setting(&self, name: &str) -> Option<serde_json::Value> {
        let text = fs::read_to_string(self.engine_config.join("Settings.json")).ok()?;
        let mut settings: serde_json::Value = serde_json::from_str(&text).ok()?;
        settings.get_mut(name).map(serde_json::Value::take)
    }

    /// The search engine that was chosen there. There is none as long as nobody chose.
    pub fn search_engine(&self) -> Option<SearchEngine> {
        let saved = self.engine_setting("searchEngine")?;
        let name = saved.get("engine")?.as_str()?;
        crate::onboarding::resolve_search_engine_by_name(name).or_else(|| {
            let added = saved.get("custom")?.as_array()?;
            let engine = added
                .iter()
                .find(|engine| engine.get("name").and_then(|name| name.as_str()) == Some(name))?;
            let suggestions = engine.get("suggestionsUrl").and_then(|url| url.as_str());
            Some(
                SearchEngine::new(name, engine.get("url")?.as_str()?)
                    .with_suggestions_url(suggestions.map(str::to_string)),
            )
        })
    }

    /// The packages of the installed extensions, with the id of each. An extension that was loaded from a folder has
    /// none, and stays behind.
    pub fn extension_packages(&self) -> Vec<(String, PathBuf)> {
        #[derive(Deserialize)]
        struct Index {
            extensions: Vec<Package>,
        }
        #[derive(Deserialize)]
        struct Package {
            id: String,
            file: String,
        }
        let packages = self.engine_data.join("ExtensionPackages");
        let Some(index) = fs::read(packages.join("index.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Index>(&bytes).ok())
        else {
            return Vec::new();
        };
        index
            .extensions
            .into_iter()
            .filter(|package| Path::new(&package.file).file_name() == Some(package.file.as_ref()))
            .map(|package| (package.id, packages.join(package.file)))
            .filter(|(_, path)| path.is_file())
            .collect()
    }

    fn bookmarks(&self) -> Option<BookmarkStoreRecord> {
        crate::bookmark_store::load_bookmark_store_from(&self.file("bookmarks.json"))
            .ok()
            .flatten()
    }

    /// The bookmarks in their folders. The spaces some belong to stay behind.
    pub fn bookmark_tree(&self) -> ImportedBookmarkTree {
        let Some(record) = self.bookmarks() else {
            return ImportedBookmarkTree::default();
        };
        let nodes = |root| bookmark_nodes(&record, root, 0);
        ImportedBookmarkTree {
            toolbar: nodes(BOOKMARKS_TOOLBAR),
            menu: nodes(BOOKMARKS_MENU),
            other: nodes(OTHER_BOOKMARKS),
        }
    }

    fn password_count(&self) -> usize {
        // NB: The sites and how many there are can be read without the key.
        #[derive(Deserialize)]
        struct Stored {
            #[serde(default)]
            logins: Vec<serde::de::IgnoredAny>,
        }
        fs::read(self.file("logins.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .map_or(0, |stored| stored.logins.len())
    }

    /// The saved logins, or why they can't be read, in a few words. This may wait for the keychain.
    pub fn passwords(&self) -> Result<Vec<Login>, String> {
        let key = crate::secrets::read_secret_of(&self.zendia_dir, crate::passwords::LOGINS_KEY)
            .and_then(|key| LoginsKey::from_base64(&key));
        // NB: A primary password seals the logins by itself, so the key from the keychain says nothing then.
        let is_locked = |error: &LoginsError| matches!(error, LoginsError::Locked);
        let file = self.file("logins.json");
        let read = match &key {
            Some(key) => Logins::load(&file, key, None),
            None => LoginsKey::generate()
                .map_err(LoginsError::Damaged)
                .and_then(|key| Logins::load(&file, &key, None)),
        };
        read.map(|logins| logins.logins).map_err(|error| {
            if is_locked(&error) {
                "Locked by its primary password".to_string()
            } else {
                eprintln!("zendia: could not read the other profile's passwords: {error}");
                "Couldn’t be read".to_string()
            }
        })
    }
}

/// What lies in the folder `parent`. A folder inside itself ends where the browser's own folders would.
fn bookmark_nodes(record: &BookmarkStoreRecord, parent: u64, depth: usize) -> Vec<ImportedBookmarkNode> {
    const MAX_DEPTH: usize = 32;
    if depth > MAX_DEPTH {
        return Vec::new();
    }
    let folders = record
        .folders
        .iter()
        .filter(|folder| folder.parent == Some(parent) && folder.id != parent)
        .map(|folder| ImportedBookmarkNode::Folder {
            title: folder.title.clone(),
            children: bookmark_nodes(record, folder.id, depth + 1),
        });
    let bookmarks = record
        .bookmarks
        .iter()
        .filter(|bookmark| {
            let known = bookmark.folder_id == parent;
            // One whose folder is gone lies on the toolbar, as in the profile itself.
            known
                || (parent == BOOKMARKS_TOOLBAR
                    && bookmark.folder_id != BOOKMARKS_MENU
                    && bookmark.folder_id != OTHER_BOOKMARKS
                    && !record.folders.iter().any(|folder| folder.id == bookmark.folder_id))
        })
        .map(|bookmark| ImportedBookmarkNode::Bookmark {
            title: bookmark.title.clone(),
            url: bookmark.url.clone(),
            created_at_unix: bookmark.created_at_unix,
        });
    folders.chain(bookmarks).collect()
}
