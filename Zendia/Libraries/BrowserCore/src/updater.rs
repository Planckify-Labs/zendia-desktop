/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Cross-platform application updater behind one [`UpdateBackend`] interface, matching the old Zendia's
//! (`zen-about.js`, `zen-about.ftl`, `ZenUpdates.mjs`, Firefox 160 `AppUpdater`/`UpdateService`) check interval,
//! state machine, prompt texts, post-update notification, and atomic restart flow.
//!
//! Linux backends (local `~/.local/opt/zendia` install and AppImage) are implemented here; Flatpak and system packages
//! (DEB/RPM) report OS-managed updates; macOS and Windows plug into the same [`UpdateBackend`] trait.

use crate::menus::AboutUpdateStatus;
use crate::model::{NotificationId, SidebarNotification, SidebarNotificationLink};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::sync::Arc;
use std::time::Duration;

/// Default automatic update check interval: 12 hours (`app.update.interval = 43200`).
pub const DEFAULT_CHECK_INTERVAL_SECS: u64 = 43_200;

/// Delay before the first automatic update check after startup: 30 seconds (`app.update.timerFirstInterval = 30000`).
pub const FIRST_CHECK_DELAY_SECS: u64 = 30;

/// Minimum time `Checking for updates…` stays visible in About (`kCheckingMinDisplayMs = 1500` in `zen-about.js`).
pub const CHECKING_MIN_DISPLAY_MS: u64 = 1_500;

/// Wait time before reminding with a prominent update prompt: 192 hours (`app.update.promptWaitTime = 691200`).
pub const PROMPT_WAIT_TIME_SECS: u64 = 691_200;

/// Auto-hide timeout for the post-update sidebar notification (`ZEN_UPDATE_NOTIFICATION_TIMEOUT_MS = 15000`).
pub const UPDATED_NOTIFICATION_AUTO_HIDE_MS: u64 = 15_000;

/// Maximum accepted update feed JSON size (4 MiB).
pub const MAX_FEED_BYTES: usize = 4 * 1024 * 1024;

/// Maximum accepted update archive/AppImage size (2 GiB).
pub const MAX_PACKAGE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Fallback download page URL when automatic installation is unavailable or fails.
pub const DEFAULT_MANUAL_DOWNLOAD_URL: &str = "https://github.com/Planckify-Labs/zendia-desktop/releases";

/// Fallback release notes URL ("What's new in Zendia").
pub const DEFAULT_RELEASE_NOTES_URL: &str = "https://github.com/Planckify-Labs/zendia-desktop/releases";

/// Per-profile state file storing `zen.updates.last-version` and the last check timestamp.
pub const PROFILE_UPDATE_STATE_FILE: &str = "update-state.json";

/// How this Zendia copy is installed on the operating system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// Local user installation (e.g. `~/.local/opt/zendia` with launcher `<dir>/zendia`).
    LinuxLocalInstall {
        install_dir: PathBuf,
        launcher_path: PathBuf,
    },
    /// Relocatable Linux AppImage (`$APPIMAGE`).
    LinuxAppImage { appimage_path: PathBuf },
    /// Flatpak sandbox (`/.flatpak-info`); updates are handled by Flatpak.
    LinuxFlatpak,
    /// Distro package (DEB/RPM); updates are handled by the system package manager.
    LinuxSystemPackage { format: String },
    /// Future macOS `.app` bundle backend.
    MacOsApp { bundle_path: PathBuf },
    /// Future Windows installer backend.
    WindowsInstall { install_dir: PathBuf },
    /// Development / source checkout build (`Zendia/target/release`).
    SourceBuild,
}

impl InstallKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::LinuxLocalInstall { .. } => "Local installation",
            Self::LinuxAppImage { .. } => "AppImage",
            Self::LinuxFlatpak => "Flatpak",
            Self::LinuxSystemPackage { .. } => "System package",
            Self::MacOsApp { .. } => "macOS application",
            Self::WindowsInstall { .. } => "Windows installation",
            Self::SourceBuild => "Development build",
        }
    }

    /// True when the OS / store handles updates instead of Zendia's self-updater.
    pub fn is_managed_by_os(&self) -> bool {
        matches!(self, Self::LinuxFlatpak | Self::LinuxSystemPackage { .. })
    }

    /// True when this installation can download, stage, and apply updates in place.
    pub fn supports_self_update(&self) -> bool {
        matches!(
            self,
            Self::LinuxLocalInstall { .. }
                | Self::LinuxAppImage { .. }
                | Self::MacOsApp { .. }
                | Self::WindowsInstall { .. }
        )
    }

    /// Feed package lookup keys in priority order for this install kind and CPU architecture.
    pub fn package_keys(&self) -> Vec<String> {
        let arch = current_arch_name();
        match self {
            Self::LinuxLocalInstall { .. } => vec![format!("linux-{arch}-local"), "linux-local".to_string()],
            Self::LinuxAppImage { .. } => vec![format!("linux-{arch}-appimage"), "linux-appimage".to_string()],
            Self::MacOsApp { .. } => vec![format!("macos-{arch}"), "macos".to_string()],
            // NB: Zendia 0.1 looks for `windows-<arch>`, and 0.2.0 to 0.2.3 for `windows-<arch>-setup`, whose setup they
            //     never manage to start. Without those keys in the feed, they send people to the download page.
            Self::WindowsInstall { .. } => vec![format!("windows-{arch}-installer")],
            _ => Vec::new(),
        }
    }
}

pub fn current_arch_name() -> &'static str {
    #[cfg(target_arch = "x86_64")]
    {
        "x86_64"
    }
    #[cfg(target_arch = "aarch64")]
    {
        "aarch64"
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        std::env::consts::ARCH
    }
}

fn default_true() -> bool {
    true
}

/// Downloadable package metadata in an update feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePackageArtifact {
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// JSON update feed served by the update channel (or a local test server).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateFeed {
    pub version: String,
    #[serde(default)]
    pub build_id: Option<String>,
    #[serde(default)]
    pub published: Option<String>,
    #[serde(default)]
    pub release_notes_url: Option<String>,
    #[serde(default)]
    pub details_url: Option<String>,
    #[serde(default)]
    pub manual_download_url: Option<String>,
    #[serde(default = "default_true")]
    pub supported: bool,
    #[serde(default)]
    pub packages: BTreeMap<String, UpdatePackageArtifact>,
}

/// Resolved release matched to the current platform and installation kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvailableRelease {
    pub version: String,
    pub build_id: Option<String>,
    pub release_notes_url: String,
    pub details_url: Option<String>,
    pub manual_download_url: String,
    pub supported: bool,
    pub artifact: Option<UpdatePackageArtifact>,
}

impl AvailableRelease {
    /// Display string matching `zen-about.js` (`#updateVersion`): rolling twilight builds (`"t"`) append `(YYYY-MM-DD)`.
    pub fn display_version(&self) -> String {
        if is_rolling_version(&self.version)
            && let Some(build_id) = &self.build_id
            && let Some(date) = format_build_date(build_id)
        {
            return format!("{} ({date})", self.version);
        }
        self.version.clone()
    }
}

/// Artifact downloaded and verified on disk, ready to be staged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub release: AvailableRelease,
    pub download_path: PathBuf,
    pub sha256: String,
    pub bytes_downloaded: u64,
}

/// Update fully staged on disk and ready for atomic swap + restart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedInstall {
    pub version: String,
    pub release_notes_url: String,
    pub staged_path: PathBuf,
    pub target_path: PathBuf,
    pub is_directory_swap: bool,
}

/// Executable and arguments to launch immediately after shutting down the current browser instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelaunchSpec {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub updated_to_version: String,
    /// On Windows, the setup of the new version. It runs *after* the current browser and Hub processes exit, so that
    /// locked files in `bin\` are replaced cleanly before `executable` is relaunched.
    pub windows_setup: Option<PathBuf>,
}

/// What the setup of a new version is started with: it installs once this browser (`pid`) has ended, then opens
/// Zendia again, the new one or `executable` if nothing could be installed. `args` are Zendia's own.
///
/// NB: The setup does all of this itself. 0.2.0 to 0.2.3 had a PowerShell script do it, started without a console,
///     where PowerShell never gets as far as running a script: "Update and restart" only closed the browser.
pub fn windows_update_args(pid: u32, executable: &Path, args: &[String]) -> Vec<OsString> {
    let pid = pid.to_string();
    let mut all: Vec<OsString> = ["--quiet", "--after", &pid, "--reopen"].map(OsString::from).to_vec();
    all.push(executable.as_os_str().to_owned());
    all.push("--".into());
    all.extend(args.iter().map(OsString::from));
    all
}

