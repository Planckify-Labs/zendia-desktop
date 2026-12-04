// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Safe archive testing and extraction for finished downloads.
//!
//! ZIP, tar, tar.gz, tar.xz, gz and xz are read in process; 7z, RAR, AES ZIPs and split sets go through an
//! installed 7-Zip. Every extraction writes into a staging folder through [`writer::SafeWriter`]: names that leave
//! the folder are refused, links are never written, the total size is capped, and the files are moved into place
//! only when everything went well.

pub mod names;
pub mod sevenzip;
pub mod tarball;
pub mod writer;
pub mod zip;

#[cfg(test)]
pub(crate) mod test_dir;

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use zendia_download_protocol::volumes::{self, Volume};

pub use zip::DamagedEntry;

/// Why an archive could not be tested or extracted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtractError {
    Io {
        what: String,
        message: String,
    },
    /// An entry's name or kind would write outside the folder.
    UnsafeEntry {
        name: String,
        reason: String,
    },
    /// More bytes or files than allowed (a "ZIP bomb", or a limit set in Settings).
    TooLarge(String),
    NeedPassword,
    WrongPassword,
    /// The archive needs a reader that is not here (7-Zip not installed, or a method it does not know).
    Unsupported(String),
    Damaged(String),
    /// A volume of a split set is not in the folder.
    MissingVolume(String),
    NotArchive,
    Cancelled,
}

impl ExtractError {
    pub(crate) fn io(what: &str, e: std::io::Error) -> Self {
        Self::Io {
            what: what.to_string(),
            message: e.to_string(),
        }
    }

    /// An error from reading archive data: bad data is damage, the rest is input and output.
    pub(crate) fn from_read(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::InvalidData | std::io::ErrorKind::InvalidInput | std::io::ErrorKind::UnexpectedEof => {
                Self::Damaged(e.to_string())
            }
            _ => Self::io("read the archive", e),
        }
    }

    /// A short, stable name for the kind of failure (for the protocol and the UI).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Io { .. } => "io",
            Self::UnsafeEntry { .. } => "unsafe",
            Self::TooLarge(_) => "too_large",
            Self::NeedPassword => "need_password",
            Self::WrongPassword => "wrong_password",
            Self::Unsupported(_) => "unsupported",
            Self::Damaged(_) => "damaged",
            Self::MissingVolume(_) => "missing_volume",
            Self::NotArchive => "not_archive",
            Self::Cancelled => "cancelled",
        }
    }
}

impl std::fmt::Display for ExtractError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { what, message } => write!(f, "Could not {what}: {message}"),
            Self::UnsafeEntry { name, reason } => write!(f, "Refused {name}: {reason}"),
            Self::TooLarge(why) => write!(f, "The archive is too large to extract: {why}"),
            Self::NeedPassword => write!(f, "The archive needs a password"),
            Self::WrongPassword => write!(f, "None of the passwords opens the archive"),
            Self::Unsupported(why) => write!(f, "Cannot read this archive here: {why}"),
            Self::Damaged(why) => write!(f, "The archive is damaged: {why}"),
            Self::MissingVolume(name) => write!(f, "A part of the archive is missing: {name}"),
            Self::NotArchive => write!(f, "Not an archive"),
            Self::Cancelled => write!(f, "Cancelled"),
        }
    }
}

impl From<zip::ZipError> for ExtractError {
    fn from(e: zip::ZipError) -> Self {
        match e {
            zip::ZipError::NotZip => Self::NotArchive,
            zip::ZipError::TooLarge(why) => Self::TooLarge(why),
            zip::ZipError::Spanned => Self::Unsupported("the ZIP is split over several disks".into()),
            other => Self::Damaged(other.to_string()),
        }
    }
}

/// Progress of an extraction.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done_bytes: u64,
    pub total_bytes: Option<u64>,
    /// The entry being written.
    pub current: String,
}

