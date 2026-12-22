// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What the library's bookmark manager shows: the folder tree with counts, the bookmarks of a folder or of a search,
//! sorted and filtered by space, and the menus of a bookmark and of a folder. The view only draws these.

use crate::history::{extract_host, format_display_url};
use crate::menus::ResolvedMenuItem;
use crate::model::{BOOKMARKS_MENU, BOOKMARKS_TOOLBAR, Bookmark, BookmarkFolder, OTHER_BOOKMARKS, SpaceId};

/// How the manager orders a folder's bookmarks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BookmarkSort {
    /// The order they were put in (and dragged into).
    #[default]
    Manual,
    Name,
    Newest,
    Site,
}

impl BookmarkSort {
    pub const ALL: [BookmarkSort; 4] = [
        BookmarkSort::Manual,
        BookmarkSort::Name,
        BookmarkSort::Newest,
        BookmarkSort::Site,
    ];

    pub fn id(self) -> &'static str {
        match self {
            BookmarkSort::Manual => "manual",
            BookmarkSort::Name => "name",
            BookmarkSort::Newest => "newest",
            BookmarkSort::Site => "site",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BookmarkSort::Manual => "Your order",
            BookmarkSort::Name => "Name",
            BookmarkSort::Newest => "Newest",
            BookmarkSort::Site => "Site",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|sort| sort.id() == id)
    }
}

/// One line of the folder tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkFolderRow {
    pub id: u64,
    pub title: String,
    /// 0 for the roots.
    pub depth: usize,
    /// Bookmarks directly in it.
    pub count: usize,
    /// One of the three roots, which can't be renamed or removed.
    pub is_root: bool,
}

/// The icon of a folder, as the bookmark panel shows it.
pub fn folder_icon(id: u64) -> &'static str {
    match id {
        BOOKMARKS_TOOLBAR => "bookmarks-toolbar",
        BOOKMARKS_MENU => "bookmarks-menu",
        _ => "folder",
    }
}

/// The folder tree, depth first: each root, then the folders under it, each after its parent.
pub fn folder_rows(folders: &[BookmarkFolder], bookmarks: &[Bookmark]) -> Vec<BookmarkFolderRow> {
    fn walk(
        folders: &[BookmarkFolder],
        bookmarks: &[Bookmark],
        parent: Option<u64>,
        depth: usize,
        out: &mut Vec<BookmarkFolderRow>,
    ) {
        for folder in folders.iter().filter(|f| f.parent == parent) {
            // A cycle in a damaged store must not recurse forever.
            if out.iter().any(|row| row.id == folder.id) {
                continue;
            }
            out.push(BookmarkFolderRow {
                id: folder.id,
                title: folder.title.clone(),
                depth,
                count: bookmarks.iter().filter(|b| b.folder_id == folder.id).count(),
                is_root: folder.parent.is_none(),
            });
            walk(folders, bookmarks, Some(folder.id), depth + 1, out);
        }
    }
    let mut out = Vec::new();
    walk(folders, bookmarks, None, 0, &mut out);
    out
}

/// Whether a bookmark shows in `space` (`None` is every space): one with no spaces of its own belongs to all.
pub fn in_space(bookmark: &Bookmark, space: Option<SpaceId>) -> bool {
    match space {
        None => true,
        Some(space) => bookmark.spaces.is_empty() || bookmark.spaces.contains(&space),
    }
}

/// The bookmarks the manager lists: those of `folder`, or, while `query` has words, those of every folder whose name
/// or address holds all of them; only those of `space` when given; in `sort`'s order.
pub fn bookmarks_in_view(
    bookmarks: &[Bookmark],
    folder: u64,
    query: &str,
    sort: BookmarkSort,
    space: Option<SpaceId>,
) -> Vec<Bookmark> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut listed: Vec<Bookmark> = bookmarks
        .iter()
        .filter(|b| in_space(b, space))
        .filter(|b| {
            if words.is_empty() {
                b.folder_id == folder
            } else {
                let haystack = format!("{} {}", b.title, b.url).to_lowercase();
                words.iter().all(|word| haystack.contains(word.as_str()))
            }
        })
        .cloned()
        .collect();
    match sort {
        BookmarkSort::Manual => {}
        BookmarkSort::Name => listed.sort_by_key(|b| display_title(b).to_lowercase()),
        BookmarkSort::Newest => listed.sort_by_key(|b| std::cmp::Reverse(b.created_at_unix)),
        BookmarkSort::Site => listed.sort_by_key(|b| {
            (
                extract_host(&b.url)
                    .unwrap_or_default()
                    .trim_start_matches("www.")
                    .to_string(),
                display_title(b).to_lowercase(),
            )
        }),
    }
    listed
}