/// Removes what an earlier update downloaded into `dir`, 190 MB a file. Nothing reads it again: what is ready to
/// install is only known until the browser ends, and a download starts from the beginning.
pub fn remove_old_downloads(dir: &Path) {
    let updates = dir.join("updates");
    if updates.exists() {
        let _ = fs::remove_dir_all(updates);
    }
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name
            .to_str()
            .is_some_and(|name| name.starts_with("Zendia-") && name.ends_with("-setup.exe"))
        {
            // One that is still running stays until the next start.
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Non-fatal update operation error mapped onto Firefox/old-Zendia's `zen-about.ftl` messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateError {
    CheckFailed(String),
    DownloadFailed(String),
    VerificationFailed(String),
    StageFailed(String),
    ApplyFailed(String),
    PolicyDisabled,
    OtherInstanceUpdating,
    UnsupportedSystem { details_url: Option<String> },
    ManagedByOs,
    ManualUpdateRequired { version: String, url: String },
}

impl UpdateError {
    /// Converts this error into the exact [`AboutUpdateStatus`] rendered in About Zendia and Settings.
    pub fn to_about_status(&self) -> AboutUpdateStatus {
        match self {
            Self::CheckFailed(_) => AboutUpdateStatus::Failed {
                message: "Could not check for updates".to_string(),
                retryable: true,
            },
            Self::DownloadFailed(_) | Self::VerificationFailed(_) => AboutUpdateStatus::Failed {
                message: "The update could not be downloaded".to_string(),
                retryable: false,
            },
            Self::StageFailed(_) | Self::ApplyFailed(_) => AboutUpdateStatus::Failed {
                message: "Updates are unavailable because of an internal error".to_string(),
                retryable: false,
            },
            Self::PolicyDisabled => AboutUpdateStatus::Blocked {
                message: "Updates are disabled by your organization".to_string(),
                learn_more_url: None,
            },
            Self::OtherInstanceUpdating => AboutUpdateStatus::Blocked {
                message: "Zendia is being updated by another instance".to_string(),
                learn_more_url: None,
            },
            Self::UnsupportedSystem { details_url } => AboutUpdateStatus::Blocked {
                message: "This system can no longer receive updates".to_string(),
                learn_more_url: details_url.clone(),
            },
            Self::ManagedByOs => AboutUpdateStatus::Blocked {
                message: "Updates are managed by your operating system".to_string(),
                learn_more_url: None,
            },
            Self::ManualUpdateRequired { .. } => AboutUpdateStatus::Failed {
                message: "A new version is available on the download page".to_string(),
                retryable: false,
            },
        }
    }
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CheckFailed(msg) => write!(f, "Could not check for updates: {msg}"),
            Self::DownloadFailed(msg) => write!(f, "The update could not be downloaded: {msg}"),
            Self::VerificationFailed(msg) => write!(f, "The integrity of the update could not be verified: {msg}"),
            Self::StageFailed(msg) => write!(f, "Failed to prepare the update for installation: {msg}"),
            Self::ApplyFailed(msg) => write!(f, "Install failed: {msg}"),
            Self::PolicyDisabled => write!(f, "Updates are disabled by your organization"),
            Self::OtherInstanceUpdating => write!(f, "Zendia is being updated by another instance"),
            Self::UnsupportedSystem { .. } => write!(f, "This system can no longer receive updates"),
            Self::ManagedByOs => write!(f, "Updates are managed by your operating system"),
            Self::ManualUpdateRequired { version, .. } => {
                write!(f, "Zendia {version} is available on the download page")
            }
        }
    }
}

/// Active update notification prompt shown in the browser chrome and app menu (`appMenuNotifications.ftl`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatePromptKind {
    /// `"Update available"` / `"Download the latest version of Zendia."` — primary: `"Download"`.
    Available { version: String },
    /// `"Update available"` / `"Get the latest version of Zendia. Open tabs and windows will be restored."` —
    /// primary: `"Update and restart"`.
    ReadyForRestart { version: String },
    /// `"Update available"` / `"Zendia couldn't update automatically. Download the new version — you won't lose saved
    /// information or customizations."` — primary: `"Download"`.
    Manual { version: String, url: String },
    /// `"Unable to update"` / `"Your operating system isn't compatible with the latest version of Zendia."` —
    /// primary: `"Learn more"`.
    Unsupported { details_url: Option<String> },
}

impl UpdatePromptKind {
    pub fn title(&self) -> &'static str {
        match self {
            Self::Available { .. } | Self::ReadyForRestart { .. } | Self::Manual { .. } => "Update available",
            Self::Unsupported { .. } => "Unable to update",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            Self::Available { .. } => "Download the latest version of Zendia.",
            Self::ReadyForRestart { .. } => "Get the latest version of Zendia. Open tabs and windows will be restored.",
            Self::Manual { .. } => {
                "Zendia couldn't update automatically. Download the new version — you won't lose saved information or customizations."
            }
            Self::Unsupported { .. } => "Your operating system isn't compatible with the latest version of Zendia.",
        }
    }

    pub fn primary_button_label(&self) -> Option<&'static str> {
        match self {
            Self::Available { .. } | Self::Manual { .. } => Some("Download"),
            Self::ReadyForRestart { .. } => Some("Update and restart"),
            Self::Unsupported { details_url } => details_url.as_ref().map(|_| "Learn more"),
        }
    }

    pub fn secondary_button_label(&self) -> &'static str {
        "Dismiss"
    }

    /// Banner label matching Firefox's `appmenu.ftl` (`appmenuitem-banner-update-*`).
    pub fn app_menu_banner_label(&self) -> &'static str {
        match self {
            Self::Available { .. } | Self::Manual { .. } => "Update available — download now",
            Self::ReadyForRestart { .. } => "Update available — restart now",
            Self::Unsupported { .. } => "Unable to update — system incompatible",
        }
    }
}

/// Core-owned updater state exposed in [`BrowserModel`](crate::model::BrowserModel).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdaterState {
    pub install_kind_label: String,
    pub managed_by_os: bool,
    pub current_version: String,
    pub available_version: Option<String>,
    pub release_notes_url: Option<String>,
    pub manual_download_url: String,
    pub last_checked_unix: Option<u64>,
    pub prompt: Option<UpdatePromptKind>,
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self {
            install_kind_label: InstallKind::SourceBuild.label().to_string(),
            managed_by_os: false,
            current_version: current_app_version(),
            available_version: None,
            release_notes_url: None,
            manual_download_url: DEFAULT_MANUAL_DOWNLOAD_URL.to_string(),
            last_checked_unix: None,
            prompt: None,
        }
    }
}

/// Returns the current application version (with `$ZENDIA_APP_VERSION` override for tests).
pub fn current_app_version() -> String {
    std::env::var("ZENDIA_APP_VERSION")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Returns the configured update check interval in seconds (`$ZENDIA_UPDATE_CHECK_INTERVAL_SECS` overrides the 12 h
/// Firefox default for tests).
pub fn update_check_interval_secs() -> u64 {
    std::env::var("ZENDIA_UPDATE_CHECK_INTERVAL_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_CHECK_INTERVAL_SECS)
}

/// Returns whether a version string is a rolling Twilight build (`zen-about.js:65`: `version.includes("t")`).
pub fn is_rolling_version(version: &str) -> bool {
    version.contains('t')
}

/// Formats a `YYYYMMDDhhmmss` build ID as `YYYY-MM-DD` (`zen-about.js:73`).
pub fn format_build_date(build_id: &str) -> Option<String> {
    if build_id.len() < 8 || !build_id[..8].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("{}-{}-{}", &build_id[0..4], &build_id[4..6], &build_id[6..8]))
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ParsedVersion {
    nums: Vec<u64>,
    /// Pre-release rank: alpha=1, beta=2, rc=3, rolling=4, stable=5.
    channel_rank: u8,
    pre_num: u64,
}

fn parse_version(raw: &str) -> Option<ParsedVersion> {
    let s = raw.trim().trim_start_matches('v');
    if s.is_empty() {
        return None;
    }
    // Split off optional trailing channel suffix (e.g. "0.2.0b", "0.2.0-rc1", "1.25t").
    let (core_part, suffix) = if let Some((base, pre)) = s.split_once('-') {
        (base, pre)
    } else {
        let split_at = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
        (&s[..split_at], &s[split_at..])
    };
    let mut nums = Vec::new();
    for seg in core_part.split('.') {
        if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        nums.push(seg.parse::<u64>().ok()?);
    }
    if nums.is_empty() {
        return None;
    }
    while nums.len() < 3 {
        nums.push(0);
    }
    let suffix_lower = suffix.to_ascii_lowercase();
    let (channel_rank, pre_num) = if suffix_lower.is_empty() {
        (5, 0)
    } else if let Some(rest) = suffix_lower.strip_prefix("rc") {
        (3, rest.parse::<u64>().unwrap_or(0))
    } else if let Some(rest) = suffix_lower.strip_prefix('b') {
        (2, rest.parse::<u64>().unwrap_or(0))
    } else if let Some(rest) = suffix_lower.strip_prefix('a') {
        (1, rest.parse::<u64>().unwrap_or(0))
    } else if suffix_lower == "t" {
        (4, 0)
    } else {
        (0, 0)
    };
    Some(ParsedVersion {
        nums,
        channel_rank,
        pre_num,
    })
}

/// Returns true when `candidate` is strictly newer than `current` (supporting semver + `b`/`t`/`rc` suffixes).
pub fn is_newer_version(candidate: &str, current: &str) -> bool {
    let (Some(cand), Some(curr)) = (parse_version(candidate), parse_version(current)) else {
        return false;
    };
    cand > curr
}

/// Formats download transfer totals like Firefox's `DownloadUtils.getTransferTotal` (e.g. `"12.3 of 90.1 MB"`).
pub fn format_transfer_total(downloaded: u64, total: Option<u64>) -> String {
    fn split_unit(bytes: u64) -> (f64, &'static str) {
        const KB: f64 = 1024.0;
        const MB: f64 = 1024.0 * 1024.0;
        const GB: f64 = 1024.0 * 1024.0 * 1024.0;
        let b = bytes as f64;
        if b >= GB {
            (b / GB, "GB")
        } else if b >= MB {
            (b / MB, "MB")
        } else if b >= KB {
            (b / KB, "KB")
        } else {
            (b, "bytes")
        }
    }

    match total.filter(|&t| t > 0) {
        Some(total_bytes) => {
            let (d_val, d_unit) = split_unit(downloaded);
            let (t_val, t_unit) = split_unit(total_bytes);
            if d_unit == t_unit {
                if d_unit == "bytes" {
                    format!("{downloaded} of {total_bytes} bytes")
                } else {
                    format!("{d_val:.1} of {t_val:.1} {t_unit}")
                }
            } else if d_unit == "bytes" {
                format!("{downloaded} bytes of {t_val:.1} {t_unit}")
            } else {
                format!("{d_val:.1} {d_unit} of {t_val:.1} {t_unit}")
            }
        }
        None => {
            let (d_val, d_unit) = split_unit(downloaded);
            if d_unit == "bytes" {
                format!("{downloaded} bytes")
            } else {
                format!("{d_val:.1} {d_unit}")
            }
        }
    }
}

/// Per-profile persisted update state (`zen.updates.last-version` + last automatic check time).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfileUpdateState {
    pub last_version: String,
    pub last_check_unix: Option<u64>,
    pub pending_release_notes_url: Option<String>,
}

impl ProfileUpdateState {
    pub fn load(profile_dir: &Path) -> Self {
        let path = profile_dir.join(PROFILE_UPDATE_STATE_FILE);
        fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, profile_dir: &Path) -> Result<(), String> {
        fs::create_dir_all(profile_dir).map_err(|e| e.to_string())?;
        let path = profile_dir.join(PROFILE_UPDATE_STATE_FILE);
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, text).map_err(|e| e.to_string())?;
        fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }
}

/// Checks whether the browser version changed since the last launch in this profile (`ZenUpdates.mjs`), updating
/// `last_version` and returning the `"Update Complete!"` sidebar notification when appropriate.
pub fn evaluate_post_update_notification(
    profile_dir: &Path,
    current_version: &str,
    show_update_notification: bool,
    simulated_previous_version: Option<&str>,
) -> Option<SidebarNotification> {
    let mut state = ProfileUpdateState::load(profile_dir);
    let previous = simulated_previous_version
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| state.last_version.clone());

    let release_notes = state
        .pending_release_notes_url
        .take()
        .unwrap_or_else(|| DEFAULT_RELEASE_NOTES_URL.to_string());
    state.last_version = current_version.to_string();
    let _ = state.save(profile_dir);

    if previous.is_empty() || previous == current_version || !show_update_notification {
        return None;
    }

    Some(build_update_complete_notification(&release_notes))
}

