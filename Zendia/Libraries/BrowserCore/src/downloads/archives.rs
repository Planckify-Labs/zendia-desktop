// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Archives after a download finishes: whether to test and extract, where the files go, whether a split set is
//! complete, and the state shown on the row. The work itself happens in `zendia-download-server`.

use crate::model::{Download, DownloadId, DownloadStatus};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zendia_download_protocol::archive::DamagedRange;
use zendia_download_protocol::volumes;

/// The key the archive passwords are kept under in the secret store, one per line, most useful first.
pub const PASSWORDS_SECRET: &str = "archive-passwords";

/// Where extracted files go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtractInto {
    /// Next to the archive.
    SameFolder,
    /// In a folder named after the archive, next to it.
    #[default]
    NamedFolder,
}

/// Settings -> Downloads -> Archives.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArchivePrefs {
    /// Test every finished archive.
    pub test_after: bool,
    /// Fetch the damaged parts of a ZIP again when a test finds them.
    pub repair: bool,
    pub extract_into: ExtractInto,
    /// Move the archive (every volume) to the Trash after a good extraction.
    pub delete_after: bool,
    /// The most an extraction may write, in GB; 0 means no limit beyond the disk.
    pub max_gb: u32,
    /// 7-Zip's path; empty looks for `7zz`, `7z` and `7za`.
    pub seven_zip: String,
}

impl Default for ArchivePrefs {
    fn default() -> Self {
        Self {
            test_after: true,
            repair: true,
            extract_into: ExtractInto::NamedFolder,
            delete_after: false,
            max_gb: 0,
            seven_zip: String::new(),
        }
    }
}

/// Where an archive's work stands, shown on its row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum ArchivePhase {
    Testing,
    Good,
    Damaged {
        entries: Vec<DamagedRange>,
    },
    /// Fetching these damaged entries again.
    Repairing {
        entries: Vec<DamagedRange>,
    },
    Extracting {
        done: u64,
        total: Option<u64>,
        current: String,
    },
    Extracted {
        placed: Vec<String>,
        files: u64,
        skipped_links: u32,
    },
    /// A password is needed; `wrong` when the ones tried did not open it.
    NeedPassword {
        wrong: bool,
    },
    /// A volume of the set has not arrived yet.
    WaitingForParts {
        missing: String,
    },
    /// Another row of the same split set carries the work.
    PartOfSet {
        first: DownloadId,
    },
    Failed {
        message: String,
    },
}

/// The archive state of one download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveStatus {
    pub phase: ArchivePhase,
    /// Extract once the test passes.
    #[serde(default)]
    pub then_extract: bool,
    /// A repair was already tried for this file.
    #[serde(default)]
    pub repair_tried: bool,
}

impl ArchiveStatus {
    pub fn new(phase: ArchivePhase, then_extract: bool) -> Self {
        Self {
            phase,
            then_extract,
            repair_tried: false,
        }
    }

    /// Whether the server is working on it now.
    pub fn busy(&self) -> bool {
        matches!(
            self.phase,
            ArchivePhase::Testing | ArchivePhase::Repairing { .. } | ArchivePhase::Extracting { .. }
        )
    }

    /// A short line for the row.
    pub fn summary(&self) -> String {
        match &self.phase {
            ArchivePhase::Testing => "Testing the archive…".into(),
            ArchivePhase::Good => "Archive tested: no errors".into(),
            ArchivePhase::Damaged { entries } => match entries.len() {
                0 => "The archive is damaged".into(),
                1 => format!("Damaged: {}", entries[0].name),
                n => format!("Damaged: {n} files"),
            },
            ArchivePhase::Repairing { .. } => "Fetching the damaged parts again…".into(),
            ArchivePhase::Extracting { done, total, .. } => match total {
                Some(t) if *t > 0 => format!("Extracting {}%", (done * 100 / t).min(100)),
                _ => "Extracting…".into(),
            },
            ArchivePhase::Extracted {
                files, skipped_links, ..
            } => {
                let mut s = format!("Extracted {files} file{}", if *files == 1 { "" } else { "s" });
                if *skipped_links > 0 {
                    s.push_str(&format!(
                        ", {skipped_links} link{} left out",
                        if *skipped_links == 1 { "" } else { "s" }
                    ));
                }
                s
            }
            ArchivePhase::NeedPassword { wrong: false } => "The archive needs a password".into(),
            ArchivePhase::NeedPassword { wrong: true } => "The password did not open the archive".into(),
            ArchivePhase::WaitingForParts { missing } => format!("Waiting for {missing}"),
            ArchivePhase::PartOfSet { .. } => "Part of a split archive".into(),
            ArchivePhase::Failed { message } => message.clone(),
        }
    }
}

/// Whether a file name is an archive Zendia tests and extracts.
pub fn is_archive(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const EXTS: [&str; 10] = [
        ".zip", ".7z", ".rar", ".tar", ".tgz", ".txz", ".tar.gz", ".tar.xz", ".gz", ".xz",
    ];
    EXTS.iter().any(|e| lower.ends_with(e)) || volumes::volume_of(name, &[]).is_some()
}