/// A bookmark's name, or its address when it has none.
pub fn display_title(bookmark: &Bookmark) -> String {
    if bookmark.title.trim().is_empty() {
        format_display_url(&bookmark.url)
    } else {
        bookmark.title.clone()
    }
}

/// The menu of a bookmark in the manager.
pub fn build_bookmark_context_menu(bookmark: &Bookmark) -> Vec<ResolvedMenuItem> {
    let id = bookmark.id.0.to_string();
    vec![
        ResolvedMenuItem::action("library.bookmark.open_new_tab", "Open in New Tab", "bookmark.open")
            .with_arg("bookmark_id", id.clone())
            .with_arg("new_tab", "true")
            .with_icon("new-tab"),
        ResolvedMenuItem::action(
            "library.bookmark.open_background",
            "Open in Background Tab",
            "bookmark.open",
        )
        .with_arg("bookmark_id", id.clone())
        .with_arg("new_tab", "true")
        .with_arg("in_background", "true")
        .with_icon("background-tab"),
        ResolvedMenuItem::action("library.bookmark.open_here", "Open in This Tab", "bookmark.open")
            .with_arg("bookmark_id", id.clone())
            .with_arg("new_tab", "false")
            .with_icon("go"),
        ResolvedMenuItem::separator("library.bookmark.sep.1"),
        ResolvedMenuItem::action("library.bookmark.copy", "Copy Link", "page.copy_link")
            .with_arg("url", bookmark.url.clone())
            .with_icon("link"),
        ResolvedMenuItem::separator("library.bookmark.sep.2"),
        ResolvedMenuItem::action("library.bookmark.remove", "Remove Bookmark", "bookmark.remove")
            .with_arg("bookmark_id", id)
            .with_arg("undoable", "true")
            .with_icon("delete"),
    ]
}

/// The menu of a folder in the manager's tree.
pub fn build_bookmark_folder_context_menu(folder: &BookmarkFolderRow) -> Vec<ResolvedMenuItem> {
    let mut items = vec![
        ResolvedMenuItem::action(
            "library.bookmark_folder.new",
            "New Folder Inside",
            "bookmark.folder.create",
        )
        .with_arg("parent", folder.id.to_string())
        .with_arg("title", "New Folder")
        .with_icon("new-folder"),
    ];
    if !folder.is_root {
        items.push(ResolvedMenuItem::separator("library.bookmark_folder.sep"));
        items.push(
            ResolvedMenuItem::action(
                "library.bookmark_folder.remove",
                "Remove Folder",
                "bookmark.folder.remove",
            )
            .with_arg("folder_id", folder.id.to_string())
            .with_icon("delete"),
        );
    }
    items
}

/// The folder a bookmark lands in when the manager has none chosen, and where new folders go by default.
pub const DEFAULT_FOLDER: u64 = OTHER_BOOKMARKS;

