/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What the one file people download carries: the setup program with its libraries, and the installer package.
//!
//! `Meta/packaging/windows_setup.py` appends it to the launcher's `.exe`: [`MAGIC`], the length of the table (32 bits,
//! little endian), the table ([`Contents`], as JSON), and then the files. It begins where the program's own sections end,
//! and not at the end of the file, because a signature is added after it.

use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub const MAGIC: &[u8; 12] = b"ZENDIASETUP\x01";
/// The program that shows the setup's window.
pub const SETUP_PROGRAM: &str = "zendia-setup.exe";
/// The table lists a handful of files. A longer one is not ours.
const LONGEST_TABLE: u64 = 1 << 20;

/// What the setup ends with. With any other status, its window could not do its work.
pub mod status {
    pub const DONE: i32 = 0;
    /// Closed without having changed anything.
    pub const CLOSED: i32 = 2;
    /// It told the person what went wrong.
    pub const FAILED: i32 = 3;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// The setup program and the libraries it needs.
    Setup,
    /// The installer package.
    Package,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub part: Part,
    /// Where it begins, counted from the end of the table.
    pub offset: u64,
    /// How many bytes it takes in the archive.
    pub stored: u64,
    pub size: u64,
    pub sha256: String,
    /// Whether it is deflated. The package is not: it is compressed already.
    #[serde(default)]
    pub deflated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contents {
    pub version: String,
    /// How much room Zendia takes once it is installed.
    pub installed_bytes: u64,
    pub files: Vec<Entry>,
}

#[derive(Debug)]
pub enum ArchiveError {
    /// The program carries nothing, as when it was only just built.
    Empty,
    /// Part of the file is missing or changed, as when a download was cut short.
    Damaged,
    /// It was told to stop.
    Stopped,
    Io(io::Error),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "the program carries no files"),
            Self::Damaged => write!(f, "part of the file is missing or changed"),
            Self::Stopped => write!(f, "stopped"),
            Self::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

impl From<io::Error> for ArchiveError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof | io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput => Self::Damaged,
            _ => Self::Io(error),
        }
    }
}

pub struct Archive {
    path: PathBuf,
    start: u64,
    pub contents: Contents,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self, ArchiveError> {
        let mut file = File::open(path)?;
        let begin = end_of_program(&mut file)?;
        file.seek(SeekFrom::Start(begin))?;
        let mut magic = [0; MAGIC.len()];
        let read = file.read(&mut magic)?;
        if read == 0 {
            return Err(ArchiveError::Empty);
        }
        if &magic != MAGIC {
            return Err(ArchiveError::Damaged);
        }
        let length = u64::from(read_u32(&mut file)?);
        if length > LONGEST_TABLE {
            return Err(ArchiveError::Damaged);
        }
        let mut table = vec![0; length as usize];
        file.read_exact(&mut table)?;
        let contents: Contents = serde_json::from_slice(&table).map_err(|_| ArchiveError::Damaged)?;
        let start = begin + MAGIC.len() as u64 + 4 + length;
        let end = file.metadata()?.len();
        let is_whole = |entry: &Entry| {
            is_plain_name(&entry.name)
                && start
                    .checked_add(entry.offset)
                    .and_then(|at| at.checked_add(entry.stored))
                    .is_some_and(|at| at <= end)
        };
        if !contents.files.iter().all(is_whole) {
            return Err(ArchiveError::Damaged);
        }
        Ok(Self {
            path: path.to_path_buf(),
            start,
            contents,
        })
    }

    pub fn of(&self, part: Part) -> impl Iterator<Item = &Entry> {
        self.contents.files.iter().filter(move |entry| entry.part == part)
    }

    /// Writes `entry` into `directory` and checks that it is what was packed. `went_on` hears how many bytes are there,
    /// and says whether to go on. A file that is not whole does not stay.
    pub fn extract(
        &self,
        entry: &Entry,
        directory: &Path,
        mut went_on: impl FnMut(u64) -> bool,
    ) -> Result<PathBuf, ArchiveError> {
        let to = directory.join(&entry.name);
        let result = self.write(entry, &to, &mut went_on);
        if result.is_err() {
            let _ = std::fs::remove_file(&to);
        }
        result.map(|()| to)
    }

    fn write(&self, entry: &Entry, to: &Path, went_on: &mut dyn FnMut(u64) -> bool) -> Result<(), ArchiveError> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.start + entry.offset))?;
        let stored = io::BufReader::with_capacity(1 << 18, file.take(entry.stored));
        let mut from: Box<dyn Read> = if entry.deflated {
            Box::new(DeflateDecoder::new(stored))
        } else {
            Box::new(stored)
        };
        let mut out = File::create_new(to)?;
        let (mut hash, mut written, mut chunk) = (Sha256::new(), 0u64, vec![0; 1 << 18]);
        loop {
            let read = from.read(&mut chunk)?;
            if read == 0 {
                break;
            }
            written += read as u64;
            if written > entry.size {
                return Err(ArchiveError::Damaged);
            }
            hash.update(&chunk[..read]);
            out.write_all(&chunk[..read])?;
            if !went_on(written) {
                return Err(ArchiveError::Stopped);
            }
        }
        let found: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if written != entry.size || !found.eq_ignore_ascii_case(&entry.sha256) {
            return Err(ArchiveError::Damaged);
        }
        Ok(())
    }
}

/// Whether `name` stays in the folder it is put in.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':'])
}

