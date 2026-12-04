// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! File names from torrents made safe to create on this system: no path separators, no `.` or `..`, no control
//! characters, no names Windows reserves, and no more than 255 bytes, so a torrent can never write outside its folder.

use std::path::{Component, Path, PathBuf};

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// One path component, made safe.
pub fn safe_component(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | '\0' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() || out == "." || out == ".." {
        out = "_".to_string();
    }
    let stem = out.split('.').next().unwrap_or_default().to_ascii_uppercase();
    if RESERVED.contains(&stem.as_str()) {
        out.insert(0, '_');
    }
    if out.len() > 255 {
        let mut cut = 255;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    out
}

/// A relative path from a torrent (or a rename), each component made safe. `None` when nothing is left.
pub fn safe_relative_path(path: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        out.push(safe_component(part));
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Whether `path` is a plain relative path that stays inside its folder.
pub fn stays_inside(path: &Path) -> bool {
    path.components().all(|c| matches!(c, Component::Normal(_)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostile_names_are_defused() {
        assert_eq!(safe_component(".."), "_");
        assert_eq!(safe_component("a/b"), "a_b");
        assert_eq!(safe_component("evil\u{7}name. "), "evil_name");
        assert_eq!(safe_component("con.txt"), "_con.txt");
        assert_eq!(safe_component(&"é".repeat(200)).len(), 254);
        assert_eq!(
            safe_relative_path("../../etc/passwd").unwrap(),
            PathBuf::from("_/_/etc/passwd")
        );
        assert_eq!(safe_relative_path("/abs//x").unwrap(), PathBuf::from("abs/x"));
        assert!(safe_relative_path("./.").is_none());
        assert!(stays_inside(&safe_relative_path("../x").unwrap()));
        assert!(!stays_inside(Path::new("../x")));
    }
}
