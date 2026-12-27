// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Writes an archive's files into a staging folder inside the destination, then moves them into place.
//!
//! Nothing is written outside the staging folder: names are checked by [`crate::names::safe_relative`], folders on
//! the way are created here and must be real folders, files are opened without following links, and the total
//! written is capped so that a small archive cannot fill the disk. A writer dropped before [`SafeWriter::finish`]
//! removes what it wrote.

use crate::ExtractError;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

static NEXT_STAGING: AtomicU64 = AtomicU64::new(1);

/// The staging writer for one extraction.
pub struct SafeWriter {
    dest: PathBuf,
    staging: PathBuf,
    written: u64,
    limit: u64,
    files: u64,
    max_files: u64,
    skipped_links: Vec<String>,
    done: bool,
}

/// Bytes copied at a time, and how often progress and cancellation are looked at.
const CHUNK: usize = 256 * 1024;

impl SafeWriter {
    /// Starts an extraction into `dest` (created if missing), writing at most `limit` bytes and `max_files` files.
    pub fn new(dest: &Path, limit: u64, max_files: u64) -> Result<Self, ExtractError> {
        fs::create_dir_all(dest).map_err(|e| ExtractError::io("create the destination folder", e))?;
        let n = NEXT_STAGING.fetch_add(1, Ordering::Relaxed);
        let staging = dest.join(format!(".zendia-extract-{}-{n}", std::process::id()));
        fs::create_dir(&staging).map_err(|e| ExtractError::io("create the staging folder", e))?;
        Ok(Self {
            dest: dest.to_path_buf(),
            staging,
            written: 0,
            limit,
            files: 0,
            max_files,
            skipped_links: Vec::new(),
            done: false,
        })
    }

    /// The staging folder, for tools that write into it themselves (7-Zip).
    pub fn staging(&self) -> &Path {
        &self.staging
    }

    /// Bytes written so far.
    pub fn written(&self) -> u64 {
        self.written
    }

    /// Maximum uncompressed bytes permitted for this extraction.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Maximum number of extracted files permitted for this extraction.
    pub fn max_files(&self) -> u64 {
        self.max_files
    }

    /// Entries that were links and were not written.
    pub fn skipped_links(&self) -> &[String] {
        &self.skipped_links
    }

    /// Notes an entry that is a link (symbolic or hard): links are never written, since one could point outside.
    pub fn skip_link(&mut self, name: &str) {
        self.skipped_links.push(name.to_string());
    }