/// The archive's name without its archive extensions or volume number (`Photos` for `Photos.part01.rar`).
pub fn archive_stem(name: &str) -> String {
    if let Some(v) = volumes::volume_of(name, &[]) {
        let stem = v.stem;
        return strip_archive_ext(&stem);
    }
    strip_archive_ext(name)
}

fn strip_archive_ext(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    for ext in [
        ".tar.gz", ".tar.xz", ".tgz", ".txz", ".zip", ".7z", ".rar", ".tar", ".gz", ".xz",
    ] {
        if lower.ends_with(ext) && lower.len() > ext.len() {
            return name[..name.len() - ext.len()].to_string();
        }
    }
    name.to_string()
}

/// The folder an archive at `path` extracts into.
pub fn extract_dest(path: &Path, into: ExtractInto) -> PathBuf {
    let parent = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    match into {
        ExtractInto::SameFolder => parent,
        ExtractInto::NamedFolder => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            parent.join(archive_stem(&name))
        }
    }
}

/// How a finished archive stands with the rest of its split set among the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SetState {
    /// Not split, or every volume present: work on it now.
    Ready,
    /// Another volume is still downloading or missing; this is its name.
    Waiting { missing: String },
}

/// Whether `row` can be worked on, given the other rows: a split set waits until every row of the set in the same
/// folder has finished. Volumes that are not rows at all (added by hand) are left to the server to find.
pub fn set_state(row: &Download, rows: &[Download]) -> SetState {
    let Some(v) = volumes::volume_of(&row.filename, &[]) else {
        return SetState::Ready;
    };
    let folder = row.target_folder.as_deref();
    for other in rows {
        if other.id == row.id || other.target_folder.as_deref() != folder {
            continue;
        }
        if let Some(ov) = volumes::volume_of(&other.filename, &[])
            && ov.key == v.key
            && other.status != DownloadStatus::Completed
            && other.status != DownloadStatus::Cancelled
        {
            return SetState::Waiting {
                missing: other.filename.clone(),
            };
        }
    }
    SetState::Ready
}

/// The other finished rows of `row`'s split set.
pub fn set_members(row: &Download, rows: &[Download]) -> Vec<DownloadId> {
    let Some(v) = volumes::volume_of(&row.filename, &[]) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|o| o.id != row.id && o.target_folder == row.target_folder)
        .filter(|o| volumes::volume_of(&o.filename, &[]).is_some_and(|ov| ov.key == v.key))
        .map(|o| o.id)
        .collect()
}

/// Reads the stored password list.
pub fn parse_passwords(stored: Option<&str>) -> Vec<String> {
    stored
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .filter(|p| !p.is_empty())
        .collect()
}

/// The list with `password` first (added, or moved to the front when it opened an archive).
pub fn with_first(list: &[String], password: &str) -> Vec<String> {
    let mut out = vec![password.to_string()];
    out.extend(list.iter().filter(|p| *p != password).cloned());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: u64, name: &str, status: DownloadStatus) -> Download {
        Download {
            id: DownloadId(id),
            filename: name.into(),
            status,
            target_folder: Some("/dl".into()),
            ..Download::default()
        }
    }

    #[test]
    fn names_stems_and_folders() {
        assert!(is_archive("a.TAR.GZ") && is_archive("b.part2.rar") && is_archive("c.7z.003"));
        assert!(!is_archive("movie.mkv"));
        assert_eq!(archive_stem("Photos.part01.rar"), "Photos");
        assert_eq!(archive_stem("src-1.2.tar.xz"), "src-1.2");
        assert_eq!(archive_stem("backup.7z.001"), "backup");
        assert_eq!(
            extract_dest(Path::new("/dl/src-1.2.tar.gz"), ExtractInto::NamedFolder),
            PathBuf::from("/dl/src-1.2")
        );
        assert_eq!(
            extract_dest(Path::new("/dl/x.zip"), ExtractInto::SameFolder),
            PathBuf::from("/dl")
        );
    }

    #[test]
    fn a_split_set_waits_for_its_last_row() {
        let rows = vec![
            row(1, "m.part1.rar", DownloadStatus::Completed),
            row(2, "m.part2.rar", DownloadStatus::InProgress),
            row(3, "other.zip", DownloadStatus::InProgress),
        ];
        assert_eq!(
            set_state(&rows[0], &rows),
            SetState::Waiting {
                missing: "m.part2.rar".into()
            }
        );
        let mut done = rows.clone();
        done[1].status = DownloadStatus::Completed;
        assert_eq!(set_state(&done[1], &done), SetState::Ready);
        assert_eq!(set_members(&done[1], &done), vec![DownloadId(1)]);
        assert_eq!(set_state(&rows[2], &rows), SetState::Ready);
    }

    #[test]
    fn the_password_that_worked_goes_first() {
        let list = parse_passwords(Some("a\nb\n\nc"));
        assert_eq!(list, ["a", "b", "c"]);
        assert_eq!(with_first(&list, "c"), ["c", "a", "b"]);
        assert_eq!(with_first(&list, "new"), ["new", "a", "b", "c"]);
    }
}
