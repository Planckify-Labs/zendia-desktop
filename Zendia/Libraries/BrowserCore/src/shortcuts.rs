/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Keyboard shortcuts the user changed, for the standard keymap (`Base/res/keyboard/standard.toml`). The old Zendia
//! used Firefox's `about:keyboard` (CustomKeys) with Zen's shortcuts added: change, clear or restore one shortcut,
//! restore all, and a warning when the key is already used. Overrides are keyed by the binding id
//! ([`zendia_keymap::CommandInvocation::binding_id`]) and saved to `<profile>/shortcuts.json`. Vim keymaps are not
//! edited here.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use zendia_keymap::{KeySequence, Profile};

/// Binding id → key notations (`<C-S-w>`). An empty list means the shortcut was cleared.
pub type ShortcutOverrides = BTreeMap<String, Vec<String>>;

/// One shortcut row for the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutEntry {
    pub id: String,
    pub title: String,
    pub category: &'static str,
    /// The keys in effect (on this platform).
    pub keys: Vec<String>,
    pub default_keys: Vec<String>,
    pub changed: bool,
}

/// Where the overrides are saved (`<profile>/shortcuts.json`).
pub fn shortcuts_profile_path() -> Option<PathBuf> {
    crate::profiles::active_profile_file("shortcuts.json")
}

pub fn load_shortcut_overrides_from(path: &Path) -> ShortcutOverrides {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save_shortcut_overrides_to(path: &Path, overrides: &ShortcutOverrides) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(overrides).map_err(std::io::Error::other)?;
    std::fs::write(path, text)
}

/// `<D-…>` keys are the macOS Command key; elsewhere only the others apply.
fn applies_here(notation: &str) -> bool {
    cfg!(target_os = "macos") || !notation.contains("D-")
}

fn category_for(command: &str) -> &'static str {
    match command.split('.').next().unwrap_or_default() {
        "tab" | "tabs" | "pinned" | "folder" | "essentials" => "Tabs",
        "window" | "app" | "settings" | "help" => "Windows",
        "navigation" | "address_bar" | "url" | "location" | "history" | "privacy" => "Navigation",
        "page" | "find" | "zoom" | "media" | "pip" | "fullscreen" | "reader" => "Page",
        "space" | "spaces" | "workspace" => "Spaces",
        "split" | "glance" => "Split View and Glance",
        "devtools" | "task_manager" => "Developer",
        "library" | "downloads" | "bookmarks" | "passwords" => "Library",
        _ => "Other",
    }
}

/// The standard keymap's key table with the user's overrides: borrows the process-wide cached table when no
/// overrides are active, avoiding TOML parsing and trie allocation on menus and startup.
pub fn standard_key_table_shared(overrides: &ShortcutOverrides) -> Cow<'static, zendia_keymap::KeyTable> {
    if overrides.is_empty() {
        return Cow::Borrowed(zendia_keymap::KeyTable::standard_shared());
    }
    Cow::Owned(zendia_keymap::KeyTable::from_profile(
        &Profile::standard_shared().clone().with_key_overrides(overrides),
    ))
}

/// The standard keymap's key table with the user's overrides: what Ctrl-keys do, and what menus show as hints.
pub fn standard_key_table(overrides: &ShortcutOverrides) -> zendia_keymap::KeyTable {
    standard_key_table_shared(overrides).into_owned()
}

/// The standard bindings grouped by id, with the user's overrides applied (in standard.toml order).
pub fn shortcut_entries(overrides: &ShortcutOverrides) -> Vec<ShortcutEntry> {
    let standard = Profile::standard_shared();
    let mut order: Vec<String> = Vec::new();
    let mut entries: BTreeMap<String, ShortcutEntry> = BTreeMap::new();
    for binding in &standard.bindings {
        let id = binding.invocation.binding_id();
        let notation = binding.keys.to_string();
        let entry = entries.entry(id.clone()).or_insert_with(|| {
            order.push(id.clone());
            ShortcutEntry {
                id: id.clone(),
                title: binding
                    .description
                    .clone()
                    .unwrap_or_else(|| binding.invocation.command.clone()),
                category: category_for(&binding.invocation.command),
                keys: Vec::new(),
                default_keys: Vec::new(),
                changed: false,
            }
        });
        if applies_here(&notation) && !entry.default_keys.contains(&notation) {
            entry.default_keys.push(notation);
        }
    }
    order
        .into_iter()
        .filter_map(|id| entries.remove(&id))
        .map(|mut entry| {
            match overrides.get(&entry.id) {
                Some(keys) => {
                    entry.keys = keys.iter().filter(|k| applies_here(k)).cloned().collect();
                    entry.changed = entry.keys != entry.default_keys;
                }
                None => entry.keys = entry.default_keys.clone(),
            }
            entry
        })
        .collect()
}

/// The default keys of binding `id` (all platforms).
pub fn default_keys(id: &str) -> Vec<String> {
    Profile::standard()
        .bindings
        .iter()
        .filter(|b| b.invocation.binding_id() == id)
        .map(|b| b.keys.to_string())
        .collect()
}

