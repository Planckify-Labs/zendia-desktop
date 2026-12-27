/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Ardia's spaces, pinned tabs and folders, from the session it keeps beside its Chromium data. Its bookmarks, history
//! and passwords are Chromium's own files, read like any other Chromium browser's.
//!
//! The session is one JSON document (`session.json`), or the same document split into the rows of `session.db`. An
//! Ardia space is a "profile" there, and several of them can share one Chromium profile (`dataId`).

use super::browsers::{MAX_TREE_DEPTH, discover_chromium_profiles, imported_theme, normalize_importable_url};
use super::sqlite::SqliteDb;
use super::{ImportedSidebarItem, ImportedSpacePlan, ImportedSpaceTheme};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

const SESSION_TABLES: [&str; 4] = ["profiles", "windows", "tabs", "groups"];

/// Where the session of the Ardia that uses `user_data_dir` may be.
fn session_paths(user_data_dir: &Path) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    if let Some(parent) = user_data_dir.parent() {
        // The app's own folder holds the Chromium one, except on Linux, where a newer Ardia keeps Chromium's data in
        // `~/.config/ardia` and its own in `$XDG_DATA_HOME/ardia-gpui` (or `~/.local/share/ardia-gpui`, in Flatpak `data`).
        folders.push(parent.to_path_buf());
        if let Some(xdg_data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            folders.push(PathBuf::from(xdg_data).join("ardia-gpui"));
        }
        if let Some(home) = parent.parent() {
            folders.push(home.join(".local/share/ardia-gpui"));
            folders.push(home.join("data/ardia-gpui"));
        }
    }
    let mut paths = Vec::new();
    for folder in folders {
        paths.push(folder.join("session.db"));
        paths.push(folder.join("session.json"));
    }
    paths.push(user_data_dir.join("Default/Ardia/linux-session.json"));
    paths
}

/// The session document of the Ardia that uses `user_data_dir`: the first one that can be read.
pub fn read_ardia_session(user_data_dir: &Path) -> Option<Value> {
    session_paths(user_data_dir).iter().find_map(|path| {
        let document = if path.extension().is_some_and(|extension| extension == "db") {
            session_from_database(path)?
        } else {
            serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?
        };
        document.get("profiles").is_some().then_some(document)
    })
}

fn session_from_database(path: &Path) -> Option<Value> {
    if !path.is_file() {
        return None;
    }
    let database = SqliteDb::open_snapshot(path).ok()?;
    let mut document = Map::new();
    for table in SESSION_TABLES {
        let rows = match database.query(&format!("SELECT body FROM {table} ORDER BY position")) {
            Ok(rows) => rows,
            Err(_) if table != "profiles" => Vec::new(),
            Err(_) => return None,
        };
        let bodies = rows
            .iter()
            .filter_map(|row| serde_json::from_str(row.first()?.as_str()?).ok())
            .collect();
        document.insert(table.to_string(), Value::Array(bodies));
    }
    if let Ok(meta_rows) = database.query("SELECT key, body FROM meta") {
        for row in meta_rows {
            if let [key, body] = row.as_slice()
                && let Some(key) = key.as_str()
                && let Some(body) = body.as_str().and_then(|body| serde_json::from_str(body).ok())
            {
                document.insert(key.to_string(), body);
            }
        }
    }
    Some(Value::Object(document))
}

/// The rows of a table of the session, which is a list or, from older versions, an object by id; in the order that
/// `order` names, when the session has one.
fn rows<'a>(session: &'a Value, table: &str, order: &str) -> Vec<&'a Value> {
    let mut rows: Vec<&Value> = match session.get(table) {
        Some(Value::Array(rows)) => rows.iter().collect(),
        Some(Value::Object(rows)) => rows.values().collect(),
        _ => Vec::new(),
    };
    if let Some(order) = session.get(order).and_then(Value::as_array) {
        let place: HashMap<&str, usize> = order
            .iter()
            .enumerate()
            .filter_map(|(place, id)| Some((id.as_str()?, place)))
            .collect();
        rows.sort_by_key(|row| place.get(text(row, "id")).copied().unwrap_or(usize::MAX));
    }
    rows
}

fn text<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or_default()
}