/// Builds the `"Update Complete!"` sidebar notification matching `ZenUpdates.mjs` and `zen-general.ftl`.
pub fn build_update_complete_notification(release_notes_url: &str) -> SidebarNotification {
    SidebarNotification {
        id: NotificationId(1001),
        heading: "Update Complete!".to_string(),
        links: vec![
            SidebarNotificationLink {
                label: "What's new in Zendia".to_string(),
                icon: "whats-new".to_string(),
                url: Some(release_notes_url.to_string()),
                command: None,
                special: true,
            },
            SidebarNotificationLink {
                label: "Support Zendia".to_string(),
                icon: "donate".to_string(),
                url: Some("https://github.com/sponsors/Planckify-Labs".to_string()),
                command: None,
                special: false,
            },
            SidebarNotificationLink {
                label: "Something broke?".to_string(),
                icon: "warning".to_string(),
                url: Some("https://github.com/Planckify-Labs/zendia-desktop/issues".to_string()),
                command: None,
                special: false,
            },
        ],
        auto_hide_ms: Some(UPDATED_NOTIFICATION_AUTO_HIDE_MS),
    }
}

/// Returns whether an automatic background update check is due given `last_check_unix`, `now_unix`, and `interval_secs`.
pub fn is_check_due(last_check_unix: Option<u64>, now_unix: u64, interval_secs: u64) -> bool {
    let Some(last) = last_check_unix else {
        return true;
    };
    now_unix.saturating_sub(last) >= interval_secs
}

/// Cross-platform OS interface for checking, downloading, staging, and applying browser updates.
///
/// Linux implements both local installs (`~/.local/opt/zendia`) and AppImage self-updates behind this trait; macOS and
/// Windows plug in without changing browser core or Freya UI code.
pub trait UpdateBackend: Send + Sync {
    fn install_kind(&self) -> InstallKind;
    fn current_version(&self) -> String;
    fn feed_url(&self) -> Option<String>;
    fn is_disabled_by_policy(&self) -> bool;
    fn is_other_instance_updating(&self) -> bool;

    /// Fetches and parses the update feed JSON.
    fn fetch_feed(&self, url: &str) -> Result<UpdateFeed, UpdateError>;

    /// Downloads the package artifact to `staging_dir`, reporting `(downloaded_bytes, total_bytes)`, and verifies its
    /// SHA-256 digest.
    fn download_update(
        &self,
        release: &AvailableRelease,
        staging_dir: &Path,
        on_progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<StagedUpdate, UpdateError>;

    /// Stages a verified download so it can be atomically swapped into place on restart.
    fn stage_update(&self, staged: &StagedUpdate) -> Result<PreparedInstall, UpdateError>;

    /// Atomically applies a prepared update and returns the relaunch command for the new version.
    fn apply_prepared(&self, prepared: &PreparedInstall, relaunch_args: &[String])
    -> Result<RelaunchSpec, UpdateError>;
}

/// Optional custom HTTPS/HTTP downloader hook plugged in by `UI/Freya` (for `https://` via `zendia_site_security`).
pub type CustomHttpGet = Arc<dyn Fn(&str, usize) -> Result<Vec<u8>, String> + Send + Sync>;

/// Linux updater backend supporting both local installs (`~/.local/opt/zendia`) and AppImages.
pub struct LinuxUpdateBackend {
    install_kind: InstallKind,
    current_version: String,
    feed_url: Option<String>,
    policy_path: Option<PathBuf>,
    lock_dir: PathBuf,
    https_fetcher: Option<CustomHttpGet>,
}

impl LinuxUpdateBackend {
    /// Constructs the Linux backend from the running process environment and executable location.
    pub fn from_env(https_fetcher: Option<CustomHttpGet>) -> Self {
        let install_kind = detect_linux_install_kind();
        let current_version = current_app_version();
        let feed_url = detect_update_feed_url(&install_kind);
        let policy_path = detect_policy_path(&install_kind);
        let lock_dir = match &install_kind {
            InstallKind::LinuxLocalInstall { install_dir, .. } => install_dir.clone(),
            InstallKind::LinuxAppImage { appimage_path } => appimage_path
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(std::env::temp_dir),
            _ => crate::profiles::active_profile_dir().unwrap_or_else(std::env::temp_dir),
        };
        Self {
            install_kind,
            current_version,
            feed_url,
            policy_path,
            lock_dir,
            https_fetcher,
        }
    }

    /// Explicit constructor for deterministic unit and integration tests (never touches real system paths).
    pub fn for_testing(
        install_kind: InstallKind,
        current_version: impl Into<String>,
        feed_url: Option<String>,
        policy_path: Option<PathBuf>,
        lock_dir: PathBuf,
    ) -> Self {
        Self {
            install_kind,
            current_version: current_version.into(),
            feed_url,
            policy_path,
            lock_dir,
            https_fetcher: None,
        }
    }

    fn lock_file_path(&self) -> PathBuf {
        self.lock_dir.join(".zendia-update.lock")
    }
}

/// Resolves the matched [`AvailableRelease`] from an [`UpdateFeed`] for `install_kind`.
pub fn resolve_release_from_feed(feed: &UpdateFeed, install_kind: &InstallKind) -> AvailableRelease {
    let artifact = install_kind
        .package_keys()
        .into_iter()
        .find_map(|key| feed.packages.get(&key).cloned());
    let release_notes_url = feed
        .release_notes_url
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_RELEASE_NOTES_URL.to_string());
    let manual_download_url = feed
        .manual_download_url
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MANUAL_DOWNLOAD_URL.to_string());
    AvailableRelease {
        version: feed.version.clone(),
        build_id: feed.build_id.clone(),
        release_notes_url,
        details_url: feed.details_url.clone(),
        manual_download_url,
        supported: feed.supported,
        artifact,
    }
}

