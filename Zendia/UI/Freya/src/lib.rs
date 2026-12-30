/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Shared library for Zendia's Freya UI, used by both the `zendia` browser binary and the standalone
//! `zendia-gallery` component viewer.

#[macro_use]
extern crate zendia_print;

pub mod agents;
pub mod aria2;
pub mod browser;
pub mod captcha_shot;
pub mod clipboard_read;
pub mod clipboard_write;
pub mod devtools_client;
pub mod devtools_network;
pub mod dictation;
pub mod downloads;
pub mod extension_bookmarks;
pub mod extension_notifications;
pub mod extensions;
pub mod frames;
pub mod gallery;
pub mod hub;
pub mod hub_adapter;
pub mod idle_memory;
pub mod input;
pub mod page_a11y;
pub mod page_style;
pub mod passwords;
pub mod perf;
pub mod print;
pub mod profile_windows;
#[cfg(target_os = "linux")]
pub mod read_ahead;
pub mod runtime;
pub mod save_page;
pub mod settings;
pub mod setup_handoff;
pub mod single_instance;
pub mod sync_adapter;
pub mod torrents;
pub mod ublock;
pub mod ui;
pub mod updater;
pub mod webchat_ask;
pub mod widevine;

/// Appends a timestamped fatal/crash diagnostic entry to `$XDG_STATE_HOME/zendia/crash.log` (Linux/Unix)
/// or `%LOCALAPPDATA%\Zendia\startup-error.log` (Windows) so unexpected exits leave an actionable trail.
pub fn log_crash_event(title: &str, detail: &str) {
    use std::io::Write;
    let log_path = {
        #[cfg(windows)]
        {
            std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("Zendia")
                .join("startup-error.log")
        }
        #[cfg(not(windows))]
        {
            let base = std::env::var_os("XDG_STATE_HOME")
                .filter(|v| !v.is_empty())
                .map(std::path::PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|v| !v.is_empty())
                        .map(|h| std::path::PathBuf::from(h).join(".local").join("state"))
                })
                .unwrap_or_else(std::env::temp_dir);
            base.join("zendia").join("crash.log")
        }
    };
    if let Some(parent) = log_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
        let _ = writeln!(file, "[{ts} pid={}] {title}: {detail}", std::process::id());
    }
}
