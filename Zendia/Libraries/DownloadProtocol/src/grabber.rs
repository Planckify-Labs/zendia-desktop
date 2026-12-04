// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The link grabber between the core and `zendia-download-server`: expanding an address into files (a folder, a
//! site set), looking links up, the files inside a ZIP on a server, and Click'n'Load packages.

use serde::{Deserialize, Serialize};

/// How far an expansion goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpandLimits {
    pub max_depth: u32,
    pub max_folders: usize,
    pub max_files: usize,
}

impl Default for ExpandLimits {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_folders: 500,
            max_files: 10_000,
        }
    }
}

/// A file an address stands for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrabbedFile {
    pub url: String,
    /// Below the package folder, `/` between folders.
    pub path: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub sha256: Option<String>,
    /// A cookie the site wants with the download.
    #[serde(default)]
    pub cookie: Option<String>,
}

/// One entry of a ZIP on a server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZipListing {
    pub index: usize,
    pub name: String,
    pub size: u64,
    pub compressed: u64,
    pub is_dir: bool,
    pub encrypted: bool,
    /// Read in process (stored or Deflate, no AES).
    pub supported: bool,
}

/// A package a page sent to Click'n'Load.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClickNLoadPackage {
    pub name: String,
    pub links: Vec<String>,
    /// The page that sent it (its `Origin` or `source` field).
    pub source: String,
    #[serde(default)]
    pub passwords: Vec<String>,
}