/// What an extraction did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtractReport {
    pub files: u64,
    pub bytes: u64,
    /// The password that opened it, so that it can go to the front of the list.
    pub password: Option<String>,
    /// The top-level files and folders now in the destination.
    pub placed: Vec<PathBuf>,
    /// Links in the archive that were not written.
    pub skipped_links: Vec<String>,
    /// Archive files removed afterwards.
    pub deleted: Vec<PathBuf>,
}

/// How to extract.
#[derive(Clone, Debug)]
pub struct ExtractOptions {
    /// Passwords to try, in order.
    pub passwords: Vec<String>,
    /// The most bytes to write.
    pub max_bytes: u64,
    pub max_files: u64,
    /// 7-Zip's path, when Settings names one.
    pub seven_zip: Option<PathBuf>,
    /// Remove the archive (every volume) after a good extraction.
    pub delete_after: bool,
}

impl Default for ExtractOptions {
    fn default() -> Self {
        Self {
            passwords: Vec::new(),
            max_bytes: 1 << 40,
            max_files: 1_000_000,
            seven_zip: None,
            delete_after: false,
        }
    }
}

/// The kinds of archive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
    TarXz,
    Gz,
    Xz,
    SevenZip,
    Rar,
    /// A numbered split set (`.001`); 7-Zip joins it.
    Split,
}

impl ArchiveKind {
    /// Whether this kind is read without 7-Zip.
    pub fn in_process(self) -> bool {
        !matches!(self, Self::SevenZip | Self::Rar | Self::Split)
    }
}

/// Whether a name looks like an archive Zendia can open, before the file is there.
pub fn looks_like_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const EXTS: [&str; 10] = [
        ".zip", ".7z", ".rar", ".tar", ".tgz", ".txz", ".tar.gz", ".tar.xz", ".gz", ".xz",
    ];
    EXTS.iter().any(|e| lower.ends_with(e)) || volumes::volume_of(name, &[]).is_some()
}

/// Finds the kind of archive from its first bytes, then its name.
pub fn detect(path: &Path) -> Result<ArchiveKind, ExtractError> {
    let mut head = [0u8; 262];
    let n = File::open(path)
        .and_then(|mut f| f.read(&mut head))
        .map_err(|e| ExtractError::io("open the archive", e))?;
    let head = &head[..n];
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let tar_name = name.contains(".tar.") || name.ends_with(".tgz") || name.ends_with(".txz");
    if let Some(v) = volumes::volume_of(&name, &[])
        && v.scheme == volumes::VolumeScheme::Numbered
    {
        return Ok(ArchiveKind::Split);
    }
    Ok(if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        ArchiveKind::Zip
    } else if head.starts_with(&[0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C]) {
        ArchiveKind::SevenZip
    } else if head.starts_with(b"Rar!\x1A\x07") {
        ArchiveKind::Rar
    } else if head.starts_with(&[0x1F, 0x8B]) {
        if tar_name { ArchiveKind::TarGz } else { ArchiveKind::Gz }
    } else if head.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0x00]) {
        if tar_name { ArchiveKind::TarXz } else { ArchiveKind::Xz }
    } else if head.len() >= 262 && &head[257..262] == b"ustar" {
        ArchiveKind::Tar
    } else if head.starts_with(b"PK\x07\x08") {
        // A spanned ZIP's first piece.
        ArchiveKind::Split
    } else {
        return Err(ExtractError::NotArchive);
    })
}