fn ids<'a>(row: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    row.get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// The Chromium profile folder that a space keeps its data in.
fn chromium_folder(space: &Value) -> String {
    let id = Some(text(space, "dataId"))
        .filter(|id| !id.is_empty())
        .unwrap_or(text(space, "id"));
    if id.is_empty() || id == "default" || id == "Default" {
        "Default".to_string()
    } else if id.starts_with("Profile ") {
        id.to_string()
    } else {
        format!("Profile {id}")
    }
}

fn space_name(space: &Value, index: usize) -> String {
    match text(space, "name").trim() {
        "" => format!("Space {}", index + 1),
        name => name.to_string(),
    }
}

/// An emoji, or nothing: Ardia's other icons are names of its own symbols.
fn space_icon(space: &Value) -> Option<String> {
    let icon = text(space, "icon").trim();
    (!icon.is_empty() && !icon.chars().any(|c| c.is_ascii_graphic())).then(|| icon.to_string())
}

fn preset_color(name: &str) -> Option<[u8; 3]> {
    if let Some(hex) = name.strip_prefix('#')
        && hex.len() == 6
        && let Ok(rgb) = u32::from_str_radix(hex, 16)
    {
        return Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
    }
    Some(match name {
        "plum" => [0xc0, 0x7a, 0x98],
        "blue" => [0x46, 0x91, 0xc3],
        "purple" => [0x78, 0x73, 0xaf],
        "pink" => [0xd3, 0x7b, 0x8b],
        "red" => [0xc1, 0x57, 0x5c],
        "orange" => [0xd8, 0x72, 0x49],
        "yellow" => [0xe3, 0xac, 0x38],
        "green" => [0x3e, 0xb4, 0x89],
        "neutral" => [0x8e, 0x8e, 0x93],
        _ => return None,
    })
}

