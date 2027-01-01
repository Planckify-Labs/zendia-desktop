/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Profile session persistence and `<leader>qs` (`session.restore`) snapshot rotation (`NAV-02`).

use crate::model::{BrowserModel, Space, SpaceId, TabKind};
use std::path::{Path, PathBuf};

/// One persisted workspace entry in a session snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSpaceRecord {
    pub name: String,
    pub icon: String,
}

/// One persisted tab entry in a session snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionTabRecord {
    pub url: String,
    pub title: String,
    pub custom_title: Option<String>,
    pub space_index: Option<usize>,
    pub kind: TabKind,
}

/// Persisted snapshot of open spaces and tabs from a browser run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionSnapshot {
    pub spaces: Vec<SessionSpaceRecord>,
    pub active_space_index: usize,
    pub tabs: Vec<SessionTabRecord>,
    pub active_tab_index: Option<usize>,
}

/// Returns `(current_session_path, last_session_path)` inside the active profile directory.
pub fn session_profile_paths() -> Option<(PathBuf, PathBuf)> {
    let dir = crate::profiles::active_profile_dir()?;
    Some((dir.join("session.conf"), dir.join("last-session.conf")))
}

fn escape_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_field(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Captures a [`SessionSnapshot`] from `model`, without private windows: their tabs and spaces are never saved.
pub fn snapshot_from_model(model: &BrowserModel) -> SessionSnapshot {
    let is_private_space = |id: SpaceId| {
        model
            .space_owners
            .get(&id)
            .and_then(|owner| model.window(*owner))
            .is_some_and(|window| window.is_private)
    };
    let saved_spaces: Vec<&Space> = model.spaces.iter().filter(|s| !is_private_space(s.id)).collect();
    // NB: The records name a space by its place among the saved ones, not among all of them.
    let saved_space_index = |id: SpaceId| saved_spaces.iter().position(|s| s.id == id);
    let spaces: Vec<SessionSpaceRecord> = saved_spaces
        .iter()
        .map(|s| SessionSpaceRecord {
            name: s.name.clone(),
            icon: s.icon.clone(),
        })
        .collect();
    let active_space_index = model.active_space.and_then(saved_space_index).unwrap_or(0);

    let mut tabs = Vec::new();
    let mut active_tab_index = None;
    for tab in &model.tabs {
        if model.private_tabs.contains(&tab.id) || model.is_glance_tab(tab.id) || tab.kind == TabKind::Background {
            continue;
        }
        if tab.url.is_empty() || tab.url == "about:blank" || tab.url == "about:newtab" {
            continue;
        }
        if model.active_tab == Some(tab.id) {
            active_tab_index = Some(tabs.len());
        }
        let space_index = tab.space_id.and_then(saved_space_index);
        tabs.push(SessionTabRecord {
            url: tab.url.clone(),
            title: tab.title.clone(),
            custom_title: tab.custom_title.clone(),
            space_index,
            kind: tab.kind,
        });
    }

    SessionSnapshot {
        spaces,
        active_space_index,
        tabs,
        active_tab_index,
    }
}

/// Writes `snapshot` to `path`.
pub fn save_session_to(path: &Path, snapshot: &SessionSnapshot) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut out = String::new();
    out.push_str("version=1\n");
    out.push_str(&format!("active_space={}\n", snapshot.active_space_index));
    if let Some(active_tab) = snapshot.active_tab_index {
        out.push_str(&format!("active_tab={active_tab}\n"));
    }
    for space in &snapshot.spaces {
        out.push_str(&format!(
            "space\t{}\t{}\n",
            escape_field(&space.name),
            escape_field(&space.icon)
        ));
    }
    for tab in &snapshot.tabs {
        let kind_str = match tab.kind {
            TabKind::Normal => "normal",
            TabKind::Pinned => "pinned",
            TabKind::Essential => "essential",
            TabKind::Background => "background",
        };
        let space_str = tab.space_index.map(|i| i.to_string()).unwrap_or_default();
        let custom_str = tab.custom_title.as_deref().map(escape_field).unwrap_or_default();
        out.push_str(&format!(
            "tab\t{kind_str}\t{space_str}\t{}\t{}\t{custom_str}\n",
            escape_field(&tab.url),
            escape_field(&tab.title),
        ));
    }
    std::fs::write(path, out)
}