    /// Creates the folders of `rel` inside staging, refusing anything on the way that is not a real folder.
    fn ensure_dirs(&self, rel: &Path) -> Result<PathBuf, ExtractError> {
        let mut at = self.staging.clone();
        for part in rel.components() {
            at.push(part);
            match fs::symlink_metadata(&at) {
                Ok(meta) if meta.is_dir() => {}
                Ok(_) => {
                    return Err(ExtractError::UnsafeEntry {
                        name: rel.display().to_string(),
                        reason: "a file in the archive is also used as a folder".into(),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&at).map_err(|e| ExtractError::io("create a folder", e))?;
                }
                Err(e) => return Err(ExtractError::io("look at a folder", e)),
            }
        }
        Ok(at)
    }

    /// Creates the folder `rel` (relative, already checked).
    pub fn create_dir(&mut self, rel: &Path) -> Result<(), ExtractError> {
        self.ensure_dirs(rel).map(|_| ())
    }

    /// Writes the file `rel` from `data`, returning its length. `on_bytes` hears about each chunk (for progress);
    /// `cancel` stops the copy.
    pub fn write_file(
        &mut self,
        rel: &Path,
        data: &mut dyn Read,
        cancel: &AtomicBool,
        on_bytes: &mut dyn FnMut(u64),
    ) -> Result<u64, ExtractError> {
        let Some(file_name) = rel.file_name() else {
            return Err(ExtractError::UnsafeEntry {
                name: rel.display().to_string(),
                reason: "the entry has no file name".into(),
            });
        };
        self.files += 1;
        if self.files > self.max_files {
            return Err(ExtractError::TooLarge(format!("more than {} files", self.max_files)));
        }
        let parent = match rel.parent() {
            Some(p) => self.ensure_dirs(p)?,
            None => self.staging.clone(),
        };
        let path = parent.join(file_name);
        if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
            return Err(ExtractError::UnsafeEntry {
                name: rel.display().to_string(),
                reason: "a folder in the archive is also used as a file".into(),
            });
        }
        let mut file = open_no_follow(&path).map_err(|e| ExtractError::io("create a file", e))?;
        let mut buf = vec![0u8; CHUNK];
        let mut total = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(ExtractError::Cancelled);
            }
            let n = data.read(&mut buf).map_err(ExtractError::from_read)?;
            if n == 0 {
                break;
            }
            self.written += n as u64;
            if self.written > self.limit {
                return Err(ExtractError::TooLarge(format!(
                    "the files would take more than {} bytes",
                    self.limit
                )));
            }
            file.write_all(&buf[..n])
                .map_err(|e| ExtractError::io("write a file", e))?;
            total += n as u64;
            on_bytes(n as u64);
        }
        file.flush().map_err(|e| ExtractError::io("write a file", e))?;
        Ok(total)
    }

    /// Removes every link a tool left in staging; returns their names relative to staging.
    pub fn remove_links(&mut self) -> Result<Vec<String>, ExtractError> {
        let mut removed = Vec::new();
        let mut stack = vec![self.staging.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).map_err(|e| ExtractError::io("read the staging folder", e))? {
                let entry = entry.map_err(|e| ExtractError::io("read the staging folder", e))?;
                let path = entry.path();
                let kind = entry
                    .file_type()
                    .map_err(|e| ExtractError::io("read the staging folder", e))?;
                if kind.is_symlink() {
                    fs::remove_file(&path).map_err(|e| ExtractError::io("remove a link", e))?;
                    let rel = path.strip_prefix(&self.staging).unwrap_or(&path).display().to_string();
                    self.skipped_links.push(rel.clone());
                    removed.push(rel);
                } else if kind.is_dir() {
                    stack.push(path);
                }
            }
        }
        Ok(removed)
    }

    /// Audits files written directly into `staging` by an external tool (such as 7-Zip), enforcing `max_files` and
    /// `limit` (`max_bytes`) against actual disk usage before anything is moved into `dest`.
    pub fn check_staging_usage(&mut self) -> Result<(u64, u64), ExtractError> {
        let mut files = 0u64;
        let mut bytes = 0u64;
        let mut stack = vec![self.staging.clone()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).map_err(|e| ExtractError::io("read the staging folder", e))? {
                let entry = entry.map_err(|e| ExtractError::io("read the staging folder", e))?;
                let meta =
                    fs::symlink_metadata(entry.path()).map_err(|e| ExtractError::io("inspect a staged file", e))?;
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    stack.push(entry.path());
                } else if meta.is_file() {
                    files = files.saturating_add(1);
                    if files > self.max_files {
                        return Err(ExtractError::TooLarge(format!("more than {} files", self.max_files)));
                    }
                    bytes = bytes.saturating_add(meta.len());
                    if bytes > self.limit {
                        return Err(ExtractError::TooLarge(format!(
                            "the files would take more than {} bytes",
                            self.limit
                        )));
                    }
                }
            }
        }
        self.files = files;
        self.written = bytes;
        Ok((files, bytes))
    }

    /// Moves what was written into the destination, renaming on clashes (`name (2).ext`), and returns the paths of
    /// the top-level files and folders.
    pub fn finish(mut self) -> Result<Vec<PathBuf>, ExtractError> {
        let mut placed = Vec::new();
        let mut entries: Vec<_> = fs::read_dir(&self.staging)
            .map_err(|e| ExtractError::io("read the staging folder", e))?
            .filter_map(Result::ok)
            .map(|e| e.file_name())
            .collect();
        entries.sort();
        for name in entries {
            let from = self.staging.join(&name);
            let to = unique_path(&self.dest.join(&name));
            fs::rename(&from, &to).map_err(|e| ExtractError::io("move a file into place", e))?;
            placed.push(to);
        }
        let _ = fs::remove_dir_all(&self.staging);
        self.done = true;
        Ok(placed)
    }
}