/// The set `archive` belongs to: the volume to open and every volume present. Fails when a volume before the
/// highest present one is missing.
pub fn volume_set(archive: &Path) -> Result<(PathBuf, Vec<PathBuf>), ExtractError> {
    let dir = archive.parent().unwrap_or(Path::new("."));
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let siblings: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.filter_map(Result::ok)
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let sibling_refs: Vec<&str> = siblings.iter().map(String::as_str).collect();
    let Some(volume) = volumes::volume_of(&name, &sibling_refs) else {
        return Ok((archive.to_path_buf(), vec![archive.to_path_buf()]));
    };
    let members: Vec<(u32, String)> = siblings
        .iter()
        .filter_map(|s| volumes::volume_of(s, &sibling_refs).map(|v| (v, s)))
        .filter(|(v, _)| v.key == volume.key)
        .map(|(v, s): (Volume, &String)| (v.index, s.clone()))
        .collect();
    let present: Vec<u32> = members.iter().map(|(i, _)| *i).collect();
    if let Some(gap) = volumes::missing_volumes(&present).first() {
        return Err(ExtractError::MissingVolume(volume.name_at(*gap)));
    }
    let first = dir.join(volume.first_name());
    if !first.exists() {
        return Err(ExtractError::MissingVolume(volume.first_name()));
    }
    let mut paths: Vec<(u32, PathBuf)> = members.into_iter().map(|(i, s)| (i, dir.join(s))).collect();
    paths.sort();
    Ok((first, paths.into_iter().map(|(_, p)| p).collect()))
}

/// Extracts `archive` into `dest`.
pub fn extract(
    archive: &Path,
    dest: &Path,
    options: &ExtractOptions,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ExtractReport, ExtractError> {
    let (first, members) = volume_set(archive)?;
    let kind = if members.len() > 1 {
        ArchiveKind::Split
    } else {
        detect(&first)?
    };
    let seven_zip = || {
        sevenzip::find(options.seven_zip.as_deref())
            .ok_or_else(|| ExtractError::Unsupported("7-Zip is not installed (looked for 7zz, 7z and 7za)".into()))
    };
    let mut writer = writer::SafeWriter::new(dest, options.max_bytes, options.max_files)?;
    let mut report = match kind {
        ArchiveKind::Zip => match zip::extract(&first, &mut writer, &options.passwords, cancel, progress) {
            Err(ExtractError::Unsupported(why)) => match sevenzip::find(options.seven_zip.as_deref()) {
                Some(p) => {
                    writer = writer::SafeWriter::new(dest, options.max_bytes, options.max_files)?;
                    sevenzip::extract(&p, &first, &mut writer, &options.passwords, cancel, progress)
                }
                None => Err(ExtractError::Unsupported(format!("{why}; 7-Zip is not installed"))),
            },
            other => other,
        },
        ArchiveKind::Tar => tarball::extract_tar(&first, tarball::Compression::None, &mut writer, cancel, progress),
        ArchiveKind::TarGz => tarball::extract_tar(&first, tarball::Compression::Gzip, &mut writer, cancel, progress),
        ArchiveKind::TarXz => tarball::extract_tar(&first, tarball::Compression::Xz, &mut writer, cancel, progress),
        ArchiveKind::Gz => tarball::extract_single(&first, tarball::Compression::Gzip, &mut writer, cancel, progress),
        ArchiveKind::Xz => tarball::extract_single(&first, tarball::Compression::Xz, &mut writer, cancel, progress),
        ArchiveKind::SevenZip | ArchiveKind::Rar | ArchiveKind::Split => {
            sevenzip::extract(&seven_zip()?, &first, &mut writer, &options.passwords, cancel, progress)
        }
    }?;
    report.skipped_links = writer.skipped_links().to_vec();
    report.placed = writer.finish()?;
    if options.delete_after {
        for m in members {
            if std::fs::remove_file(&m).is_ok() {
                report.deleted.push(m);
            }
        }
    }
    Ok(report)
}

/// The result of testing an archive.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestReport {
    /// Entries that failed, with their byte ranges (ZIP only); empty when the archive is good.
    pub damaged: Vec<DamagedEntry>,
}

