// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Video jobs and helper programs between the core and `zendia-download-server`.

use super::options::VideoOptions;
use serde::{Deserialize, Serialize};

/// A cookie from the browser for the page's site, for one yt-dlp run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookieSpec {
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub expires: u64,
    pub name: String,
    pub value: String,
    pub include_subdomains: bool,
}

/// A video to download.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoJob {
    pub url: String,
    /// yt-dlp's format selector (from a pick or the format table).
    pub selector: String,
    /// Convert the sound to this format.
    #[serde(default)]
    pub extract_audio: Option<String>,
    pub options: VideoOptions,
    pub folder: String,
    #[serde(default)]
    pub cookies: Vec<CookieSpec>,
    /// Let Zendia's engine fetch the streams (otherwise yt-dlp downloads).
    #[serde(default = "yes")]
    pub use_engine: bool,
    /// Connections for a file format, and fragments fetched at once for HLS and DASH (Settings' default; 0: 8).
    #[serde(default)]
    pub connections: u32,
}

fn yes() -> bool {
    true
}

/// A gallery of pictures through gallery-dl.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GalleryJob {
    pub url: String,
    /// The folder the gallery's own folder goes in.
    pub folder: String,
    /// The gallery's folder name.
    pub name: String,
    /// The first this many files the site lists (most sites: the newest); none for all.
    pub limit: Option<u32>,
    pub cookies: Vec<CookieSpec>,
}

/// A helper program as the server sees it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelperState {
    /// `yt-dlp`, `ffmpeg`, `deno`, `gallery-dl`, `7-zip`; for the JavaScript runtime, the runtime's name.
    pub name: String,
    pub path: Option<String>,
    /// `own`, `managed` or `system`.
    pub source: Option<String>,
    pub version: Option<String>,
    /// The version Zendia would install.
    pub pinned: Option<String>,
    /// A newer version found by an update check.
    pub latest: Option<String>,
    /// A version to go back to.
    pub previous: Option<String>,
}