/// Checks whether a `policies.json` file disables application updates (`DisableAppUpdate: true`).
pub fn policy_disables_updates(path: &Path) -> bool {
    let Ok(raw) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return false;
    };
    val.get("policies")
        .and_then(|p| p.get("DisableAppUpdate"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Detects the current Linux installation kind from environment overrides, `/.flatpak-info`, `$APPIMAGE`, and
/// `<prefix>/share/Lagom/package-format`.
pub fn detect_linux_install_kind() -> InstallKind {
    if let Ok(override_kind) = std::env::var("ZENDIA_UPDATE_KIND") {
        match override_kind.trim().to_ascii_lowercase().as_str() {
            "flatpak" => return InstallKind::LinuxFlatpak,
            "deb" => {
                return InstallKind::LinuxSystemPackage {
                    format: "DEB".to_string(),
                };
            }
            "rpm" => {
                return InstallKind::LinuxSystemPackage {
                    format: "RPM".to_string(),
                };
            }
            "appimage" => {
                if let Ok(path) = std::env::var("ZENDIA_APPIMAGE_PATH").or_else(|_| std::env::var("APPIMAGE"))
                    && !path.trim().is_empty()
                {
                    return InstallKind::LinuxAppImage {
                        appimage_path: PathBuf::from(path),
                    };
                }
            }
            "local-install" | "local" => {
                if let Ok(dir) = std::env::var("ZENDIA_INSTALL_DIR")
                    && !dir.trim().is_empty()
                {
                    let install_dir = PathBuf::from(dir);
                    let launcher_path = install_dir.join("zendia");
                    return InstallKind::LinuxLocalInstall {
                        install_dir,
                        launcher_path,
                    };
                }
            }
            "macos-app" | "macos" => {
                if let Ok(dir) = std::env::var("ZENDIA_INSTALL_DIR")
                    && !dir.trim().is_empty()
                {
                    return InstallKind::MacOsApp {
                        bundle_path: PathBuf::from(dir),
                    };
                }
            }
            "windows-install" | "windows" => {
                if let Ok(dir) = std::env::var("ZENDIA_INSTALL_DIR")
                    && !dir.trim().is_empty()
                {
                    return InstallKind::WindowsInstall {
                        install_dir: PathBuf::from(dir),
                    };
                }
            }
            "source" => return InstallKind::SourceBuild,
            _ => {}
        }
    }

    if Path::new("/.flatpak-info").exists() {
        return InstallKind::LinuxFlatpak;
    }

    if let Ok(appimage) = std::env::var("APPIMAGE")
        && !appimage.trim().is_empty()
    {
        return InstallKind::LinuxAppImage {
            appimage_path: PathBuf::from(appimage),
        };
    }

    if let Ok(dir) = std::env::var("ZENDIA_INSTALL_DIR")
        && !dir.trim().is_empty()
    {
        let install_dir = PathBuf::from(dir);
        let marker = install_dir.join("share/Lagom/package-format");
        if let Ok(fmt) = fs::read_to_string(&marker) {
            match fmt.trim() {
                "Flatpak" => return InstallKind::LinuxFlatpak,
                "DEB" => {
                    return InstallKind::LinuxSystemPackage {
                        format: "DEB".to_string(),
                    };
                }
                "RPM" => {
                    return InstallKind::LinuxSystemPackage {
                        format: "RPM".to_string(),
                    };
                }
                "LocalInstall" => {
                    return InstallKind::LinuxLocalInstall {
                        launcher_path: install_dir.join("zendia"),
                        install_dir,
                    };
                }
                _ => {}
            }
        }
        return InstallKind::LinuxLocalInstall {
            launcher_path: install_dir.join("zendia"),
            install_dir,
        };
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(detected) = detect_install_kind_for_exe(&exe)
    {
        return detected;
    }

    if let Ok(exe) = std::env::current_exe()
        && let Some(bin_dir) = exe.parent()
        && let Some(prefix) = bin_dir.parent()
    {
        let marker = prefix.join("share/Lagom/package-format");
        if let Ok(fmt) = fs::read_to_string(&marker) {
            match fmt.trim() {
                "LocalInstall" => {
                    return InstallKind::LinuxLocalInstall {
                        launcher_path: prefix.join("zendia"),
                        install_dir: prefix.to_path_buf(),
                    };
                }
                "AppImage" => {
                    return InstallKind::LinuxAppImage {
                        appimage_path: exe.clone(),
                    };
                }
                "Flatpak" => return InstallKind::LinuxFlatpak,
                "DEB" => {
                    return InstallKind::LinuxSystemPackage {
                        format: "DEB".to_string(),
                    };
                }
                "RPM" => {
                    return InstallKind::LinuxSystemPackage {
                        format: "RPM".to_string(),
                    };
                }
                "MacOsApp" => {
                    return InstallKind::MacOsApp {
                        bundle_path: prefix.to_path_buf(),
                    };
                }
                "WindowsInstall" => {
                    return InstallKind::WindowsInstall {
                        install_dir: prefix.to_path_buf(),
                    };
                }
                _ => {}
            }
        }
    }

    InstallKind::SourceBuild
}

/// Returns whether `kind` represents a local source/development checkout rather than a packaged release build.
pub fn is_development_install_kind(kind: &InstallKind) -> bool {
    matches!(kind, InstallKind::SourceBuild)
}

/// Returns `true` when running from a local source checkout (`InstallKind::SourceBuild`), and `false` in packaged
/// release builds (AppImage, DEB, RPM, Flatpak, local install, tarball, macOS `.app`, Windows installer).
pub fn is_development_build() -> bool {
    if std::env::var("ZENDIA_PACKAGE_FORMAT")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
    {
        return false;
    }
    is_development_install_kind(&detect_linux_install_kind())
}

/// Zendia's release server: the newest GitHub release of the desktop repository carries `update-feed.json`
/// (`Meta/zendia.py release-feed`). A build can name another (`ZENDIA_UPDATE_FEED_URL_DEFAULT` at build time).
pub const DEFAULT_UPDATE_FEED_URL: &str = match option_env!("ZENDIA_UPDATE_FEED_URL_DEFAULT") {
    Some(url) => url,
    None => "https://github.com/Planckify-Labs/zendia-desktop/releases/latest/download/update-feed.json",
};

fn detect_update_feed_url(install_kind: &InstallKind) -> Option<String> {
    if let Ok(url) = std::env::var("ZENDIA_UPDATE_FEED_URL") {
        let trimmed = url.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_string());
    }
    let feed_file = match install_kind {
        InstallKind::LinuxLocalInstall { install_dir, .. } | InstallKind::WindowsInstall { install_dir } => {
            Some(install_dir.join("share/Lagom/update-feed-url"))
        }
        InstallKind::MacOsApp { bundle_path } => {
            Some(bundle_path.join("Contents/Resources/share/Lagom/update-feed-url"))
        }
        _ => None,
    };
    if let Some(file) = feed_file
        && let Ok(raw) = fs::read_to_string(&file)
    {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    // Packages Zendia updates itself (AppImage, local install, macOS app, Windows MSI) use the release server;
    // the rest update with their package manager, and a source build doesn't update.
    install_kind
        .supports_self_update()
        .then(|| DEFAULT_UPDATE_FEED_URL.to_string())
}

fn detect_policy_path(install_kind: &InstallKind) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("ZENDIA_POLICIES_PATH")
        && !p.trim().is_empty()
    {
        return Some(PathBuf::from(p));
    }
    match install_kind {
        InstallKind::LinuxLocalInstall { install_dir, .. } | InstallKind::WindowsInstall { install_dir } => {
            let p = install_dir.join("distribution/policies.json");
            p.is_file().then_some(p)
        }
        _ => None,
    }
}

/// Computes lowercase hex SHA-256 of a file on disk.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads an `http://` URL directly into `dest`, invoking `on_progress(downloaded, total_size)` as chunks arrive.
fn download_http_streaming(
    url: &str,
    dest: &Path,
    max_bytes: u64,
    on_progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
) -> Result<u64, String> {
    let mut current = url.to_string();
    for _ in 0..6 {
        let parsed = url::Url::parse(&current).map_err(|e| format!("invalid URL: {e}"))?;
        if parsed.scheme() != "http" {
            return Err(format!("unsupported scheme `{}` for streaming HTTP", parsed.scheme()));
        }
        let host = parsed.host_str().ok_or("missing host")?;
        let port = parsed.port_or_known_default().unwrap_or(80);
        let path_and_query = match parsed.query() {
            Some(q) => format!("{}?{q}", parsed.path()),
            None => parsed.path().to_string(),
        };
        let timeout = Duration::from_secs(15);
        let addr = (host, port)
            .to_socket_addrs()
            .map_err(|e| format!("resolve {host}: {e}"))?
            .next()
            .ok_or_else(|| format!("resolve {host}: no address"))?;
        let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(timeout));
        let host_header = if port == 80 {
            host.to_string()
        } else {
            format!("{host}:{port}")
        };
        let req = format!(
            "GET {path_and_query} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Zendia-Updater/1.0\r\n\
             Accept: */*\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).map_err(|e| e.to_string())?;

        // Read response headers.
        let mut head_buf = Vec::new();
        let mut byte = [0u8; 1];
        let mut head_end = None;
        while head_buf.len() < 65536 {
            let n = stream.read(&mut byte).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            head_buf.push(byte[0]);
            if head_buf.ends_with(b"\r\n\r\n") {
                head_end = Some(head_buf.len() - 4);
                break;
            }
        }
        let head_end = head_end.ok_or("malformed HTTP response header")?;
        let head_str = String::from_utf8_lossy(&head_buf[..head_end]);
        let mut lines = head_str.lines();
        let status: u16 = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse().ok())
            .ok_or("malformed HTTP status line")?;
        let mut content_length = None;
        let mut location = None;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "content-length" => content_length = v.trim().parse::<u64>().ok(),
                    "location" => location = Some(v.trim().to_string()),
                    _ => {}
                }
            }
        }
        if (300..400).contains(&status)
            && let Some(loc) = location
        {
            current = parsed.join(&loc).map(|u| u.to_string()).unwrap_or(loc);
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        if let Some(len) = content_length
            && len > max_bytes
        {
            return Err("update archive exceeds maximum allowed size".to_string());
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut out = File::create(dest).map_err(|e| e.to_string())?;
        let mut buf = [0u8; 32 * 1024];
        let mut total_read = 0u64;
        on_progress(0, content_length);
        loop {
            let n = stream.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            total_read = total_read.saturating_add(n as u64);
            if total_read > max_bytes {
                let _ = fs::remove_file(dest);
                return Err("update archive exceeds maximum allowed size".to_string());
            }
            out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            on_progress(total_read, content_length);
        }
        out.sync_all().map_err(|e| e.to_string())?;
        return Ok(total_read);
    }
    Err("too many redirects".to_string())
}

impl UpdateBackend for LinuxUpdateBackend {
    fn install_kind(&self) -> InstallKind {
        self.install_kind.clone()
    }

    fn current_version(&self) -> String {
        self.current_version.clone()
    }

    fn feed_url(&self) -> Option<String> {
        self.feed_url.clone()
    }

