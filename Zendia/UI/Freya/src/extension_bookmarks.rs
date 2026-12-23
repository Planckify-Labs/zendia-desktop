/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The user's bookmarks as extensions see them (`chrome.bookmarks`): one tree with one kind of id, and the
//! `host.bookmarks.*` calls that change it.
//!
//! Zendia numbers folders and bookmarks apart and shows a folder's folders above its bookmarks. In the tree a node's id
//! tells which of the two it is: the roots are `1` (toolbar), `2` (other bookmarks) and `3` (menu), as in Chrome, where
//! extensions rely on the first two; after them bookmarks have the even numbers and folders the odd ones.

use serde_json::{Value, json};
use std::collections::HashMap;
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{Command, CommandError};
use zendia_browser_core::model::{
    BOOKMARKS_MENU, BOOKMARKS_TOOLBAR, Bookmark, BookmarkFolder, BookmarkId, OTHER_BOOKMARKS,
};
use zendia_browser_core::stub::StubBackend;

/// The roots, in the order extensions see them.
const ROOTS: [(u64, &str); 3] = [(BOOKMARKS_TOOLBAR, "1"), (OTHER_BOOKMARKS, "2"), (BOOKMARKS_MENU, "3")];
/// Where a bookmark goes that an extension gives no folder, as in Chrome.
const DEFAULT_PARENT: u64 = OTHER_BOOKMARKS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Folder(u64),
    Bookmark(BookmarkId),
}

fn folder_node_id(id: u64) -> String {
    match ROOTS.iter().find(|(root, _)| *root == id) {
        Some((_, node_id)) => (*node_id).to_string(),
        None => (id * 2 + 11).to_string(),
    }
}

fn bookmark_node_id(id: BookmarkId) -> String {
    (id.0 * 2 + 10).to_string()
}

fn parse_node_id(text: &str) -> Option<Node> {
    if let Some((root, _)) = ROOTS.iter().find(|(_, node_id)| *node_id == text) {
        return Some(Node::Folder(*root));
    }
    let number: u64 = text.parse().ok()?;
    if number % 2 == 0 {
        number.checked_sub(10).map(|n| Node::Bookmark(BookmarkId(n / 2)))
    } else {
        number.checked_sub(11).map(|n| Node::Folder(n / 2))
    }
}

/// The tree for cgx-webext's `bookmarksState`.
pub fn bookmarks_state(core: &StubBackend) -> Value {
    let model = core.model();
    tree(&model.bookmark_folders, &model.bookmarks)
}

fn tree(folders: &[BookmarkFolder], bookmarks: &[Bookmark]) -> Value {
    let mut folders_in: HashMap<Option<u64>, Vec<&BookmarkFolder>> = HashMap::new();
    for folder in folders {
        folders_in.entry(folder.parent).or_default().push(folder);
    }
    let mut bookmarks_in: HashMap<u64, Vec<&Bookmark>> = HashMap::new();
    for bookmark in bookmarks {
        bookmarks_in.entry(bookmark.folder_id).or_default().push(bookmark);
    }
    // Each folder's children are taken out of the map, so a cycle in a damaged store ends.
    fn node(
        folder: &BookmarkFolder,
        folders_in: &mut HashMap<Option<u64>, Vec<&BookmarkFolder>>,
        bookmarks_in: &HashMap<u64, Vec<&Bookmark>>,
    ) -> Value {
        let inner = folders_in.remove(&Some(folder.id)).unwrap_or_default();
        let mut children: Vec<Value> = inner.into_iter().map(|f| node(f, folders_in, bookmarks_in)).collect();
        children.extend(bookmarks_in.get(&folder.id).into_iter().flatten().map(|b| {
            json!({
                "id": bookmark_node_id(b.id),
                "title": b.title,
                "url": b.url,
                "dateAdded": b.created_at_unix.saturating_mul(1000),
            })
        }));
        json!({ "id": folder_node_id(folder.id), "title": folder.title, "children": children })
    }
    let roots: Vec<Value> = ROOTS
        .iter()
        .filter_map(|(id, _)| folders.iter().find(|f| f.id == *id))
        .map(|root| node(root, &mut folders_in, &bookmarks_in))
        .collect();
    json!({
        "defaultParentId": folder_node_id(DEFAULT_PARENT),
        "root": { "id": "0", "title": "", "children": roots },
    })
}