fn read_u16(file: &mut File) -> io::Result<u16> {
    let mut bytes = [0; 2];
    file.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

fn read_u32(file: &mut File) -> io::Result<u32> {
    let mut bytes = [0; 4];
    file.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

/// Where the sections of the Windows program in `file` end.
fn end_of_program(file: &mut File) -> Result<u64, ArchiveError> {
    file.seek(SeekFrom::Start(0x3c))?;
    let header = u64::from(read_u32(file)?);
    file.seek(SeekFrom::Start(header))?;
    if read_u32(file)? != u32::from_le_bytes(*b"PE\0\0") {
        return Err(ArchiveError::Damaged);
    }
    file.seek(SeekFrom::Start(header + 6))?;
    let sections = u64::from(read_u16(file)?);
    file.seek(SeekFrom::Start(header + 20))?;
    let table = header + 24 + u64::from(read_u16(file)?);
    let mut end = table + sections * 40;
    for section in 0..sections {
        file.seek(SeekFrom::Start(table + section * 40 + 16))?;
        let size = u64::from(read_u32(file)?);
        let at = u64::from(read_u32(file)?);
        if size > 0 {
            end = end.max(at + size);
        }
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("zendia-setup-archive-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The least a Windows program can be here: its headers, and one section of 32 bytes.
    fn program() -> Vec<u8> {
        let mut bytes = vec![0; 0x40];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c] = 0x40;
        bytes.extend_from_slice(b"PE\0\0");
        bytes.extend_from_slice(&[0x64, 0x86, 1, 0]);
        bytes.extend_from_slice(&[0; 12]);
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        let mut section = [0; 40];
        section[16] = 32;
        section[20] = 128;
        bytes.extend_from_slice(&section);
        bytes.resize(160, 7);
        bytes
    }

    fn packed(files: &[(&str, Part, &[u8], bool)]) -> Vec<u8> {
        let (mut entries, mut data) = (Vec::new(), Vec::new());
        for &(name, part, bytes, deflated) in files {
            let stored = if deflated {
                let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
                encoder.write_all(bytes).unwrap();
                encoder.finish().unwrap()
            } else {
                bytes.to_vec()
            };
            entries.push(Entry {
                name: name.into(),
                part,
                offset: data.len() as u64,
                stored: stored.len() as u64,
                size: bytes.len() as u64,
                sha256: Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect(),
                deflated,
            });
            data.extend(stored);
        }
        let table = serde_json::to_vec(&Contents {
            version: "1.2.3".into(),
            installed_bytes: 42,
            files: entries,
        })
        .unwrap();
        let mut bytes = program();
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(table.len() as u32).to_le_bytes());
        bytes.extend(table);
        bytes.extend(data);
        bytes
    }

    fn example() -> Vec<u8> {
        packed(&[
            (SETUP_PROGRAM, Part::Setup, &b"setup ".repeat(4000), true),
            ("Zendia.msi", Part::Package, b"a package", false),
        ])
    }

    #[test]
    fn what_was_packed_comes_out_also_with_a_signature_after_it() {
        let folder = Folder::new("whole");
        let path = folder.0.join("setup.exe");
        let mut bytes = example();
        bytes.extend_from_slice(b"a signature");
        std::fs::write(&path, bytes).unwrap();
        let archive = Archive::open(&path).unwrap();
        assert_eq!(archive.contents.version, "1.2.3");
        let setup = archive.of(Part::Setup).next().unwrap();
        let mut heard = 0;
        let out = archive
            .extract(setup, &folder.0, |written| {
                heard = written;
                true
            })
            .unwrap();
        assert_eq!(std::fs::read(out).unwrap(), b"setup ".repeat(4000));
        assert_eq!(heard, setup.size);
        let package = archive.of(Part::Package).next().unwrap();
        let out = archive.extract(package, &folder.0, |_| true).unwrap();
        assert_eq!(std::fs::read(out).unwrap(), b"a package");
    }

    #[test]
    fn a_download_cut_short_is_damaged() {
        let folder = Folder::new("cut");
        let path = folder.0.join("setup.exe");
        let whole = example();
        // Cut in the program, in the table and in the files.
        for keep in [60, 170, 200, whole.len() - 4] {
            std::fs::write(&path, &whole[..keep]).unwrap();
            assert!(
                matches!(Archive::open(&path), Err(ArchiveError::Damaged)),
                "{keep} bytes of {}",
                whole.len()
            );
        }
        std::fs::write(&path, program()).unwrap();
        assert!(matches!(Archive::open(&path), Err(ArchiveError::Empty)));
    }

    #[test]
    fn a_changed_file_does_not_stay() {
        let folder = Folder::new("changed");
        let path = folder.0.join("setup.exe");
        let mut bytes = example();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&path, bytes).unwrap();
        let archive = Archive::open(&path).unwrap();
        let package = archive.of(Part::Package).next().unwrap();
        assert!(matches!(
            archive.extract(package, &folder.0, |_| true),
            Err(ArchiveError::Damaged)
        ));
        assert!(!folder.0.join("Zendia.msi").exists());
    }

    #[test]
    fn it_stops_when_told_to() {
        let folder = Folder::new("stopped");
        let path = folder.0.join("setup.exe");
        std::fs::write(&path, example()).unwrap();
        let archive = Archive::open(&path).unwrap();
        let package = archive.of(Part::Package).next().unwrap();
        assert!(matches!(
            archive.extract(package, &folder.0, |_| false),
            Err(ArchiveError::Stopped)
        ));
        assert!(!folder.0.join("Zendia.msi").exists());
    }

    #[test]
    fn no_file_leaves_its_folder() {
        for name in ["", "..", "../up", "a/b", "a\\b", "c:x"] {
            assert!(!is_plain_name(name), "{name}");
        }
        assert!(is_plain_name("libEGL.dll"));
    }
}