    fn is_disabled_by_policy(&self) -> bool {
        self.policy_path.as_deref().is_some_and(policy_disables_updates)
    }

    fn is_other_instance_updating(&self) -> bool {
        let lock = self.lock_file_path();
        let Ok(raw) = fs::read_to_string(&lock) else {
            return false;
        };
        let Ok(pid) = raw.trim().parse::<u32>() else {
            return false;
        };
        if pid == std::process::id() {
            return false;
        }
        #[cfg(target_os = "windows")]
        {
            crate::profiles::is_pid_alive(pid)
        }
        #[cfg(not(target_os = "windows"))]
        {
            PathBuf::from(format!("/proc/{pid}")).exists()
        }
    }

    fn fetch_feed(&self, url: &str) -> Result<UpdateFeed, UpdateError> {
        let bytes = if url.starts_with("http://") {
            let mut rnd = [0u8; 16];
            use ring::rand::{SecureRandom, SystemRandom};
            let _ = SystemRandom::new().fill(&mut rnd);
            let suffix: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
            let base_dir = if fs::create_dir_all(&self.lock_dir).is_ok() {
                self.lock_dir.clone()
            } else {
                std::env::temp_dir()
            };
            let tmp = base_dir.join(format!("zendia-feed-{}-{suffix}.json", std::process::id()));
            let res = download_http_streaming(url, &tmp, MAX_FEED_BYTES as u64, &|_, _| {});
            let data = res.and_then(|_| fs::read(&tmp).map_err(|e| e.to_string()));
            let _ = fs::remove_file(&tmp);
            data.map_err(UpdateError::CheckFailed)?
        } else if let Some(path) = url.strip_prefix("file://") {
            fs::read(path).map_err(|e| UpdateError::CheckFailed(e.to_string()))?
        } else if let Some(fetcher) = &self.https_fetcher {
            fetcher(url, MAX_FEED_BYTES).map_err(UpdateError::CheckFailed)?
        } else {
            return Err(UpdateError::CheckFailed(format!(
                "no HTTPS transport configured for `{url}`"
            )));
        };

        serde_json::from_slice::<UpdateFeed>(&bytes)
            .map_err(|e| UpdateError::CheckFailed(format!("invalid update feed JSON: {e}")))
    }

    fn download_update(
        &self,
        release: &AvailableRelease,
        staging_dir: &Path,
        on_progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<StagedUpdate, UpdateError> {
        let artifact = release
            .artifact
            .as_ref()
            .ok_or_else(|| UpdateError::ManualUpdateRequired {
                version: release.version.clone(),
                url: release.manual_download_url.clone(),
            })?;
        fs::create_dir_all(staging_dir).map_err(|e| UpdateError::DownloadFailed(e.to_string()))?;
        let safe_filename = sanitize_update_filename(&artifact.url);
        let download_path = staging_dir.join(&safe_filename);
        let bytes_downloaded = if artifact.url.starts_with("http://") {
            download_http_streaming(&artifact.url, &download_path, MAX_PACKAGE_BYTES, on_progress)
                .map_err(UpdateError::DownloadFailed)?
        } else if let Some(src_path) = artifact.url.strip_prefix("file://") {
            let bytes = fs::read(src_path).map_err(|e| UpdateError::DownloadFailed(e.to_string()))?;
            let len = bytes.len() as u64;
            on_progress(0, Some(len));
            fs::write(&download_path, &bytes).map_err(|e| UpdateError::DownloadFailed(e.to_string()))?;
            on_progress(len, Some(len));
            len
        } else if let Some(fetcher) = &self.https_fetcher {
            on_progress(0, artifact.size);
            let bytes = fetcher(&artifact.url, MAX_PACKAGE_BYTES as usize).map_err(UpdateError::DownloadFailed)?;
            let len = bytes.len() as u64;
            fs::write(&download_path, &bytes).map_err(|e| UpdateError::DownloadFailed(e.to_string()))?;
            on_progress(len, Some(len));
            len
        } else {
            return Err(UpdateError::DownloadFailed(format!(
                "unsupported update download URL `{}`",
                artifact.url
            )));
        };

        let actual_sha = sha256_file_hex(&download_path).map_err(UpdateError::VerificationFailed)?;
        let expected_sha = artifact.sha256.trim().to_ascii_lowercase();
        if expected_sha.is_empty() || actual_sha != expected_sha {
            let _ = fs::remove_file(&download_path);
            return Err(UpdateError::VerificationFailed(format!(
                "SHA-256 mismatch (expected {expected_sha}, got {actual_sha})"
            )));
        }

        Ok(StagedUpdate {
            release: release.clone(),
            download_path,
            sha256: actual_sha,
            bytes_downloaded,
        })
    }

    fn stage_update(&self, staged: &StagedUpdate) -> Result<PreparedInstall, UpdateError> {
        if self.is_other_instance_updating() {
            return Err(UpdateError::OtherInstanceUpdating);
        }
        let _ = fs::create_dir_all(&self.lock_dir);
        let _ = fs::write(self.lock_file_path(), std::process::id().to_string());

        match &self.install_kind {
            InstallKind::LinuxAppImage { appimage_path } => {
                let staged_path = appimage_path.with_extension("AppImage.new");
                fs::copy(&staged.download_path, &staged_path).map_err(|e| UpdateError::StageFailed(e.to_string()))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&staged_path, fs::Permissions::from_mode(0o755))
                        .map_err(|e| UpdateError::StageFailed(e.to_string()))?;
                }
                Ok(PreparedInstall {
                    version: staged.release.version.clone(),
                    release_notes_url: staged.release.release_notes_url.clone(),
                    staged_path,
                    target_path: appimage_path.clone(),
                    is_directory_swap: false,
                })
            }
            InstallKind::LinuxLocalInstall { install_dir, .. } => {
                let parent = install_dir
                    .parent()
                    .ok_or_else(|| UpdateError::StageFailed("install_dir has no parent".to_string()))?;
                let dir_name = install_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "zendia".to_string());
                let extract_root = parent.join(format!(".{dir_name}.extract-{}", std::process::id()));
                let staging_dir = parent.join(format!("{dir_name}.staging"));
                let _ = fs::remove_dir_all(&extract_root);
                let _ = fs::remove_dir_all(&staging_dir);
                fs::create_dir_all(&extract_root).map_err(|e| UpdateError::StageFailed(e.to_string()))?;

                let status = ProcessCommand::new("tar")
                    .arg("-xf")
                    .arg(&staged.download_path)
                    .arg("-C")
                    .arg(&extract_root)
                    .status()
                    .map_err(|e| UpdateError::StageFailed(format!("failed to execute tar: {e}")))?;
                if !status.success() {
                    let _ = fs::remove_dir_all(&extract_root);
                    return Err(UpdateError::StageFailed(format!(
                        "tar extraction failed with status {status}"
                    )));
                }

                // Support archives whose root is either a single folder (e.g. `zendia/`) or direct files (`zendia`, `bin/`).
                let payload_dir = {
                    let entries: Vec<PathBuf> = fs::read_dir(&extract_root)
                        .map_err(|e| UpdateError::StageFailed(e.to_string()))?
                        .flatten()
                        .map(|e| e.path())
                        .collect();
                    if entries.len() == 1 && entries[0].is_dir() {
                        entries[0].clone()
                    } else {
                        extract_root.clone()
                    }
                };

                // Verify the extracted update contains a `zendia` launcher or `bin/zendia`.
                if !payload_dir.join("zendia").is_file() && !payload_dir.join("bin/zendia").is_file() {
                    let _ = fs::remove_dir_all(&extract_root);
                    return Err(UpdateError::StageFailed(
                        "extracted update archive is missing the zendia executable".to_string(),
                    ));
                }

                fs::rename(&payload_dir, &staging_dir).map_err(|e| UpdateError::StageFailed(e.to_string()))?;
                let _ = fs::remove_dir_all(&extract_root);

                Ok(PreparedInstall {
                    version: staged.release.version.clone(),
                    release_notes_url: staged.release.release_notes_url.clone(),
                    staged_path: staging_dir,
                    target_path: install_dir.clone(),
                    is_directory_swap: true,
                })
            }
            InstallKind::MacOsApp { bundle_path } => {
                let parent = bundle_path
                    .parent()
                    .ok_or_else(|| UpdateError::StageFailed("bundle_path has no parent".to_string()))?;
                let dir_name = bundle_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Zendia.app".to_string());
                let extract_root = parent.join(format!(".{dir_name}.extract-{}", std::process::id()));
                let staging_dir = parent.join(format!("{dir_name}.staging"));
                let _ = fs::remove_dir_all(&extract_root);
                let _ = fs::remove_dir_all(&staging_dir);
                fs::create_dir_all(&extract_root).map_err(|e| UpdateError::StageFailed(e.to_string()))?;

                let status = ProcessCommand::new("tar")
                    .arg("-xf")
                    .arg(&staged.download_path)
                    .arg("-C")
                    .arg(&extract_root)
                    .status()
                    .map_err(|e| UpdateError::StageFailed(format!("failed to execute tar: {e}")))?;
                if !status.success() {
                    let _ = fs::remove_dir_all(&extract_root);
                    return Err(UpdateError::StageFailed(format!(
                        "macOS update extraction failed with status {status}"
                    )));
                }

                // Locate `Zendia.app` either at the root or as the sole directory inside the archive.
                let payload_bundle = if extract_root.join("Contents/MacOS/zendia").is_file() {
                    extract_root.clone()
                } else {
                    let candidate = fs::read_dir(&extract_root)
                        .map_err(|e| UpdateError::StageFailed(e.to_string()))?
                        .flatten()
                        .map(|e| e.path())
                        .find(|p| p.is_dir() && p.join("Contents/MacOS/zendia").is_file());
                    let Some(found) = candidate else {
                        let _ = fs::remove_dir_all(&extract_root);
                        return Err(UpdateError::StageFailed(
                            "extracted macOS update archive is missing Contents/MacOS/zendia".to_string(),
                        ));
                    };
                    found
                };

                fs::rename(&payload_bundle, &staging_dir).map_err(|e| UpdateError::StageFailed(e.to_string()))?;
                let _ = fs::remove_dir_all(&extract_root);

                Ok(PreparedInstall {
                    version: staged.release.version.clone(),
                    release_notes_url: staged.release.release_notes_url.clone(),
                    staged_path: staging_dir,
                    target_path: bundle_path.clone(),
                    is_directory_swap: true,
                })
            }
            InstallKind::WindowsInstall { install_dir } => {
                // Windows updates are the setup people download, which is a program.
                let mut header = [0u8; 2];
                let mut f = File::open(&staged.download_path)
                    .map_err(|e| UpdateError::StageFailed(format!("failed to open the Windows setup: {e}")))?;
                if f.read_exact(&mut header).is_err() || header != *b"MZ" {
                    return Err(UpdateError::StageFailed(
                        "the downloaded Windows update is not a setup program".to_string(),
                    ));
                }
                let safe_version = sanitize_version_for_filename(&staged.release.version).map_err(|e| {
                    UpdateError::StageFailed(format!("unsafe release version `{}`: {e}", staged.release.version))
                })?;
                let staging_setup = self.lock_dir.join(format!("Zendia-{safe_version}-setup.exe"));
                if let Some(parent) = staging_setup.parent() {
                    fs::create_dir_all(parent).map_err(|e| UpdateError::StageFailed(e.to_string()))?;
                }
                fs::copy(&staged.download_path, &staging_setup).map_err(|e| UpdateError::StageFailed(e.to_string()))?;

                Ok(PreparedInstall {
                    version: staged.release.version.clone(),
                    release_notes_url: staged.release.release_notes_url.clone(),
                    staged_path: staging_setup,
                    target_path: install_dir.clone(),
                    is_directory_swap: false,
                })
            }
            InstallKind::LinuxFlatpak | InstallKind::LinuxSystemPackage { .. } => Err(UpdateError::ManagedByOs),
            _ => Err(UpdateError::ManualUpdateRequired {
                version: staged.release.version.clone(),
                url: staged.release.manual_download_url.clone(),
            }),
        }
    }

    fn apply_prepared(
        &self,
        prepared: &PreparedInstall,
        relaunch_args: &[String],
    ) -> Result<RelaunchSpec, UpdateError> {
        if !prepared.staged_path.exists() {
            return Err(UpdateError::ApplyFailed("staged update is missing".to_string()));
        }

        if prepared.is_directory_swap {
            let backup = prepared.target_path.with_file_name(format!(
                "{}.old",
                prepared
                    .target_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "zendia".to_string())
            ));
            let _ = fs::remove_dir_all(&backup);
            let had_existing = prepared.target_path.exists();
            if had_existing {
                fs::rename(&prepared.target_path, &backup)
                    .map_err(|e| UpdateError::ApplyFailed(format!("backup swap failed: {e}")))?;
            }
            if let Err(err) = fs::rename(&prepared.staged_path, &prepared.target_path) {
                if had_existing {
                    let _ = fs::rename(&backup, &prepared.target_path);
                }
                return Err(UpdateError::ApplyFailed(format!("activate swap failed: {err}")));
            }
            if had_existing {
                let _ = fs::remove_dir_all(&backup);
            }
            let _ = fs::remove_file(self.lock_file_path());
            let launcher = if prepared.target_path.join("Contents/MacOS/zendia").is_file() {
                prepared.target_path.join("Contents/MacOS/zendia")
            } else if prepared.target_path.join("zendia.exe").is_file() {
                prepared.target_path.join("zendia.exe")
            } else if prepared.target_path.join("bin/zendia.exe").is_file() {
                prepared.target_path.join("bin/zendia.exe")
            } else if prepared.target_path.join("zendia").is_file() {
                prepared.target_path.join("zendia")
            } else {
                prepared.target_path.join("bin/zendia")
            };
            Ok(RelaunchSpec {
                executable: launcher,
                args: relaunch_args.to_vec(),
                updated_to_version: prepared.version.clone(),
                windows_setup: None,
            })
        } else if prepared
            .staged_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            // The setup waits until `zendia.exe` and `ladybird-hub.exe` have exited, so it never races against locked
            // executables/DLLs in `bin\`.
            let _ = fs::remove_file(self.lock_file_path());
            let bin_exe = prepared.target_path.join("bin").join("zendia.exe");
            let executable = if bin_exe.is_file() || !prepared.target_path.join("zendia.exe").is_file() {
                bin_exe
            } else {
                prepared.target_path.join("zendia.exe")
            };
            Ok(RelaunchSpec {
                executable,
                args: relaunch_args.to_vec(),
                updated_to_version: prepared.version.clone(),
                windows_setup: Some(prepared.staged_path.clone()),
            })
        } else {
            let backup = prepared.target_path.with_extension("AppImage.bak");
            let _ = fs::remove_file(&backup);
            let had_existing = prepared.target_path.exists();
            if had_existing {
                fs::rename(&prepared.target_path, &backup)
                    .map_err(|e| UpdateError::ApplyFailed(format!("backup AppImage failed: {e}")))?;
            }
            if let Err(err) = fs::rename(&prepared.staged_path, &prepared.target_path) {
                if had_existing {
                    let _ = fs::rename(&backup, &prepared.target_path);
                }
                return Err(UpdateError::ApplyFailed(format!("replace AppImage failed: {err}")));
            }
            if had_existing {
                let _ = fs::remove_file(&backup);
            }
            let _ = fs::remove_file(self.lock_file_path());
            Ok(RelaunchSpec {
                executable: prepared.target_path.clone(),
                args: relaunch_args.to_vec(),
                updated_to_version: prepared.version.clone(),
                windows_setup: None,
            })
        }
    }
}