/// Runs a `host.bookmarks.*` call. The answers are those of the primitives table in cgx-webext's `browser_api.rs`.
pub fn host_call(core: &StubBackend, function: &str, args: &Value) -> Result<Value, String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str);
    let node = || {
        let id = text("id").unwrap_or("");
        parse_node_id(id).ok_or_else(|| format!("there is no bookmark {id}"))
    };
    let failed = |error: CommandError| error.to_string();
    match function {
        "host.bookmarks.create" => {
            let parent = parent_of(args)?;
            let title = text("title").unwrap_or("").to_string();
            let place = Place::new(core, parent, args, None);
            let made = match text("url") {
                Some(url) => Node::Bookmark(core.add_bookmark(parent, place.bookmark, title, url).map_err(failed)?),
                None => Node::Folder(core.add_bookmark_folder(parent, place.folder, title).map_err(failed)?),
            };
            let id = match made {
                Node::Folder(id) => folder_node_id(id),
                Node::Bookmark(id) => bookmark_node_id(id),
            };
            let mut reply = json!({ "id": id, "index": index_of(core, made) });
            if let Node::Bookmark(id) = made
                && let Some(bookmark) = core.model().bookmarks.iter().find(|b| b.id == id)
            {
                reply["dateAdded"] = json!(bookmark.created_at_unix.saturating_mul(1000));
            }
            Ok(reply)
        }
        "host.bookmarks.update" => {
            match node()? {
                Node::Folder(folder_id) => {
                    if let Some(title) = text("title") {
                        let title = title.to_string();
                        core.invoke(Command::BookmarkFolderRename { folder_id, title })
                            .map_err(failed)?;
                    }
                }
                Node::Bookmark(bookmark_id) => {
                    let current = core.model().bookmarks.iter().find(|b| b.id == bookmark_id).cloned();
                    let current = current.ok_or("the bookmark is gone")?;
                    core.invoke(Command::BookmarkUpdate {
                        bookmark_id,
                        title: text("title").map_or(current.title, str::to_string),
                        folder_id: current.folder_id,
                        spaces: current.spaces,
                        url: text("url").map(str::to_string),
                    })
                    .map_err(failed)?;
                }
            }
            Ok(Value::Null)
        }
        "host.bookmarks.move" => {
            let moved = node()?;
            let parent = parent_of(args)?;
            let place = Place::new(core, parent, args, Some(moved));
            match moved {
                Node::Folder(id) => core.move_bookmark_folder(id, parent, place.folder),
                Node::Bookmark(bookmark_id) => core.invoke(Command::BookmarkMove {
                    bookmark_id,
                    folder_id: parent,
                    before: place.bookmark,
                }),
            }
            .map_err(failed)?;
            Ok(json!({ "index": index_of(core, moved) }))
        }
        "host.bookmarks.remove" => {
            match node()? {
                Node::Folder(id) => {
                    let recursive = args.get("recursive").and_then(Value::as_bool).unwrap_or(false);
                    if !recursive && children_of(core, id).next().is_some() {
                        return Err("Can't remove a non-empty folder (use removeTree).".to_string());
                    }
                    core.remove_bookmark_folder(id, false)
                }
                Node::Bookmark(bookmark_id) => core.invoke(Command::BookmarkRemove {
                    bookmark_id,
                    undoable: false,
                }),
            }
            .map_err(failed)?;
            Ok(Value::Null)
        }
        _ => Err(format!("Unsupported host call `{function}`")),
    }
}

fn parent_of(args: &Value) -> Result<u64, String> {
    let id = args.get("parentId").and_then(Value::as_str).unwrap_or("");
    match parse_node_id(id) {
        Some(Node::Folder(folder)) => Ok(folder),
        _ => Err(format!("there is no bookmark folder {id}")),
    }
}

/// A folder's children in the order extensions see them.
fn children_of(core: &StubBackend, folder: u64) -> impl Iterator<Item = Node> + use<> {
    let model = core.model();
    let folders = model.bookmark_folders.iter().filter(|f| f.parent == Some(folder));
    let bookmarks = model.bookmarks.iter().filter(|b| b.folder_id == folder);
    let children: Vec<Node> = folders
        .map(|f| Node::Folder(f.id))
        .chain(bookmarks.map(|b| Node::Bookmark(b.id)))
        .collect();
    children.into_iter()
}

/// What a node put at `index` goes in front of: a folder in front of a folder, a bookmark in front of a bookmark. An
/// index among the others puts it as near to them as it can be.
struct Place {
    folder: Option<u64>,
    bookmark: Option<BookmarkId>,
}

