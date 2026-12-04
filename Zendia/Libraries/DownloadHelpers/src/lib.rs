// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The programs video and gallery downloads use (yt-dlp, ffmpeg and ffprobe, a JavaScript runtime, gallery-dl):
//! the pinned manifest, verifying downloads of them, where they are installed, finding them, and the yt-dlp side of
//! a video download (reading what it resolves, picking formats, building its arguments, reading its progress).

pub mod cookies;
pub mod detect;
pub mod ffmpeg;
pub mod layout;
pub mod manifest;
pub mod progress;
pub mod runner;
pub mod verify;
pub mod ytdlp;

pub use zendia_download_protocol::video::{choices, info, options};