/// The other shortcuts that `key` already runs (Firefox's "This key is already used by …").
pub fn conflicts(overrides: &ShortcutOverrides, id: &str, key: &str) -> Vec<ShortcutEntry> {
    let Ok(sequence) = KeySequence::parse(key) else {
        return Vec::new();
    };
    let profile = Profile::standard().with_key_overrides(overrides);
    let ids = profile.binding_ids_using(&sequence, id);
    shortcut_entries(overrides)
        .into_iter()
        .filter(|entry| ids.contains(&entry.id))
        .collect()
}

/// What a key pressed while recording a new shortcut gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CapturedKey {
    /// A usable shortcut, as key notation (`<C-S-x>`).
    Valid(String),
    /// Firefox's "Invalid": a printable key without Ctrl/Alt/Super, Backspace, Enter alone, F10 alone or with Ctrl.
    Invalid,
    /// Escape alone stops recording (a bare Escape shortcut would take Escape away from every page).
    Cancel,
}

/// Firefox's `CustomKeysParent` rules for a recorded key.
pub fn capture_key(stroke: zendia_keymap::KeyStroke) -> CapturedKey {
    use zendia_keymap::{KeyCode, KeyModifiers};
    let mods = stroke.modifiers;
    let none = mods == KeyModifiers::NONE;
    let only_shift = mods == KeyModifiers::SHIFT;
    let only_ctrl = mods == KeyModifiers::CTRL;
    let invalid = match stroke.key {
        KeyCode::Escape if none => return CapturedKey::Cancel,
        KeyCode::Char(_) | KeyCode::Space => none || only_shift,
        KeyCode::Backspace => true,
        KeyCode::Enter => none,
        KeyCode::F(10) if !cfg!(target_os = "macos") => none || only_ctrl,
        KeyCode::Leader => true,
        _ => false,
    };
    if invalid {
        return CapturedKey::Invalid;
    }
    match KeySequence::from_strokes(vec![stroke]) {
        Ok(sequence) => CapturedKey::Valid(sequence.to_string()),
        Err(_) => CapturedKey::Invalid,
    }
}

/// A key notation as people read it (`Ctrl+Shift+W`).
pub fn display_key(notation: &str) -> String {
    KeySequence::parse(notation)
        .map(|sequence| sequence.display_human())
        .unwrap_or_else(|_| notation.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_keys_follow_firefox_rules() {
        use zendia_keymap::{KeyCode, KeyModifiers, KeyStroke};
        let key = |mods, code| capture_key(KeyStroke::new(mods, code));
        assert_eq!(key(KeyModifiers::NONE, KeyCode::Char('a')), CapturedKey::Invalid);
        assert_eq!(key(KeyModifiers::SHIFT, KeyCode::Char('A')), CapturedKey::Invalid);
        assert!(matches!(
            key(KeyModifiers::CTRL, KeyCode::Char('a')),
            CapturedKey::Valid(_)
        ));
        assert_eq!(key(KeyModifiers::CTRL, KeyCode::Backspace), CapturedKey::Invalid);
        assert_eq!(key(KeyModifiers::NONE, KeyCode::Enter), CapturedKey::Invalid);
        assert!(matches!(key(KeyModifiers::NONE, KeyCode::F(5)), CapturedKey::Valid(_)));
        assert_eq!(key(KeyModifiers::NONE, KeyCode::Escape), CapturedKey::Cancel);
        if !cfg!(target_os = "macos") {
            assert_eq!(key(KeyModifiers::CTRL, KeyCode::F(10)), CapturedKey::Invalid);
        }
        let CapturedKey::Valid(notation) = key(KeyModifiers::CTRL | KeyModifiers::SHIFT, KeyCode::Char('x')) else {
            panic!("Ctrl+Shift+X is a shortcut");
        };
        assert!(!display_key(&notation).is_empty());
    }

    #[test]
    fn entries_group_keys_and_mark_changes() {
        let entries = shortcut_entries(&ShortcutOverrides::new());
        let close = entries
            .iter()
            .find(|e| e.id == "window.close")
            .expect("window.close is bound");
        assert!(!close.changed);
        assert_eq!(close.keys, close.default_keys);
        assert!(close.keys.iter().all(|k| applies_here(k)));

        let mut overrides = ShortcutOverrides::new();
        overrides.insert("window.close".to_string(), vec!["<C-A-q>".to_string()]);
        let entries = shortcut_entries(&overrides);
        let close = entries.iter().find(|e| e.id == "window.close").unwrap();
        assert!(close.changed);
        assert_eq!(close.keys, vec!["<C-A-q>".to_string()]);
    }

    #[test]
    fn conflicts_name_the_other_shortcut() {
        let found = conflicts(&ShortcutOverrides::new(), "window.close", "<C-t>");
        assert!(!found.is_empty());
        assert!(found.iter().all(|e| e.id != "window.close"));
        assert!(conflicts(&ShortcutOverrides::new(), "window.close", "<C-A-S-F9>").is_empty());
    }

    #[test]
    fn overrides_round_trip_through_the_file() {
        let dir = std::env::temp_dir().join(format!("zendia-shortcuts-{}", std::process::id()));
        let path = dir.join("shortcuts.json");
        let mut overrides = ShortcutOverrides::new();
        overrides.insert("window.close".to_string(), Vec::new());
        save_shortcut_overrides_to(&path, &overrides).unwrap();
        assert_eq!(load_shortcut_overrides_from(&path), overrides);
        let _ = std::fs::remove_dir_all(dir);
    }
}