/// Tests `archive`: reads everything and checks it.
pub fn test_archive(archive: &Path, options: &ExtractOptions, cancel: &AtomicBool) -> Result<TestReport, ExtractError> {
    let (first, members) = volume_set(archive)?;
    let kind = if members.len() > 1 {
        ArchiveKind::Split
    } else {
        detect(&first)?
    };
    let via_7zip = |first: &Path| -> Result<TestReport, ExtractError> {
        let program = sevenzip::find(options.seven_zip.as_deref())
            .ok_or_else(|| ExtractError::Unsupported("7-Zip is not installed".into()))?;
        let password = sevenzip::find_password(&program, first, &options.passwords, cancel)?;
        sevenzip::test(&program, first, password.as_deref(), cancel)?;
        Ok(TestReport::default())
    };
    match kind {
        ArchiveKind::Zip => match zip::test(&first, &options.passwords, cancel) {
            Ok(damaged) => Ok(TestReport { damaged }),
            Err(ExtractError::Unsupported(_)) => via_7zip(&first),
            Err(e) => Err(e),
        },
        ArchiveKind::Tar => tarball::test(&first, tarball::Compression::None, true).map(|_| TestReport::default()),
        ArchiveKind::TarGz => tarball::test(&first, tarball::Compression::Gzip, true).map(|_| TestReport::default()),
        ArchiveKind::TarXz => tarball::test(&first, tarball::Compression::Xz, true).map(|_| TestReport::default()),
        ArchiveKind::Gz => tarball::test(&first, tarball::Compression::Gzip, false).map(|_| TestReport::default()),
        ArchiveKind::Xz => tarball::test(&first, tarball::Compression::Xz, false).map(|_| TestReport::default()),
        ArchiveKind::SevenZip | ArchiveKind::Rar | ArchiveKind::Split => via_7zip(&first),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TestDir;

    #[test]
    fn kinds_come_from_bytes_then_names() {
        let dir = TestDir::new("detect");
        let write = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        assert_eq!(detect(&write("a.bin", b"PK\x03\x04rest")).unwrap(), ArchiveKind::Zip);
        assert_eq!(
            detect(&write("a.tgz", &[0x1F, 0x8B, 8, 0])).unwrap(),
            ArchiveKind::TarGz
        );
        assert_eq!(detect(&write("a.gz", &[0x1F, 0x8B, 8, 0])).unwrap(), ArchiveKind::Gz);
        assert_eq!(
            detect(&write("a.rar", b"Rar!\x1A\x07\x01\x00")).unwrap(),
            ArchiveKind::Rar
        );
        assert_eq!(detect(&write("b.7z.001", b"anything")).unwrap(), ArchiveKind::Split);
        assert_eq!(detect(&write("a.txt", b"hello")), Err(ExtractError::NotArchive));
    }

    #[test]
    fn a_missing_volume_is_named() {
        let dir = TestDir::new("volumes");
        for n in ["m.part1.rar", "m.part3.rar"] {
            std::fs::write(dir.path().join(n), b"Rar!\x1A\x07").unwrap();
        }
        assert_eq!(
            volume_set(&dir.path().join("m.part3.rar")),
            Err(ExtractError::MissingVolume("m.part2.rar".into()))
        );
        std::fs::write(dir.path().join("m.part2.rar"), b"Rar!\x1A\x07").unwrap();
        let (first, members) = volume_set(&dir.path().join("m.part2.rar")).unwrap();
        assert_eq!(first, dir.path().join("m.part1.rar"));
        assert_eq!(members.len(), 3);
    }

    #[test]
    fn a_zip_extracts_and_the_archive_can_go_afterwards() {
        let dir = TestDir::new("top");
        let path = dir.path().join("pack.zip");
        std::fs::write(
            &path,
            zip::build::zip(&[zip::build::Item::file("pack/readme.txt", b"hi")], false),
        )
        .unwrap();
        let options = ExtractOptions {
            delete_after: true,
            ..ExtractOptions::default()
        };
        let out = dir.path().join("out");
        let report = extract(&path, &out, &options, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(report.placed, vec![out.join("pack")]);
        assert_eq!(report.deleted, vec![path.clone()]);
        assert!(!path.exists());
        assert!(test_archive(&out.join("pack/readme.txt"), &options, &AtomicBool::new(false)).is_err());
    }
}