impl Place {
    fn new(core: &StubBackend, parent: u64, args: &Value, moved: Option<Node>) -> Self {
        let index = args
            .get("index")
            .and_then(Value::as_u64)
            .map_or(usize::MAX, |i| i as usize);
        let after = children_of(core, parent)
            .filter(|node| Some(*node) != moved)
            .skip(index);
        let mut place = Self {
            folder: None,
            bookmark: None,
        };
        for node in after {
            match node {
                Node::Folder(id) if place.folder.is_none() => place.folder = Some(id),
                Node::Bookmark(id) if place.bookmark.is_none() => place.bookmark = Some(id),
                _ => {}
            }
        }
        place
    }
}

fn index_of(core: &StubBackend, node: Node) -> Option<usize> {
    let parent = {
        let model = core.model();
        match node {
            Node::Folder(id) => model.bookmark_folders.iter().find(|f| f.id == id)?.parent?,
            Node::Bookmark(id) => model.bookmarks.iter().find(|b| b.id == id)?.folder_id,
        }
    };
    children_of(core, parent).position(|child| child == node)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core() -> StubBackend {
        let core = StubBackend::new();
        core.apply_bookmark_store(None, None);
        core
    }

    #[test]
    fn ids_tell_folders_from_bookmarks() {
        for id in [1, 2, 3, 4, 5, 900] {
            assert_eq!(parse_node_id(&folder_node_id(id)), Some(Node::Folder(id)));
            let bookmark = BookmarkId(id);
            assert_eq!(
                parse_node_id(&bookmark_node_id(bookmark)),
                Some(Node::Bookmark(bookmark))
            );
        }
        assert_eq!(folder_node_id(OTHER_BOOKMARKS), "2", "Chrome's \"Other bookmarks\"");
        for text in ["", "0", "4", "7", "9", "x", "toolbar_____"] {
            assert_eq!(parse_node_id(text), None, "{text}");
        }
    }

    #[test]
    fn an_extension_changes_the_users_bookmarks() {
        let core = core();
        let call = |function: &str, args: Value| host_call(&core, &format!("host.bookmarks.{function}"), &args);
        let page = |title: &str, index: u64| json!({ "parentId": "1", "index": index, "title": title, "url": format!("https://{title}.test/") });
        let titles = |state: &Value| -> Vec<String> {
            let children = state["root"]["children"][0]["children"].as_array().unwrap();
            children
                .iter()
                .map(|c| c["title"].as_str().unwrap().to_string())
                .collect()
        };
        let a = call("create", page("a", 0)).unwrap();
        assert_eq!(a["index"], 0);
        assert!(a["dateAdded"].as_u64().unwrap() > 1_000_000_000_000, "milliseconds");
        call("create", page("b", 0)).unwrap();
        // Folders are above bookmarks, whatever the index.
        let folder = call("create", json!({ "parentId": "1", "index": 2, "title": "folder" })).unwrap();
        assert_eq!(folder["index"], 0);
        let c = call("create", page("c", 0)).unwrap();
        assert_eq!(c["index"], 1);
        assert_eq!(titles(&bookmarks_state(&core)), ["folder", "c", "b", "a"]);

        assert_eq!(
            call("move", json!({ "id": a["id"], "parentId": "1", "index": 2 })).unwrap()["index"],
            2
        );
        assert_eq!(titles(&bookmarks_state(&core)), ["folder", "c", "a", "b"]);
        call("update", json!({ "id": a["id"], "title": "renamed" })).unwrap();
        call("update", json!({ "id": folder["id"], "title": "box" })).unwrap();
        assert_eq!(titles(&bookmarks_state(&core)), ["box", "c", "renamed", "b"]);
        assert!(core.model().is_url_bookmarked("https://a.test/"), "the address stays");

        call("move", json!({ "id": a["id"], "parentId": folder["id"], "index": 0 })).unwrap();
        assert!(call("remove", json!({ "id": folder["id"], "recursive": false })).is_err());
        call("remove", json!({ "id": folder["id"], "recursive": true })).unwrap();
        assert_eq!(titles(&bookmarks_state(&core)), ["c", "b"]);

        for (function, args) in [
            (
                "create",
                json!({ "parentId": "99", "index": 0, "title": "x", "url": "https://x.test/" }),
            ),
            ("update", json!({ "id": a["id"], "title": "gone" })),
            ("move", json!({ "id": "1", "parentId": "2", "index": 0 })),
            ("remove", json!({ "id": "1", "recursive": true })),
        ] {
            assert!(call(function, args).is_err(), "{function}");
        }
    }
}