/// Loads a [`SessionSnapshot`] from `path`.
pub fn load_session_from(path: &Path) -> Option<SessionSnapshot> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut snapshot = SessionSnapshot::default();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("active_space=") {
            if let Ok(idx) = rest.trim().parse::<usize>() {
                snapshot.active_space_index = idx;
            }
        } else if let Some(rest) = line.strip_prefix("active_tab=") {
            if let Ok(idx) = rest.trim().parse::<usize>() {
                snapshot.active_tab_index = Some(idx);
            }
        } else if let Some(rest) = line.strip_prefix("space\t") {
            let parts: Vec<&str> = rest.splitn(2, '\t').collect();
            if parts.len() == 2 {
                snapshot.spaces.push(SessionSpaceRecord {
                    name: unescape_field(parts[0]),
                    icon: unescape_field(parts[1]),
                });
            }
        } else if let Some(rest) = line.strip_prefix("tab\t") {
            let parts: Vec<&str> = rest.splitn(5, '\t').collect();
            if parts.len() == 5 {
                let kind = match parts[0] {
                    "pinned" => TabKind::Pinned,
                    "essential" => TabKind::Essential,
                    "background" => TabKind::Background,
                    _ => TabKind::Normal,
                };
                let space_index = if parts[1].is_empty() {
                    None
                } else {
                    parts[1].parse::<usize>().ok()
                };
                let url = unescape_field(parts[2]);
                if url.is_empty() {
                    continue;
                }
                let title = unescape_field(parts[3]);
                let custom_raw = unescape_field(parts[4]);
                let custom_title = (!custom_raw.is_empty()).then_some(custom_raw);
                snapshot.tabs.push(SessionTabRecord {
                    url,
                    title,
                    custom_title,
                    space_index,
                    kind,
                });
            }
        }
    }
    Some(snapshot)
}

/// Rotates `session.conf` -> `last-session.conf` at startup and returns the previous session snapshot if non-empty.
pub fn rotate_session_on_startup() -> Option<SessionSnapshot> {
    let (current_path, last_path) = session_profile_paths()?;
    if let Some(prev) = load_session_from(&current_path).filter(|s| !s.tabs.is_empty()) {
        let _ = save_session_to(&last_path, &prev);
        return Some(prev);
    }
    load_session_from(&last_path).filter(|s| !s.tabs.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::model::{TabId, WindowId};
    use crate::stub::StubBackend;
    use crate::windows::WindowKind;

    #[test]
    fn private_windows_are_left_out_of_the_snapshot() {
        let core = StubBackend::new();
        let before = snapshot_from_model(&core.model());
        assert!(!before.tabs.is_empty() && !before.spaces.is_empty());

        let open = |kind, url: &str| -> (WindowId, TabId) {
            let window = core.open_window(kind, Some(url.to_string()), None).unwrap();
            (window, core.model().window(window).unwrap().active_tab.unwrap())
        };
        let (private_window, private_tab) = open(WindowKind::Private, "https://secret.example/");
        assert!(core.model().private_tabs.contains(&private_tab));
        // The private window is in front, and nothing of it may show, not even that it was.
        let snapshot = snapshot_from_model(&core.model());
        assert_eq!(snapshot.tabs, before.tabs);
        assert_eq!(snapshot.spaces, before.spaces);
        assert_eq!(snapshot.active_tab_index, None);
        assert!(snapshot.active_space_index < snapshot.spaces.len());

        // The space of a window opened later comes after the private one, and its tab must still find it.
        let (blank_window, blank_tab) = open(WindowKind::Blank, "https://example.org/blank");
        let model = core.model();
        assert_ne!(private_window, blank_window);
        let blank_space = model.tab(blank_tab).unwrap().space_id.unwrap();
        let name = &model.spaces.iter().find(|s| s.id == blank_space).unwrap().name;
        let snapshot = snapshot_from_model(&model);
        assert_eq!(snapshot.tabs.len(), before.tabs.len() + 1);
        let saved = snapshot
            .tabs
            .iter()
            .find(|t| t.url == "https://example.org/blank")
            .unwrap();
        assert_eq!(&snapshot.spaces[saved.space_index.unwrap()].name, name);
        assert_eq!(Some(snapshot.active_space_index), saved.space_index);
        assert!(!snapshot.tabs.iter().any(|t| t.url.contains("secret.example")));
    }
}
