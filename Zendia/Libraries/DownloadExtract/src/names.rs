// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Turning a name stored in an archive into a path inside the destination folder, or refusing it.

use crate::ExtractError;
use std::path::PathBuf;

/// The longest name accepted for one archive entry, in bytes.
pub const MAX_NAME_BYTES: usize = 4096;
/// The deepest folder nesting accepted.
pub const MAX_DEPTH: usize = 64;
/// The longest single file or folder name, in bytes (the limit of common file systems).
pub const MAX_COMPONENT_BYTES: usize = 255;

fn is_windows_reserved_device_name(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or(component).trim();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// A relative path for an entry named `name`, with `/` or `\` as separators. Refuses absolute names, drive letters,
/// NTFS Alternate Data Stream colons (`:`), Windows reserved device names, trailing dots/spaces, `..`, NUL and names
/// that are too long or too deep. `.` and empty parts are dropped. Control characters become `_`.
/// Returns an empty path for names that are only separators or dots (the archive's root).
pub fn safe_relative(name: &str) -> Result<PathBuf, ExtractError> {
    let unsafe_name = |why: &str| ExtractError::UnsafeEntry {
        name: name.chars().take(200).collect(),
        reason: why.to_string(),
    };
    if name.len() > MAX_NAME_BYTES {
        return Err(unsafe_name("the name is too long"));
    }
    if name.contains('\0') {
        return Err(unsafe_name("the name holds a NUL character"));
    }
    let unified = name.replace('\\', "/");
    if unified.starts_with('/') {
        return Err(unsafe_name("the name is an absolute path"));
    }
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        return Err(unsafe_name("the name starts with a drive letter"));
    }
    let mut out = PathBuf::new();
    let mut depth = 0;
    for part in unified.split('/') {
        match part {
            "" | "." => continue,
            ".." => return Err(unsafe_name("the name leads out of the folder")),
            _ => {}
        }
        if part.len() > MAX_COMPONENT_BYTES {
            return Err(unsafe_name("a part of the name is too long"));
        }
        if part.contains(':') {
            return Err(unsafe_name("the name contains a drive or stream colon"));
        }
        depth += 1;
        if depth > MAX_DEPTH {
            return Err(unsafe_name("the folders are nested too deeply"));
        }
        let cleaned: String = part.chars().map(|c| if c.is_control() { '_' } else { c }).collect();
        if cleaned.ends_with('.') || cleaned.ends_with(' ') {
            return Err(unsafe_name("a part of the name ends with a dot or space"));
        }
        if is_windows_reserved_device_name(&cleaned) {
            return Err(unsafe_name("the name is a reserved device name"));
        }
        out.push(cleaned);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_names_pass_and_hostile_ones_are_refused() {
        assert_eq!(safe_relative("a/b/c.txt").unwrap(), PathBuf::from("a/b/c.txt"));
        assert_eq!(safe_relative("./a//b\\c.txt").unwrap(), PathBuf::from("a/b/c.txt"));
        assert_eq!(safe_relative("dir/").unwrap(), PathBuf::from("dir"));
        assert_eq!(safe_relative("tab\there").unwrap(), PathBuf::from("tab_here"));
        for bad in [
            "../evil",
            "a/../../evil",
            "/etc/passwd",
            "\\\\server\\x",
            "C:\\Windows\\x",
            "c:x",
            "a\0b",
            "payload.exe:Zone.Identifier",
            "sub/stream:hidden",
            "CON",
            "nul.txt",
            "sub/com1.tar.gz",
            "trailing.",
            "trailing ",
        ] {
            assert!(safe_relative(bad).is_err(), "{bad:?} should be refused");
        }
        assert!(safe_relative(&"a/".repeat(70)).is_err());
        assert!(safe_relative(&"x".repeat(300)).is_err());
    }
}