impl Drop for SafeWriter {
    fn drop(&mut self) {
        if !self.done {
            let _ = fs::remove_dir_all(&self.staging);
        }
    }
}

#[cfg(unix)]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

#[cfg(windows)]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    if let Ok(meta) = fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "refusing to write through a symbolic link",
        ));
    }
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().write(true).create(true).truncate(true).open(path)
}

/// `path`, or `path (2)`, `path (3)`, … when taken. The number goes before the extension of files.
pub fn unique_path(path: &Path) -> PathBuf {
    if fs::symlink_metadata(path).is_err() {
        return path.to_path_buf();
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !path.is_dir() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    for n in 2.. {
        let candidate = path.with_file_name(format!("{stem} ({n}){ext}"));
        if fs::symlink_metadata(&candidate).is_err() {
            return candidate;
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn files_land_in_place_and_clashes_get_a_number() {
        let dir = TestDir::new("writer");
        fs::write(dir.path().join("a.txt"), b"old").unwrap();
        let cancel = AtomicBool::new(false);
        let mut w = SafeWriter::new(dir.path(), 1_000, 10).unwrap();
        w.write_file(Path::new("a.txt"), &mut &b"new"[..], &cancel, &mut |_| {})
            .unwrap();
        w.write_file(Path::new("sub/b.txt"), &mut &b"b"[..], &cancel, &mut |_| {})
            .unwrap();
        let placed = w.finish().unwrap();
        assert_eq!(fs::read(dir.path().join("a (2).txt")).unwrap(), b"new");
        assert_eq!(fs::read(dir.path().join("a.txt")).unwrap(), b"old");
        assert_eq!(fs::read(dir.path().join("sub/b.txt")).unwrap(), b"b");
        assert_eq!(placed.len(), 2);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3, "no staging left behind");
    }

    #[test]
    fn the_limit_stops_a_bomb_and_nothing_is_left() {
        let dir = TestDir::new("writer-bomb");
        let cancel = AtomicBool::new(false);
        let mut w = SafeWriter::new(dir.path(), 100, 10).unwrap();
        let mut zeros = std::io::repeat(0).take(10_000);
        let err = w
            .write_file(Path::new("big"), &mut zeros, &cancel, &mut |_| {})
            .unwrap_err();
        assert!(matches!(err, ExtractError::TooLarge(_)));
        drop(w);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn staging_usage_audit_enforces_byte_and_file_caps() {
        let dir = TestDir::new("writer-audit");
        let mut w = SafeWriter::new(dir.path(), 10, 2).unwrap();
        fs::write(w.staging().join("a.bin"), b"123456").unwrap();
        fs::write(w.staging().join("b.bin"), b"78901").unwrap();
        assert!(matches!(w.check_staging_usage(), Err(ExtractError::TooLarge(_))));
        drop(w);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);

        let mut w2 = SafeWriter::new(dir.path(), 100, 1).unwrap();
        fs::write(w2.staging().join("1.bin"), b"a").unwrap();
        fs::write(w2.staging().join("2.bin"), b"b").unwrap();
        assert!(matches!(w2.check_staging_usage(), Err(ExtractError::TooLarge(_))));
    }

    #[cfg(unix)]
    #[test]
    fn links_left_by_a_tool_are_removed() {
        let dir = TestDir::new("writer-links");
        let mut w = SafeWriter::new(dir.path(), 100, 10).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", w.staging().join("pw")).unwrap();
        assert_eq!(w.remove_links().unwrap(), vec!["pw".to_string()]);
        assert!(w.finish().unwrap().is_empty());
    }
}
