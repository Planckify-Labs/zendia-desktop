// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The add download dialog's state and the General download preferences it follows.

use super::categories::{Category, DuplicatePolicy, built_in_categories};
use super::finish::FinishActions;
use crate::model::DownloadId;
use serde::{Deserialize, Serialize};

/// Which tab of the add dialog is open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddMode {
    /// One address, probed first.
    #[default]
    Single,
    /// A pattern such as `https://x/img[001-120].jpg`.
    Batch,
    /// Every address found in pasted text or a file.
    List,
}

/// When a new download starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "when", rename_all = "snake_case")]
pub enum StartWhen {
    #[default]
    Now,
    /// Into the "Download later" queue.
    Later,
    /// Into a queue, which starts it when its turn comes.
    Queue { id: String },
}

/// What the server said about the address, shown in the info step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProbeInfo {
    pub final_url: String,
    pub filename: String,
    pub total_bytes: Option<u64>,
    pub mime_type: Option<String>,
    pub accepts_ranges: bool,
    pub server_ip: Option<String>,
    #[serde(default)]
    pub server_country: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum AddPhase {
    /// Typing an address, pattern or list.
    Editing,
    /// The server is being asked about the address.
    Probing,
    /// The info step: name, size, type, category, folder, server.
    Info { probe: ProbeInfo },
    /// The server could not be reached or refused; the download can still be added.
    ProbeFailed { message: String },
    /// The address is already in the list; the person chooses.
    Duplicate {
        existing: DownloadId,
        existing_name: String,
        finished: bool,
    },
}

/// The add dialog, owned by the core.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddDialogState {
    pub request_id: u64,
    pub mode: AddMode,
    /// The address (Single), the pattern (Batch) or the text (List).
    pub input: String,
    pub phase: AddPhase,
    /// The folder the files go to; follows the category until the person picks one.
    pub folder: String,
    pub category: Option<String>,
    /// Addresses the pattern or list gives, for the preview.
    #[serde(default)]
    pub expanded: Vec<String>,
    /// Why the pattern or list gives nothing.
    #[serde(default)]
    pub problem: Option<String>,
}

/// Watching the clipboard for copied links of chosen types (off by default).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardWatch {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "watched")]
    pub extensions: Vec<String>,
}

fn watched() -> Vec<String> {
    [
        "zip", "rar", "7z", "iso", "exe", "msi", "dmg", "deb", "rpm", "mp4", "mkv", "mp3", "flac", "pdf", "torrent",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

impl Default for ClipboardWatch {
    fn default() -> Self {
        Self {
            enabled: false,
            extensions: watched(),
        }
    }
}

impl ClipboardWatch {
    /// Whether copied `text` is a link worth offering.
    pub fn wants(&self, text: &str) -> Option<String> {
        if !self.enabled {
            return None;
        }
        let link = super::batch::extract_links(text).into_iter().next()?;
        if link.starts_with("magnet:") {
            return Some(link);
        }
        let path = link.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
        self.extensions
            .iter()
            .any(|e| path.ends_with(&format!(".{}", e.to_ascii_lowercase())))
            .then_some(link)
    }
}

/// Settings -> Downloads -> General, File types and Notifications.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GeneralPrefs {
    #[serde(default)]
    pub duplicate_policy: DuplicatePolicy,
    #[serde(default = "FinishActions::standard")]
    pub finish_defaults: FinishActions,
    #[serde(default)]
    pub clipboard: ClipboardWatch,
    /// Record where a file came from on it (Linux `user.xdg.origin.url`).
    #[serde(default = "yes")]
    pub mark_of_the_web: bool,
    /// Keep notifications while a window is full screen and show them after.
    #[serde(default = "yes")]
    pub hold_notifications_in_fullscreen: bool,
    /// Toasts when a download starts with the library closed.
    #[serde(default = "yes")]
    pub toast_on_start: bool,
    #[serde(default = "built_in_categories")]
    pub categories: Vec<Category>,
    /// Sort new downloads into a folder per category (`Video`, `Music`, `Documents`, …; playlists, galleries and
    /// torrents into folders of their own) rather than all into the main folder.
    #[serde(default = "yes")]
    pub sort_into_folders: bool,
    /// Show progress on the taskbar or dock.
    #[serde(default = "yes")]
    pub taskbar_progress: bool,
    /// Listen for Click'n'Load packages on 127.0.0.1:9666 (each one is asked about).
    #[serde(default)]
    pub click_n_load: bool,
}

fn yes() -> bool {
    true
}

impl GeneralPrefs {
    /// The categories with the folders they save to (see [`super::categories::with_folders`]).
    pub fn folder_categories(&self) -> Vec<Category> {
        super::categories::with_folders(&self.categories, self.sort_into_folders)
    }
}

impl Default for GeneralPrefs {
    fn default() -> Self {
        Self {
            duplicate_policy: DuplicatePolicy::Ask,
            finish_defaults: FinishActions::standard(),
            clipboard: ClipboardWatch::default(),
            mark_of_the_web: true,
            hold_notifications_in_fullscreen: true,
            toast_on_start: true,
            categories: built_in_categories(),
            sort_into_folders: true,
            taskbar_progress: true,
            click_n_load: false,
        }
    }
}

/// What the properties sheet changes. Unset parts stay as they are.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadProperties {
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub finish: Option<FinishActions>,
}

/// A notification waiting for full screen to end.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldNotification {
    pub title: String,
    pub body: String,
    pub download_id: Option<u64>,
}

/// A computer action counting down after a queue finished; it can be cancelled until `at_unix`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPowerAction {
    pub action: super::scheduler::WhenDone,
    pub queue_name: String,
    pub at_unix: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clipboard_watcher_offers_watched_types_only() {
        let mut watch = ClipboardWatch::default();
        assert_eq!(watch.wants("https://x.example/a.zip"), None, "off by default");
        watch.enabled = true;
        assert_eq!(
            watch.wants("look: https://x.example/a.ZIP?token=1").as_deref(),
            Some("https://x.example/a.ZIP?token=1")
        );
        assert_eq!(watch.wants("https://x.example/page.html"), None);
        assert!(watch.wants("magnet:?xt=urn:btih:abc").is_some());
        assert_eq!(watch.wants("no links here"), None);
    }
}
