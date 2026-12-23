/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Changes to bookmarks that no command makes: a bookmark for a page without a tab, a folder moved to another one, and
//! the id of what was made. Extensions (`chrome.bookmarks`) use them.

use super::StubBackend;
use crate::commands::{CommandError, CommandResult};
use crate::model::{Bookmark, BookmarkFolder, BookmarkId};

impl StubBackend {
    /// Adds a bookmark to `folder_id`, in front of `before` when that is in the folder, else at its end.
    pub fn add_bookmark(
        &self,
        folder_id: u64,
        before: Option<BookmarkId>,
        title: String,
        url: &str,
    ) -> Result<BookmarkId, CommandError> {
        let url = url.trim().to_string();
        if url.is_empty() {
            return Err(invalid("a bookmark needs an address"));
        }
        let id = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let folder = state.model.bookmark_folders.iter().find(|f| f.id == folder_id);
            let folder_title = folder.map(|f| f.title.clone()).ok_or_else(|| no_folder(folder_id))?;
            let id = BookmarkId(state.model.bookmarks.iter().map(|b| b.id.0).max().unwrap_or(0) + 1);
            let created_at_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let at = before
                .and_then(|before| {
                    let bookmarks = &state.model.bookmarks;
                    bookmarks
                        .iter()
                        .position(|b| b.id == before && b.folder_id == folder_id)
                })
                .unwrap_or(state.model.bookmarks.len());
            state.model.bookmarks.insert(
                at,
                Bookmark {
                    id,
                    url: url.clone(),
                    title,
                    favicon: None,
                    folder: Some(folder_title),
                    created_at_unix,
                    folder_id,
                    spaces: Vec::new(),
                },
            );
            state.sync_ids.mark_bookmark_changed(id);
            id
        };
        self.publish_bookmarks(&[url], false);
        Ok(id)
    }

    /// Adds a folder under `parent`, in front of its folder `before`, else as its last one.
    pub fn add_bookmark_folder(&self, parent: u64, before: Option<u64>, title: String) -> Result<u64, CommandError> {
        let id = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let folders = &mut state.model.bookmark_folders;
            if !folders.iter().any(|f| f.id == parent) {
                return Err(no_folder(parent));
            }
            let id = folders.iter().map(|f| f.id).max().unwrap_or(3).max(3) + 1;
            let at = folder_place(folders, parent, before);
            folders.insert(
                at,
                BookmarkFolder {
                    id,
                    title,
                    parent: Some(parent),
                },
            );
            state.sync_ids.mark_bookmark_folder_changed(id);
            Self::save_sync_ids_locked(&state);
            id
        };
        self.publish_bookmarks(&[], true);
        Ok(id)
    }

    /// Moves a folder with all that is in it under `parent`, in front of its folder `before`, else as its last one.
    pub fn move_bookmark_folder(&self, folder_id: u64, parent: u64, before: Option<u64>) -> CommandResult {
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            let folders = &mut state.model.bookmark_folders;
            let at = folders.iter().position(|f| f.id == folder_id);
            let at = at.ok_or_else(|| no_folder(folder_id))?;
            if folders[at].parent.is_none() {
                return Err(invalid("the root folders can't be moved"));
            }
            // Up from the new parent to its root: the folder itself must not be on the way.
            let mut above = Some(parent);
            for _ in 0..=folders.len() {
                let Some(id) = above else { break };
                if id == folder_id {
                    return Err(invalid("a folder can't go into itself"));
                }
                above = folders.iter().find(|f| f.id == id).ok_or_else(|| no_folder(id))?.parent;
            }
            if before == Some(folder_id) {
                return Ok(());
            }
            let mut folder = folders.remove(at);
            folder.parent = Some(parent);
            let at = folder_place(folders, parent, before);
            folders.insert(at, folder);
            state.sync_ids.mark_bookmark_folder_changed(folder_id);
            Self::save_sync_ids_locked(&state);
        }
        self.publish_bookmarks(&[], true);
        Ok(())
    }
}