fn space_theme(space: &Value) -> Option<ImportedSpaceTheme> {
    let theme = space.get("theme").filter(|theme| theme.is_object());
    let channel = |color: &Value, name: &str| Some((color.get(name)?.as_f64()?.clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut colors: Vec<[u8; 3]> = Vec::new();
    let stops = theme.and_then(|theme| theme.get("stops")).and_then(Value::as_array);
    for color in stops.into_iter().flatten().filter_map(|stop| stop.get("color")) {
        if let (Some(r), Some(g), Some(b)) = (channel(color, "r"), channel(color, "g"), channel(color, "b"))
            && !colors.contains(&[r, g, b])
            && colors.len() < 3
        {
            colors.push([r, g, b]);
        }
    }
    if colors.is_empty() {
        colors.push(preset_color(text(space, "color"))?);
    }
    let number = |key: &str| theme.and_then(|theme| theme.get(key)).and_then(Value::as_f64);
    Some(imported_theme(colors, number("intensity"), number("grain")))
}

struct Session<'a> {
    tabs: HashMap<&'a str, &'a Value>,
    groups: Vec<&'a Value>,
    windows: Vec<&'a Value>,
}

impl<'a> Session<'a> {
    fn new(session: &'a Value) -> Self {
        Self {
            tabs: rows(session, "tabs", "")
                .into_iter()
                .map(|tab| (text(tab, "id"), tab))
                .collect(),
            groups: rows(session, "groups", ""),
            windows: rows(session, "windows", "windowOrder"),
        }
    }

    /// The address a tab is pinned at, and the name it shows.
    fn page(&self, tab: &Value) -> Option<(String, String)> {
        let address = [text(tab, "pinnedUrl"), text(tab, "url")]
            .into_iter()
            .find_map(normalize_importable_url)?;
        let title = [text(tab, "customTitle"), text(tab, "title")]
            .into_iter()
            .find(|title| !title.trim().is_empty())
            .unwrap_or_default();
        Some((title.trim().to_string(), address))
    }

    fn pinned_as(&self, tab: &'a Value) -> &'a str {
        tab.get("pin").map_or("", |pin| text(pin, "as"))
    }

    /// The outermost folder of a tab, when it is a pinned one.
    fn pinned_folder_of(&self, tab: &str) -> Option<&'a Value> {
        let mut folder = *self
            .groups
            .iter()
            .find(|group| ids(group, "tabIds").any(|id| id == tab))?;
        for _ in 0..MAX_TREE_DEPTH {
            let parent = text(folder, "parentId");
            match self.groups.iter().find(|group| text(group, "id") == parent) {
                Some(outer) if !parent.is_empty() => folder = outer,
                _ => break,
            }
        }
        (folder.get("pinned").and_then(Value::as_bool) == Some(true)).then_some(folder)
    }

    fn folder(&self, folder: &'a Value, depth: usize, visited: &mut HashSet<&'a str>) -> Option<ImportedSidebarItem> {
        if depth > MAX_TREE_DEPTH {
            return None;
        }
        let id = text(folder, "id");
        if !id.is_empty() && !visited.insert(id) {
            return None;
        }
        let mut items: Vec<ImportedSidebarItem> = ids(folder, "tabIds")
            .filter_map(|id| self.page(self.tabs.get(id)?))
            .map(|(title, url)| ImportedSidebarItem::Tab { title, url })
            .collect();
        for inner in self
            .groups
            .iter()
            .filter(|group| !id.is_empty() && text(group, "parentId") == id)
        {
            items.extend(self.folder(inner, depth + 1, visited));
        }
        if !id.is_empty() {
            visited.remove(id);
        }
        (!items.is_empty()).then(|| ImportedSidebarItem::Folder {
            title: text(folder, "name").trim().to_string(),
            collapsed: folder.get("collapsed").and_then(Value::as_bool).unwrap_or(false),
            items,
        })
    }

    /// The pinned tabs and folders of a space, in the order its windows show them. Windows can share their pins, so
    /// what an earlier window already has is left out.
    fn pinned_items(&self, space: &str) -> Vec<ImportedSidebarItem> {
        let mut out: Vec<ImportedSidebarItem> = Vec::new();
        for window in &self.windows {
            let earlier = out.len();
            let mut folders: HashSet<&str> = HashSet::new();
            for id in ids(window, "tabIds") {
                let Some(tab) = self.tabs.get(id).copied().filter(|tab| text(tab, "profileId") == space) else {
                    continue;
                };
                let item = if let Some(folder) = self.pinned_folder_of(id) {
                    if !folders.insert(text(folder, "id")) {
                        continue;
                    }
                    let mut visited = HashSet::new();
                    self.folder(folder, 0, &mut visited)
                } else if self.pinned_as(tab) == "row" {
                    self.page(tab)
                        .map(|(title, url)| ImportedSidebarItem::Tab { title, url })
                } else {
                    None
                };
                if let Some(item) = item
                    && !out[..earlier].contains(&item)
                {
                    out.push(item);
                }
            }
        }
        out
    }

    fn tiles(&self, space: &str) -> Vec<(String, String)> {
        self.windows
            .iter()
            .flat_map(|window| ids(window, "tabIds"))
            .filter_map(|id| self.tabs.get(id).copied())
            .filter(|tab| text(tab, "profileId") == space && self.pinned_as(tab) == "tile")
            .filter_map(|tab| self.page(tab))
            .collect()
    }
}

/// The tiles (as essentials) and the spaces of a session, of those spaces that use the Chromium profile
/// `profile_folder`, or of all of them.
pub fn parse_ardia_session(
    document: &Value,
    profile_folder: Option<&str>,
) -> (Vec<(String, String)>, Vec<ImportedSpacePlan>) {
    let session = Session::new(document);
    let spaces = rows(document, "profiles", "profileOrder");
    let mut essentials: Vec<(String, String)> = Vec::new();
    let mut plans = Vec::new();
    for (index, space) in spaces.iter().enumerate() {
        let id = text(space, "id");
        if id.is_empty() || profile_folder.is_some_and(|folder| folder != chromium_folder(space)) {
            continue;
        }
        for (title, url) in session.tiles(id) {
            if !essentials.iter().any(|(_, known)| *known == url) {
                essentials.push((title, url));
            }
        }
        let items = session.pinned_items(id);
        // The one space that every Ardia starts with is not worth a space here while it holds nothing.
        if items.is_empty() && spaces.len() == 1 {
            continue;
        }
        plans.push(ImportedSpacePlan {
            name: space_name(space, index),
            icon: space_icon(space),
            theme: space_theme(space),
            items,
        });
    }
    (essentials, plans)
}

/// Chromium's profiles, named after the spaces that use them. Chromium itself may list only the one it started with.
pub fn discover_ardia_profiles(user_data_dir: &Path) -> Vec<(String, String, PathBuf)> {
    let session = read_ardia_session(user_data_dir);
    discover_ardia_profiles_with_session(user_data_dir, session.as_ref())
}

pub fn discover_ardia_profiles_with_session(
    user_data_dir: &Path,
    session: Option<&Value>,
) -> Vec<(String, String, PathBuf)> {
    let mut profiles = discover_chromium_profiles(user_data_dir);
    let mut others: Vec<(String, String, PathBuf)> = std::fs::read_dir(user_data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
        .filter(|(folder, path)| folder.starts_with("Profile ") && path.is_dir())
        .filter(|(folder, _)| !profiles.iter().any(|(known, _, _)| known == folder))
        .map(|(folder, path)| (folder.clone(), folder, path))
        .collect();
    others.sort();
    profiles.extend(others);
    if let Some(session) = session {
        let spaces = rows(session, "profiles", "profileOrder");
        for (folder, name, _) in &mut profiles {
            let names: Vec<&str> = spaces
                .iter()
                .filter(|space| chromium_folder(space) == *folder)
                .map(|space| text(space, "name").trim())
                .filter(|name| !name.is_empty())
                .collect();
            if !names.is_empty() {
                *name = names.join(", ");
            }
        }
    }
    profiles
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session() -> Value {
        json!({
            "version": 12,
            "profiles": {
                "default": {"id": "default", "name": "Personal", "color": "plum", "icon": "symbol:star.fill"},
                "p-work": {"id": "p-work", "name": "Work", "color": "#007AFF", "icon": "💼", "dataId": "p-work",
                    "theme": {"mode": "auto", "intensity": 1.0, "grain": 0.5, "stops": [
                        {"x": 0.2, "y": 0.1, "color": {"r": 1.0, "g": 0.5, "b": 0.0, "a": 1.0}},
                        {"x": 0.8, "y": 0.9, "color": {"r": 0.0, "g": 0.0, "b": 1.0, "a": 1.0}}
                    ]}},
                "p-play": {"id": "p-play", "name": "Play", "color": "green", "dataId": "default"}
            },
            "profileOrder": ["default", "p-play", "p-work"],
            "windows": [
                {"id": "w2", "tabIds": ["row-copy", "row-2"]},
                {"id": "w1", "tabIds": ["tile", "row", "in-folder", "in-inner", "open", "work-row", "private"]}
            ],
            "windowOrder": ["w1", "w2"],
            "tabs": [
                {"id": "tile", "profileId": "default", "url": "https://mail.example/inbox/7", "title": "Inbox",
                    "pin": {"as": "tile", "folder": {"id": "f", "name": "Mine"}}, "pinnedUrl": "https://mail.example/"},
                {"id": "row", "profileId": "default", "url": "https://a.example/", "title": "A", "customTitle": "Mine",
                    "pin": {"as": "row"}},
                {"id": "row-copy", "profileId": "default", "url": "https://a.example/", "title": "A",
                    "customTitle": "Mine", "pin": {"as": "row"}},
                {"id": "row-2", "profileId": "default", "url": "https://b.example/", "title": "B", "pin": {"as": "row"}},
                {"id": "in-folder", "profileId": "default", "url": "https://c.example/", "title": "C", "pin": null},
                {"id": "in-inner", "profileId": "default", "url": "https://d.example/", "title": "D"},
                {"id": "open", "profileId": "default", "url": "https://open.example/", "title": "Open"},
                {"id": "work-row", "profileId": "p-work", "url": "https://work.example/", "title": "W",
                    "pin": {"as": "row"}},
                {"id": "private", "profileId": "default", "url": "ardia://settings", "title": "S", "pin": {"as": "row"}}
            ],
            "groups": [
                {"id": "g1", "profileId": "default", "name": "Reading", "pinned": true, "collapsed": true,
                    "tabIds": ["in-folder"]},
                {"id": "g2", "profileId": "default", "name": "Later", "parentId": "g1", "tabIds": ["in-inner"]},
                {"id": "g3", "profileId": "default", "name": "Loose", "pinned": false, "tabIds": ["open"]}
            ]
        })
    }

    fn tab(title: &str, url: &str) -> ImportedSidebarItem {
        ImportedSidebarItem::Tab {
            title: title.to_string(),
            url: url.to_string(),
        }
    }

    #[test]
    fn a_session_gives_its_tiles_and_pins_in_the_order_they_are_shown() {
        let (essentials, spaces) = parse_ardia_session(&session(), Some("Default"));
        assert_eq!(essentials, [("Inbox".to_string(), "https://mail.example/".to_string())]);
        assert_eq!(
            spaces.iter().map(|space| space.name.as_str()).collect::<Vec<_>>(),
            ["Personal", "Play"],
            "both use Chromium's default profile"
        );
        assert_eq!(spaces[0].icon, None, "a symbol of Ardia's own");
        assert_eq!(spaces[0].theme.as_ref().unwrap().colors, [[0xc0, 0x7a, 0x98]]);
        assert_eq!(
            spaces[0].items,
            [
                tab("Mine", "https://a.example/"),
                ImportedSidebarItem::Folder {
                    title: "Reading".to_string(),
                    collapsed: true,
                    items: vec![
                        tab("C", "https://c.example/"),
                        ImportedSidebarItem::Folder {
                            title: "Later".to_string(),
                            collapsed: false,
                            items: vec![tab("D", "https://d.example/")],
                        },
                    ],
                },
                tab("B", "https://b.example/"),
            ]
        );

        let (essentials, spaces) = parse_ardia_session(&session(), Some("Profile p-work"));
        assert!(essentials.is_empty());
        assert_eq!(spaces.len(), 1);
        assert_eq!(spaces[0].icon.as_deref(), Some("💼"));
        let theme = spaces[0].theme.as_ref().unwrap();
        assert_eq!(theme.colors, [[255, 128, 0], [0, 0, 255]]);
        assert!((theme.opacity - 0.8).abs() < 0.001 && (theme.texture - 0.5).abs() < 0.001);
        assert_eq!(spaces[0].items, [tab("W", "https://work.example/")]);
    }

    #[test]
    fn folders_that_hold_each_other_come_to_an_end() {
        let mut document = session();
        document["groups"][0]["parentId"] = json!("g2");
        parse_ardia_session(&document, None);
    }

    #[test]
    fn a_new_ardia_has_nothing_to_bring() {
        let document = json!({"profiles": {"default": {"id": "default", "name": "Personal"}}, "tabs": []});
        assert_eq!(parse_ardia_session(&document, None), (Vec::new(), Vec::new()));
    }

    #[test]
    fn the_database_holds_the_same_session() {
        let root = std::env::temp_dir().join(format!("zendia-ardia-{}", crate::passwords::new_guid()));
        let chromium = root.join("ardia-gpui/Chromium");
        std::fs::create_dir_all(chromium.join("Default")).unwrap();
        std::fs::create_dir_all(chromium.join("Profile p-work")).unwrap();
        let document = session();
        let mut statements = vec!["CREATE TABLE meta (key TEXT PRIMARY KEY, body TEXT NOT NULL)".to_string()];
        let quoted = |value: &Value| value.to_string().replace('\'', "''");
        for table in SESSION_TABLES {
            statements.push(format!(
                "CREATE TABLE {table} (key TEXT PRIMARY KEY, position INTEGER, body TEXT NOT NULL)"
            ));
            for (position, row) in rows(&document, table, "").into_iter().enumerate() {
                statements.push(format!(
                    "INSERT INTO {table} VALUES ('{position}', {position}, '{}')",
                    quoted(row)
                ));
            }
        }
        for key in ["profileOrder", "windowOrder"] {
            statements.push(format!(
                "INSERT INTO meta VALUES ('{key}', '{}')",
                quoted(&document[key])
            ));
        }
        let statements: Vec<&str> = statements.iter().map(String::as_str).collect();
        SqliteDb::create_for_test(&root.join("ardia-gpui/session.db"), &statements).unwrap();
        // What the database was made from, and no longer kept up to date.
        std::fs::write(
            root.join("ardia-gpui/session.json"),
            r#"{"profiles":[{"id":"default","name":"Old"}]}"#,
        )
        .unwrap();

        let read = read_ardia_session(&chromium).unwrap();
        assert_eq!(parse_ardia_session(&read, None), parse_ardia_session(&document, None));
        let names: Vec<(String, String)> = discover_ardia_profiles(&chromium)
            .into_iter()
            .map(|(folder, name, _)| (folder, name))
            .collect();
        assert_eq!(
            names,
            [
                ("Default".to_string(), "Personal, Play".to_string()),
                ("Profile p-work".to_string(), "Work".to_string()),
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