/// No-op backend for gallery previews and unit tests without network/filesystem side effects.
#[derive(Clone, Debug, Default)]
pub struct NoopUpdateBackend;

impl UpdateBackend for NoopUpdateBackend {
    fn install_kind(&self) -> InstallKind {
        InstallKind::SourceBuild
    }

    fn current_version(&self) -> String {
        current_app_version()
    }

    fn feed_url(&self) -> Option<String> {
        None
    }

    fn is_disabled_by_policy(&self) -> bool {
        false
    }

    fn is_other_instance_updating(&self) -> bool {
        false
    }

    fn fetch_feed(&self, _url: &str) -> Result<UpdateFeed, UpdateError> {
        Err(UpdateError::CheckFailed("no update feed configured".to_string()))
    }

    fn download_update(
        &self,
        release: &AvailableRelease,
        _staging_dir: &Path,
        _on_progress: &(dyn Fn(u64, Option<u64>) + Send + Sync),
    ) -> Result<StagedUpdate, UpdateError> {
        Err(UpdateError::ManualUpdateRequired {
            version: release.version.clone(),
            url: release.manual_download_url.clone(),
        })
    }

    fn stage_update(&self, staged: &StagedUpdate) -> Result<PreparedInstall, UpdateError> {
        Err(UpdateError::ManualUpdateRequired {
            version: staged.release.version.clone(),
            url: staged.release.manual_download_url.clone(),
        })
    }

    fn apply_prepared(
        &self,
        _prepared: &PreparedInstall,
        _relaunch_args: &[String],
    ) -> Result<RelaunchSpec, UpdateError> {
        Err(UpdateError::ApplyFailed("updater is in stub mode".to_string()))
    }
}

/// Returns the platform update backend for the live browser.
pub fn platform_update_backend(https_fetcher: Option<CustomHttpGet>) -> Arc<dyn UpdateBackend> {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    {
        Arc::new(LinuxUpdateBackend::from_env(https_fetcher))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = https_fetcher;
        Arc::new(NoopUpdateBackend)
    }
}

