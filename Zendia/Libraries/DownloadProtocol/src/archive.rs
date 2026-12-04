// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Archive testing, extraction and repair between the core and `zendia-download-server`.

use serde::{Deserialize, Serialize};

/// What to test or extract.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveJob {
    /// The finished file (for a split set, any of its volumes).
    pub path: String,
    /// Where the files go (extraction only).
    #[serde(default)]
    pub dest: String,
    /// Passwords to try, in order.
    #[serde(default)]
    pub passwords: Vec<String>,
    /// Remove the archive (every volume) after a good extraction.
    #[serde(default)]
    pub delete_after: bool,
    /// The most bytes an extraction may write.
    #[serde(default)]
    pub max_bytes: Option<u64>,
    /// 7-Zip's path, when Settings names one.
    #[serde(default)]
    pub seven_zip: Option<String>,
}

/// An entry that failed its test and the bytes of the file it occupies (ZIP only).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DamagedRange {
    pub name: String,
    pub reason: String,
    pub start: u64,
    pub end: u64,
}

/// What an extraction did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExtractResult {
    pub files: u64,
    pub bytes: u64,
    /// The top-level files and folders it made.
    pub placed: Vec<String>,
    #[serde(default)]
    pub password: Option<String>,
    /// Links in the archive that were not written.
    #[serde(default)]
    pub skipped_links: Vec<String>,
    /// Archive files removed afterwards.
    #[serde(default)]
    pub deleted: Vec<String>,
}

/// The `kind` values of `ArchiveFailed`.
pub const FAILURE_KINDS: [&str; 10] = [
    "io",
    "unsafe",
    "too_large",
    "need_password",
    "wrong_password",
    "unsupported",
    "damaged",
    "missing_volume",
    "not_archive",
    "cancelled",
];