/// Where in the list of folders a folder goes to be in front of `before` under `parent`, or its last one.
fn folder_place(folders: &[BookmarkFolder], parent: u64, before: Option<u64>) -> usize {
    before
        .and_then(|before| folders.iter().position(|f| f.id == before && f.parent == Some(parent)))
        .unwrap_or(folders.len())
}

fn invalid(message: &str) -> CommandError {
    CommandError::Failed(message.to_string())
}

fn no_folder(id: u64) -> CommandError {
    invalid(&format!("there is no bookmark folder {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::commands::Command;
    use crate::model::BOOKMARKS_TOOLBAR;

    fn core() -> StubBackend {
        let core = StubBackend::new();
        core.apply_bookmark_store(None, None);
        core
    }

    fn titles(core: &StubBackend, folder: u64) -> Vec<String> {
        let model = core.model();
        let in_folder = model.bookmarks.iter().filter(|b| b.folder_id == folder);
        in_folder.map(|b| b.title.clone()).collect()
    }

    fn folders(core: &StubBackend, parent: u64) -> Vec<u64> {
        let model = core.model();
        let under = model.bookmark_folders.iter().filter(|f| f.parent == Some(parent));
        under.map(|f| f.id).collect()
    }

    #[test]
    fn a_bookmark_needs_no_tab_and_goes_where_it_is_told() {
        let core = core();
        let bar = BOOKMARKS_TOOLBAR;
        let a = core.add_bookmark(bar, None, "A".into(), "https://a.test/").unwrap();
        let b = core
            .add_bookmark(bar, Some(a), "B".into(), " https://b.test/ ")
            .unwrap();
        assert_ne!(a, b);
        assert_eq!(titles(&core, bar), ["B", "A"]);
        assert!(core.model().is_url_bookmarked("https://b.test/"));
        assert!(core.add_bookmark(99, None, "C".into(), "https://c.test/").is_err());
        assert!(core.add_bookmark(bar, None, "C".into(), " ").is_err());
        assert_eq!(core.model().bookmarks.len(), 2);
    }

    #[test]
    fn a_folder_moves_with_what_is_in_it_but_never_into_itself() {
        let core = core();
        let bar = BOOKMARKS_TOOLBAR;
        let first = core.add_bookmark_folder(bar, None, "First".into()).unwrap();
        let second = core.add_bookmark_folder(bar, Some(first), "Second".into()).unwrap();
        assert_eq!(folders(&core, bar), [second, first]);
        let inner = core.add_bookmark_folder(first, None, "Inner".into()).unwrap();
        core.add_bookmark(inner, None, "Page".into(), "https://a.test/")
            .unwrap();

        core.move_bookmark_folder(first, second, None).unwrap();
        assert_eq!(folders(&core, bar), [second]);
        assert_eq!(folders(&core, second), [first]);
        assert_eq!(titles(&core, inner), ["Page"]);

        for (folder, parent) in [(second, inner), (second, second), (bar, second), (first, 99), (99, bar)] {
            assert!(
                core.move_bookmark_folder(folder, parent, None).is_err(),
                "{folder} into {parent}"
            );
        }
        assert_eq!(folders(&core, second), [first]);
    }

    #[test]
    fn a_folder_removed_for_an_extension_shows_no_toast_and_can_come_back() {
        let core = core();
        let folder = core
            .add_bookmark_folder(BOOKMARKS_TOOLBAR, None, "Folder".into())
            .unwrap();
        core.add_bookmark(folder, None, "Page".into(), "https://a.test/")
            .unwrap();
        core.remove_bookmark_folder(folder, false).unwrap();
        assert!(core.model().toasts.is_empty());
        assert!(core.model().bookmarks.is_empty());
        core.invoke(Command::BookmarkRestore).unwrap();
        assert_eq!(titles(&core, folder), ["Page"]);
    }
}