/// Detects a macOS `.app` bundle or Windows installation directory from an executable path.
pub fn detect_install_kind_for_exe(exe: &Path) -> Option<InstallKind> {
    // macOS bundle layout: `.../Zendia.app/Contents/MacOS/zendia`
    if let Some(macos_dir) = exe.parent()
        && macos_dir.file_name().and_then(|n| n.to_str()) == Some("MacOS")
        && let Some(contents_dir) = macos_dir.parent()
        && contents_dir.file_name().and_then(|n| n.to_str()) == Some("Contents")
        && let Some(bundle_dir) = contents_dir.parent()
        && bundle_dir
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        return Some(InstallKind::MacOsApp {
            bundle_path: bundle_dir.to_path_buf(),
        });
    }

    // Windows installed layout: `<install_dir>/bin/zendia.exe` (standard, matching Ladybird's `find_prefix`) or
    // `<install_dir>/zendia.exe` with `<install_dir>/share/Lagom/package-format` == `WindowsInstall`.
    if exe
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        && let Some(exe_dir) = exe.parent()
    {
        let mut candidates = Vec::new();
        if exe_dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
            && let Some(prefix) = exe_dir.parent()
        {
            candidates.push(prefix.to_path_buf());
        }
        candidates.push(exe_dir.to_path_buf());
        for install_dir in candidates {
            let marker = install_dir.join("share/Lagom/package-format");
            if let Ok(fmt) = fs::read_to_string(&marker)
                && fmt.trim() == "WindowsInstall"
            {
                return Some(InstallKind::WindowsInstall { install_dir });
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "zendia-updater-test-{}-{}-{}",
            tag,
            std::process::id(),
            crate::profiles::generate_salt()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn serve_once_map(routes: BTreeMap<String, Vec<u8>>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let count = routes.len().max(1) + 2;
        let handle = std::thread::spawn(move || {
            for _ in 0..count {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut req_buf = [0u8; 4096];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&req_buf[..n]);
                let path = req
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if path == "/__stop" {
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    break;
                }
                if let Some(body) = routes.get(path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ =
                        stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                }
            }
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn version_comparison_handles_semver_and_suffixes() {
        assert!(is_newer_version("0.2.0", "0.1.0"));
        assert!(is_newer_version("0.2.0", "0.2.0b"));
        assert!(is_newer_version("0.2.0-rc1", "0.2.0b"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "0.2.0"));
        assert!(is_rolling_version("1.25t"));
        assert_eq!(format_build_date("20261207120000").as_deref(), Some("2026-12-07"));
    }

    #[test]
    fn transfer_total_formatting_matches_firefox() {
        assert_eq!(
            format_transfer_total(512 * 1024, Some(2 * 1024 * 1024)),
            "512.0 KB of 2.0 MB"
        );
        assert_eq!(
            format_transfer_total(12 * 1024 * 1024, Some(90 * 1024 * 1024)),
            "12.0 of 90.0 MB"
        );
        assert_eq!(format_transfer_total(2048, None), "2.0 KB");
    }

    #[test]
    fn check_interval_respects_12h_default() {
        assert!(is_check_due(None, 1000, DEFAULT_CHECK_INTERVAL_SECS));
        assert!(!is_check_due(Some(1000), 1000 + 3600, DEFAULT_CHECK_INTERVAL_SECS));
        assert!(is_check_due(
            Some(1000),
            1000 + DEFAULT_CHECK_INTERVAL_SECS,
            DEFAULT_CHECK_INTERVAL_SECS
        ));
    }

    #[test]
    fn post_update_notification_shows_only_when_version_changes() {
        let dir = temp_dir("post-notif");
        // First run records version and stays quiet.
        assert!(evaluate_post_update_notification(&dir, "0.1.0", true, None).is_none());
        // Same version stays quiet.
        assert!(evaluate_post_update_notification(&dir, "0.1.0", true, None).is_none());
        // Upgraded version shows Zen's "Update Complete!" card with 15s timer.
        let notif = evaluate_post_update_notification(&dir, "0.2.0", true, None).expect("expected notification");
        assert_eq!(notif.heading, "Update Complete!");
        assert_eq!(notif.auto_hide_ms, Some(15_000));
        assert_eq!(notif.links[0].label, "What's new in Zendia");
        assert_eq!(notif.links[0].icon, "whats-new");
        // Disabled setting suppresses notification.
        assert!(evaluate_post_update_notification(&dir, "0.3.0", false, None).is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_appimage_update_downloads_verifies_stages_and_swaps_atomically() {
        let dir = temp_dir("appimage");
        let appimage = dir.join("Zendia.AppImage");
        fs::write(&appimage, b"#!/bin/sh\necho old-0.1.0\n").unwrap();

        let new_payload = b"#!/bin/sh\necho new-0.2.0\n".to_vec();
        let sha = {
            let d = Sha256::digest(&new_payload);
            d.iter().map(|b| format!("{b:02x}")).collect::<String>()
        };
        let arch = current_arch_name();
        let key = format!("linux-{arch}-appimage");

        let mut routes = BTreeMap::new();
        routes.insert("/Zendia-0.2.0.AppImage".to_string(), new_payload.clone());
        let (base_url, handle) = serve_once_map(routes);

        let feed_json = serde_json::json!({
            "version": "0.2.0",
            "release_notes_url": format!("{base_url}/notes"),
            "packages": {
                key: {
                    "url": format!("{base_url}/Zendia-0.2.0.AppImage"),
                    "sha256": sha,
                    "size": new_payload.len(),
                }
            }
        });
        let feed_file = dir.join("feed.json");
        fs::write(&feed_file, feed_json.to_string()).unwrap();

        let backend = LinuxUpdateBackend::for_testing(
            InstallKind::LinuxAppImage {
                appimage_path: appimage.clone(),
            },
            "0.1.0",
            Some(format!("file://{}", feed_file.display())),
            None,
            dir.clone(),
        );
        let feed = backend.fetch_feed(&backend.feed_url().unwrap()).unwrap();
        let release = resolve_release_from_feed(&feed, &backend.install_kind());
        assert!(is_newer_version(&release.version, &backend.current_version()));

        let last_progress = AtomicU64::new(0);
        let staged = backend
            .download_update(&release, &dir.join("staging"), &|done, _| {
                last_progress.store(done, Ordering::Relaxed);
            })
            .unwrap();
        assert_eq!(last_progress.load(Ordering::Relaxed), new_payload.len() as u64);

        let prepared = backend.stage_update(&staged).unwrap();
        assert!(prepared.staged_path.is_file());

        let relaunch = backend
            .apply_prepared(&prepared, &["--profile-path".to_string(), "/tmp/p".to_string()])
            .unwrap();
        assert_eq!(relaunch.executable, appimage);
        assert_eq!(fs::read(&appimage).unwrap(), new_payload);
        assert!(!dir.join("Zendia.AppImage.new").exists());
        assert!(!dir.join("Zendia.AppImage.bak").exists());

        // Stop test server cleanly.
        let _ = download_http_streaming(&format!("{base_url}/__stop"), &dir.join("stop"), 1024, &|_, _| {});
        let _ = handle.join();
        let _ = fs::remove_dir_all(&dir);
    }

    /// Windows before 10 has no `tar`, and neither has Wine; the archives it unpacks are for the other systems.
    fn has_tar() -> bool {
        !cfg!(target_os = "windows") || ProcessCommand::new("tar").arg("--version").output().is_ok()
    }

    #[test]
    fn linux_local_install_update_extracts_verifies_and_swaps_directory() {
        if !has_tar() {
            return;
        }
        let dir = temp_dir("local-install");
        let install_dir = dir.join("zendia");
        fs::create_dir_all(install_dir.join("bin")).unwrap();
        fs::write(install_dir.join("zendia"), b"#!/bin/sh\necho old\n").unwrap();

        // Build a tiny `.tar.gz` update payload containing `zendia/zendia`.
        let src_pkg = dir.join("pkg-src/zendia");
        fs::create_dir_all(src_pkg.join("bin")).unwrap();
        fs::write(src_pkg.join("zendia"), b"#!/bin/sh\necho updated-0.2.0\n").unwrap();
        let tarball = dir.join("zendia-0.2.0.tar.gz");
        let status = ProcessCommand::new("tar")
            .args(["-czf"])
            .arg(&tarball)
            .args(["-C"])
            .arg(dir.join("pkg-src"))
            .arg("zendia")
            .status()
            .unwrap();
        assert!(status.success());

        let tarball_bytes = fs::read(&tarball).unwrap();
        let sha = sha256_file_hex(&tarball).unwrap();
        let arch = current_arch_name();
        let key = format!("linux-{arch}-local");

        let mut routes = BTreeMap::new();
        routes.insert("/zendia-0.2.0.tar.gz".to_string(), tarball_bytes.clone());
        let (base_url, handle) = serve_once_map(routes);

        let feed = UpdateFeed {
            version: "0.2.0".to_string(),
            build_id: None,
            published: None,
            release_notes_url: Some(format!("{base_url}/notes")),
            details_url: None,
            manual_download_url: None,
            supported: true,
            packages: BTreeMap::from([(
                key,
                UpdatePackageArtifact {
                    url: format!("{base_url}/zendia-0.2.0.tar.gz"),
                    sha256: sha,
                    size: Some(tarball_bytes.len() as u64),
                },
            )]),
        };

        let backend = LinuxUpdateBackend::for_testing(
            InstallKind::LinuxLocalInstall {
                install_dir: install_dir.clone(),
                launcher_path: install_dir.join("zendia"),
            },
            "0.1.0",
            Some(format!("{base_url}/update.json")),
            None,
            dir.clone(),
        );
        let release = resolve_release_from_feed(&feed, &backend.install_kind());
        let staged = backend
            .download_update(&release, &dir.join("dl-stage"), &|_, _| {})
            .unwrap();
        let prepared = backend.stage_update(&staged).unwrap();
        let relaunch = backend.apply_prepared(&prepared, &[]).unwrap();
        assert_eq!(relaunch.executable, install_dir.join("zendia"));
        assert_eq!(
            fs::read_to_string(install_dir.join("zendia")).unwrap(),
            "#!/bin/sh\necho updated-0.2.0\n"
        );

        let _ = download_http_streaming(&format!("{base_url}/__stop"), &dir.join("stop"), 1024, &|_, _| {});
        let _ = handle.join();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sha256_mismatch_rejects_corrupted_update_and_policy_blocks_updates() {
        let dir = temp_dir("security");
        let payload_file = dir.join("bad.AppImage");
        fs::write(&payload_file, b"tampered").unwrap();

        let policy_file = dir.join("policies.json");
        fs::write(&policy_file, r#"{"policies":{"DisableAppUpdate":true}}"#).unwrap();

        let backend = LinuxUpdateBackend::for_testing(
            InstallKind::LinuxAppImage {
                appimage_path: dir.join("Zendia.AppImage"),
            },
            "0.1.0",
            None,
            Some(policy_file),
            dir.clone(),
        );
        assert!(backend.is_disabled_by_policy());

        let release = AvailableRelease {
            version: "0.2.0".to_string(),
            build_id: None,
            release_notes_url: DEFAULT_RELEASE_NOTES_URL.to_string(),
            details_url: None,
            manual_download_url: DEFAULT_MANUAL_DOWNLOAD_URL.to_string(),
            supported: true,
            artifact: Some(UpdatePackageArtifact {
                url: format!("file://{}", payload_file.display()),
                sha256: "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
                size: Some(8),
            }),
        };
        let err = backend
            .download_update(&release, &dir.join("stage"), &|_, _| {})
            .unwrap_err();
        assert!(matches!(err, UpdateError::VerificationFailed(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_macos_bundle_and_windows_install_paths() {
        let dir = temp_dir("detect-platforms");
        let mac_exe = dir.join("Zendia.app/Contents/MacOS/zendia");
        fs::create_dir_all(mac_exe.parent().unwrap()).unwrap();
        fs::write(&mac_exe, b"bin").unwrap();
        assert_eq!(
            detect_install_kind_for_exe(&mac_exe),
            Some(InstallKind::MacOsApp {
                bundle_path: dir.join("Zendia.app"),
            })
        );

        let win_dir = dir.join("ZendiaWin");
        fs::create_dir_all(win_dir.join("bin")).unwrap();
        fs::create_dir_all(win_dir.join("share/Lagom")).unwrap();
        fs::write(win_dir.join("share/Lagom/package-format"), "WindowsInstall\n").unwrap();
        let win_bin_exe = win_dir.join("bin/zendia.exe");
        fs::write(&win_bin_exe, b"MZ").unwrap();
        assert_eq!(
            detect_install_kind_for_exe(&win_bin_exe),
            Some(InstallKind::WindowsInstall {
                install_dir: win_dir.clone()
            })
        );
        let win_exe = win_dir.join("zendia.exe");
        fs::write(&win_exe, b"MZ").unwrap();
        assert_eq!(
            detect_install_kind_for_exe(&win_exe),
            Some(InstallKind::WindowsInstall { install_dir: win_dir })
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn removes_old_downloads_and_nothing_else() {
        let dir = temp_dir("old-downloads");
        fs::create_dir_all(dir.join("updates")).unwrap();
        let old = ["Zendia-0.2.1-setup.exe", "updates/zendia-0.2.0-linux-x86_64.tar.gz"];
        let kept = ["settings.json", "update-state.json"];
        for name in old.iter().chain(&kept) {
            fs::write(dir.join(name), b"x").unwrap();
        }
        remove_old_downloads(&dir);
        assert!(old.iter().all(|name| !dir.join(name).exists()));
        assert!(kept.iter().all(|name| dir.join(name).exists()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn macos_and_windows_updates_stage_and_swap_atomically() {
        if !has_tar() {
            return;
        }
        let dir = temp_dir("macos-win-swap");

        // 1. macOS .app bundle update
        let current_app = dir.join("Zendia.app");
        fs::create_dir_all(current_app.join("Contents/MacOS")).unwrap();
        fs::write(current_app.join("Contents/MacOS/zendia"), b"old-mac").unwrap();

        let new_src = dir.join("src-mac");
        fs::create_dir_all(new_src.join("Zendia.app/Contents/MacOS")).unwrap();
        fs::write(new_src.join("Zendia.app/Contents/MacOS/zendia"), b"new-mac").unwrap();
        let mac_archive = dir.join("zendia-0.2.0-macos.tar.gz");
        assert!(
            ProcessCommand::new("tar")
                .args([
                    "-czf",
                    mac_archive.to_str().unwrap(),
                    "-C",
                    new_src.to_str().unwrap(),
                    "Zendia.app"
                ])
                .status()
                .unwrap()
                .success()
        );

        let mac_backend = LinuxUpdateBackend::for_testing(
            InstallKind::MacOsApp {
                bundle_path: current_app.clone(),
            },
            "0.1.0",
            None,
            None,
            dir.join("mac-work"),
        );
        let mac_staged = StagedUpdate {
            release: AvailableRelease {
                version: "0.2.0".to_string(),
                build_id: None,
                release_notes_url: DEFAULT_RELEASE_NOTES_URL.to_string(),
                details_url: None,
                manual_download_url: DEFAULT_MANUAL_DOWNLOAD_URL.to_string(),
                supported: true,
                artifact: None,
            },
            download_path: mac_archive,
            sha256: "abc".to_string(),
            bytes_downloaded: 0,
        };
        let prepared = mac_backend.stage_update(&mac_staged).unwrap();
        let relaunch = mac_backend.apply_prepared(&prepared, &[]).unwrap();
        assert_eq!(relaunch.executable, current_app.join("Contents/MacOS/zendia"));
        assert_eq!(fs::read(current_app.join("Contents/MacOS/zendia")).unwrap(), b"new-mac");

        // 2. Windows setup update
        let current_win = dir.join("ZendiaWin");
        fs::create_dir_all(&current_win).unwrap();
        fs::write(current_win.join("zendia.exe"), b"old-win").unwrap();

        let win_setup = dir.join("Zendia-0.2.0-windows-x86_64-setup.exe");
        let setup_bytes = b"MZ-fake-setup".to_vec();
        fs::write(&win_setup, &setup_bytes).unwrap();

        let win_backend = LinuxUpdateBackend::for_testing(
            InstallKind::WindowsInstall {
                install_dir: current_win.clone(),
            },
            "0.1.0",
            None,
            None,
            dir.join("win-work"),
        );
        let win_staged = StagedUpdate {
            release: mac_staged.release,
            download_path: win_setup.clone(),
            sha256: "def".to_string(),
            bytes_downloaded: setup_bytes.len() as u64,
        };
        let prepared_win = win_backend.stage_update(&win_staged).unwrap();
        // Only a program is one.
        fs::write(&win_setup, b"\xD0\xCF\x11\xE0 the package of Windows Installer").unwrap();
        assert!(matches!(
            win_backend.stage_update(&win_staged),
            Err(UpdateError::StageFailed(_))
        ));
        assert!(!prepared_win.is_directory_swap);
        assert_eq!(
            prepared_win.staged_path.extension().and_then(|e| e.to_str()),
            Some("exe")
        );
        let relaunch_win = win_backend.apply_prepared(&prepared_win, &[]).unwrap();
        assert_eq!(relaunch_win.executable, current_win.join("zendia.exe"));
        assert_eq!(
            relaunch_win.windows_setup.as_deref(),
            Some(prepared_win.staged_path.as_path())
        );

        // The setup is told which process to wait for and what to open again, with Zendia's own arguments last.
        let profile = r"C:\Users\Some One\Zendia".to_string();
        let args = windows_update_args(
            4242,
            &relaunch_win.executable,
            &["--profile-path".to_string(), profile.clone()],
        );
        let exe = relaunch_win.executable.to_string_lossy().into_owned();
        let expected = [
            "--quiet",
            "--after",
            "4242",
            "--reopen",
            &exe,
            "--",
            "--profile-path",
            &profile,
        ];
        assert_eq!(args, expected.map(OsString::from));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn updater_filename_and_version_sanitizers_block_traversal() {
        assert_eq!(
            sanitize_update_filename("https://updates.example.com/releases/Zendia-0.3.0.AppImage?token=1#frag"),
            "Zendia-0.3.0.AppImage"
        );
        assert_eq!(
            sanitize_update_filename("https://updates.example.com/.."),
            "zendia-update.bin"
        );
        assert_eq!(
            sanitize_update_filename("https://updates.example.com/C:evil.exe"),
            "zendia-update.bin"
        );
        assert_eq!(sanitize_version_for_filename("0.3.0-rc.1").unwrap(), "0.3.0-rc.1");
        assert!(sanitize_version_for_filename("../evil").is_err());
        assert!(sanitize_version_for_filename("0.3.0\\..\\evil").is_err());
        assert!(sanitize_version_for_filename("").is_err());
    }

    #[test]
    fn development_build_gate_matches_only_source_builds() {
        assert!(is_development_install_kind(&InstallKind::SourceBuild));
        assert!(!is_development_install_kind(&InstallKind::LinuxFlatpak));
        assert!(!is_development_install_kind(&InstallKind::LinuxAppImage {
            appimage_path: PathBuf::from("/opt/Zendia.AppImage"),
        }));
        assert!(!is_development_install_kind(&InstallKind::LinuxLocalInstall {
            install_dir: PathBuf::from("/opt/zendia"),
            launcher_path: PathBuf::from("/opt/zendia/zendia"),
        }));
        assert!(!is_development_install_kind(&InstallKind::LinuxSystemPackage {
            format: "DEB".to_string(),
        }));
        assert!(!is_development_install_kind(&InstallKind::MacOsApp {
            bundle_path: PathBuf::from("/Applications/Zendia.app"),
        }));
        assert!(!is_development_install_kind(&InstallKind::WindowsInstall {
            install_dir: PathBuf::from("C:\\Program Files\\Zendia"),
        }));
    }
}

fn sanitize_update_filename(artifact_url: &str) -> String {
    let without_query = artifact_url.split(['?', '#']).next().unwrap_or(artifact_url);
    let candidate = without_query.rsplit(['/', '\\']).next().unwrap_or("");
    let trimmed = candidate.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains(':')
        || trimmed.chars().any(char::is_control)
    {
        "zendia-update.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

fn sanitize_version_for_filename(version: &str) -> Result<String, &'static str> {
    let trimmed = version.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || trimmed == "."
        || trimmed.contains("..")
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    {
        return Err("version contains disallowed path characters");
    }
    Ok(trimmed.to_string())
}