/// Bookmarks and folders for previews (the gallery): a few of everything, nested folders and an empty one included.
pub fn sample_bookmarks(now_unix: u64) -> (Vec<BookmarkFolder>, Vec<Bookmark>) {
    let mut folders = crate::model::root_bookmark_folders();
    for (id, title, parent) in [
        (4, "Zendia", BOOKMARKS_TOOLBAR),
        (5, "Engine", 4),
        (6, "Reading list", OTHER_BOOKMARKS),
        (7, "Recipes", OTHER_BOOKMARKS),
    ] {
        folders.push(BookmarkFolder {
            id,
            title: title.to_string(),
            parent: Some(parent),
        });
    }
    let folder_title = |id: u64| folders.iter().find(|f| f.id == id).map(|f| f.title.clone());
    let entries = [
        (1, "Wikipedia", "https://wikipedia.org/", BOOKMARKS_TOOLBAR),
        (2, "Freya Book", "https://book.freyaui.dev/", BOOKMARKS_TOOLBAR),
        (3, "Ladybird", "https://ladybird.org/", BOOKMARKS_TOOLBAR),
        (
            4,
            "The Rust Programming Language",
            "https://doc.rust-lang.org/book/",
            BOOKMARKS_TOOLBAR,
        ),
        (5, "Release notes", "https://zendia.local/releases", BOOKMARKS_TOOLBAR),
        (6, "Design system", "https://zendia.local/design", 4),
        (7, "Architecture", "https://zendia.local/architecture", 4),
        (8, "LibWeb docs", "https://ladybird.org/docs/libweb", 5),
        (9, "An essay on calm software", "https://essays.example/calm", 6),
        (10, "Weekly digest", "https://news.example/digest", 6),
        (11, "Changelog", "https://zendia.local/changelog", BOOKMARKS_MENU),
    ];
    let bookmarks = entries
        .into_iter()
        .map(|(id, title, url, folder_id)| Bookmark {
            id: crate::model::BookmarkId(id),
            url: url.to_string(),
            title: title.to_string(),
            favicon: None,
            folder: folder_title(folder_id),
            created_at_unix: now_unix.saturating_sub(3_600 * (12 - id)),
            folder_id,
            spaces: Vec::new(),
        })
        .collect();
    (folders, bookmarks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BookmarkId, root_bookmark_folders};

    fn bookmark(id: u64, title: &str, url: &str, folder: u64, created: u64, spaces: Vec<u64>) -> Bookmark {
        Bookmark {
            id: BookmarkId(id),
            url: url.to_string(),
            title: title.to_string(),
            favicon: None,
            folder: None,
            created_at_unix: created,
            folder_id: folder,
            spaces: spaces.into_iter().map(SpaceId).collect(),
        }
    }

    #[test]
    fn the_tree_lists_children_under_their_parent_with_counts() {
        let mut folders = root_bookmark_folders();
        folders.push(BookmarkFolder {
            id: 4,
            title: "Work".to_string(),
            parent: Some(BOOKMARKS_TOOLBAR),
        });
        folders.push(BookmarkFolder {
            id: 5,
            title: "Docs".to_string(),
            parent: Some(4),
        });
        let bookmarks = vec![
            bookmark(1, "A", "https://a.test/", 4, 1, vec![]),
            bookmark(2, "B", "https://b.test/", 4, 2, vec![]),
            bookmark(3, "C", "https://c.test/", OTHER_BOOKMARKS, 3, vec![]),
        ];
        let rows = folder_rows(&folders, &bookmarks);
        let order: Vec<(u64, usize, usize)> = rows.iter().map(|r| (r.id, r.depth, r.count)).collect();
        assert_eq!(
            order,
            vec![
                (BOOKMARKS_TOOLBAR, 0, 0),
                (4, 1, 2),
                (5, 2, 0),
                (BOOKMARKS_MENU, 0, 0),
                (OTHER_BOOKMARKS, 0, 1)
            ]
        );
        assert!(rows[0].is_root && !rows[1].is_root);
        assert_eq!(build_bookmark_folder_context_menu(&rows[0]).len(), 1);
        assert_eq!(build_bookmark_folder_context_menu(&rows[1]).len(), 3);
    }

    #[test]
    fn search_spans_folders_and_sorting_and_spaces_apply() {
        let bookmarks = vec![
            bookmark(
                1,
                "Zebra docs",
                "https://www.zoo.test/zebra",
                BOOKMARKS_TOOLBAR,
                30,
                vec![],
            ),
            bookmark(
                2,
                "apple pie",
                "https://recipes.test/apple",
                BOOKMARKS_TOOLBAR,
                10,
                vec![2],
            ),
            bookmark(3, "Mango", "https://alpha.test/mango", OTHER_BOOKMARKS, 20, vec![1]),
        ];
        let ids = |list: Vec<Bookmark>| list.into_iter().map(|b| b.id.0).collect::<Vec<_>>();
        assert_eq!(
            ids(bookmarks_in_view(
                &bookmarks,
                BOOKMARKS_TOOLBAR,
                "",
                BookmarkSort::Manual,
                None
            )),
            vec![1, 2]
        );
        assert_eq!(
            ids(bookmarks_in_view(
                &bookmarks,
                BOOKMARKS_TOOLBAR,
                "",
                BookmarkSort::Name,
                None
            )),
            vec![2, 1]
        );
        assert_eq!(
            ids(bookmarks_in_view(
                &bookmarks,
                BOOKMARKS_TOOLBAR,
                "",
                BookmarkSort::Newest,
                None
            )),
            vec![1, 2]
        );
        // A search looks through every folder, all words must match, name or address.
        assert_eq!(
            ids(bookmarks_in_view(
                &bookmarks,
                BOOKMARKS_TOOLBAR,
                "test ma",
                BookmarkSort::Manual,
                None
            )),
            vec![3]
        );
        assert_eq!(
            ids(bookmarks_in_view(
                &bookmarks,
                BOOKMARKS_TOOLBAR,
                "TEST",
                BookmarkSort::Site,
                None
            )),
            vec![3, 2, 1]
        );
        // A bookmark without spaces shows in every space.
        assert_eq!(
            ids(bookmarks_in_view(
                &bookmarks,
                BOOKMARKS_TOOLBAR,
                "",
                BookmarkSort::Manual,
                Some(SpaceId(1))
            )),
            vec![1]
        );
        assert_eq!(BookmarkSort::from_id("site"), Some(BookmarkSort::Site));
        let menu = build_bookmark_context_menu(&bookmarks[0]);
        assert!(menu.iter().any(|item| item.command == "bookmark.remove"));
    }
}
