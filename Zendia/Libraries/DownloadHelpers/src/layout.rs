// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Where installed helpers live: `<profile>/helpers/<name>/<version>/`, with a `current` file naming the version in
//! use and `previous` the one before, so that an update can be rolled back.

use std::fs;
use std::path::{Path, PathBuf};

/// The helpers folder of a profile.
#[derive(Clone, Debug)]
pub struct HelpersDir {
    pub root: PathBuf,
}

impl HelpersDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The folder a version installs into.
    pub fn version_dir(&self, name: &str, version: &str) -> PathBuf {
        self.root.join(name).join(sanitize(version))
    }

    fn read_pointer(&self, name: &str, which: &str) -> Option<String> {
        let v = fs::read_to_string(self.root.join(name).join(which)).ok()?;
        let v = v.trim().to_string();
        (!v.is_empty() && self.version_dir(name, &v).is_dir()).then_some(v)
    }

    /// The version in use.
    pub fn current(&self, name: &str) -> Option<String> {
        self.read_pointer(name, "current")
    }

    /// The version used before the current one.
    pub fn previous(&self, name: &str) -> Option<String> {
        self.read_pointer(name, "previous")
    }

    /// The path of `program` in the version in use.
    pub fn program(&self, name: &str, program: &str) -> Option<PathBuf> {
        let v = self.current(name)?;
        let p = self.version_dir(name, &v).join(exe(program));
        p.is_file().then_some(p)
    }

    /// Makes `version` the one in use (after its self-test), keeping the old one as `previous`.
    pub fn switch(&self, name: &str, version: &str) -> std::io::Result<()> {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir)?;
        if let Some(old) = self.current(name).filter(|o| o != version) {
            write_atomic(&dir.join("previous"), &old)?;
        }
        write_atomic(&dir.join("current"), version)
    }

    /// Goes back to the previous version; returns it.
    pub fn roll_back(&self, name: &str) -> std::io::Result<Option<String>> {
        let Some(prev) = self.previous(name) else {
            return Ok(None);
        };
        let dir = self.root.join(name);
        if let Some(cur) = self.current(name) {
            write_atomic(&dir.join("previous"), &cur)?;
        }
        write_atomic(&dir.join("current"), &prev)?;
        Ok(Some(prev))
    }

    /// Removes versions other than the current and previous ones.
    pub fn prune(&self, name: &str) -> std::io::Result<Vec<String>> {
        let keep = [self.current(name), self.previous(name)];
        let mut removed = Vec::new();
        let Ok(entries) = fs::read_dir(self.root.join(name)) else {
            return Ok(removed);
        };
        for e in entries.flatten() {
            let v = e.file_name().to_string_lossy().into_owned();
            if e.path().is_dir() && !keep.iter().flatten().any(|k| sanitize(k) == v) {
                fs::remove_dir_all(e.path())?;
                removed.push(v);
            }
        }
        Ok(removed)
    }
}

/// A program's file name on this system.
pub fn exe(program: &str) -> String {
    if cfg!(windows) {
        format!("{program}.exe")
    } else {
        program.to_string()
    }
}

fn sanitize(version: &str) -> String {
    version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || ".-_+".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_keeps_the_previous_version_for_a_roll_back() {
        let root = std::env::temp_dir().join(format!("zendia-helpers-layout-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let h = HelpersDir::new(&root);
        for v in ["2026.01.01", "2026.02.01", "2026.03.01"] {
            fs::create_dir_all(h.version_dir("yt-dlp", v)).unwrap();
            fs::write(h.version_dir("yt-dlp", v).join(exe("yt-dlp")), v).unwrap();
        }
        h.switch("yt-dlp", "2026.01.01").unwrap();
        h.switch("yt-dlp", "2026.02.01").unwrap();
        assert_eq!(h.current("yt-dlp").as_deref(), Some("2026.02.01"));
        assert_eq!(h.previous("yt-dlp").as_deref(), Some("2026.01.01"));
        assert!(h.program("yt-dlp", "yt-dlp").unwrap().ends_with("2026.02.01/yt-dlp"));
        assert_eq!(h.roll_back("yt-dlp").unwrap().as_deref(), Some("2026.01.01"));
        assert_eq!(h.current("yt-dlp").as_deref(), Some("2026.01.01"));
        assert_eq!(h.prune("yt-dlp").unwrap(), vec!["2026.03.01".to_string()]);
        let _ = fs::remove_dir_all(&root);
    }
}
