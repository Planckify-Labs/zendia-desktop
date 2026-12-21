/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! User profiles: one active profile directory for every Zendia store, a persistent registry (`profiles.json`),
//! Firefox/old-Zendia profile management rules (`nsToolkitProfileService-cpp.patch`, `profileSelection.js`,
//! `createProfileWizard.js`), and CLI profile selector resolution.
//!
//! Layout per profile root directory `<profile_root>`:
//! - `<profile_root>/{config,data,cache,runtime}` — owned by Ladybird's Hub (`--profile-path <profile_root>`).
//! - `<profile_root>/zendia/` — owned by Zendia's core (`settings.json`, `bookmarks.json`, `history.jsonl`,
//!   `session.json`, `shortcuts.json`, `logins.json`, `autofill.json`, `form-history.json`, `site-settings.json`,
//!   `onboarding.conf`, `layout.conf`, `vim.conf`, `zendia-yank.json`, `persdict.dat`, `upload-dirs.json`,
//!   `downloads/`, `update-state.json`).

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Name given to the first profile created by Zendia, matching the old fork (`nsToolkitProfileService-cpp.patch`:
/// `"Default (%s)"` with channel `"release"`).
pub const DEFAULT_FIRST_PROFILE_NAME: &str = "Default (release)";

/// Subdirectory inside a profile root where Zendia stores its own configuration and profile data.
pub const ZENDIA_SUBDIR: &str = "zendia";

/// Registry file stored under the user's XDG config root (`<config_home>/zendia/profiles.json`).
pub const PROFILES_REGISTRY_FILE: &str = "profiles.json";

/// Current schema version of `profiles.json`.
pub const PROFILES_REGISTRY_VERSION: u32 = 1;

/// Characters disallowed in profile names (matching Firefox's `createProfileWizard.js`: `/([\\*:?<>|\/\"])/`).
const DISALLOWED_NAME_CHARS: &[char] = &['\\', '*', ':', '?', '<', '>', '|', '/', '"'];

/// Salt alphabet matching Firefox's `createProfileWizard.js` (`kSaltTable`).
const SALT_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz1234567890";

/// Process-wide active profile for the current Zendia instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveProfile {
    /// Registry id when launched from a managed profile, or `"custom"` / `"temporary"`.
    pub id: String,
    /// Human-readable profile name (e.g. `"Default (release)"`, `"Work"`, `"Temporary"`).
    pub name: String,
    /// Root directory passed to the Hub via `--profile-path` (if applicable).
    pub root_dir: PathBuf,
    /// Directory where all Zendia-owned profile stores live (`<root_dir>/zendia` or explicit override).
    pub zendia_dir: PathBuf,
    /// True when launched with `--temporary-profile`.
    pub temporary: bool,
}

impl ActiveProfile {
    /// Short deterministic hex scope for segregating OS keyring entries by profile.
    pub fn keyring_scope(&self) -> String {
        let canonical = fs::canonicalize(&self.zendia_dir).unwrap_or_else(|_| self.zendia_dir.clone());
        let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
        digest[..8].iter().map(|b| format!("{b:02x}")).collect()
    }
}

static ACTIVE_PROFILE: RwLock<Option<ActiveProfile>> = RwLock::new(None);

/// Sets the process-wide active profile before `BrowserRuntime` initializes its stores.
pub fn set_active_profile(profile: ActiveProfile) {
    let mut guard = ACTIVE_PROFILE.write().unwrap_or_else(|e| e.into_inner());
    *guard = Some(profile);
}

/// Clears the process-wide active profile (intended for unit tests).
#[cfg(test)]
pub fn clear_active_profile() {
    let mut guard = ACTIVE_PROFILE.write().unwrap_or_else(|e| e.into_inner());
    *guard = None;
}

/// Returns the active profile metadata if one has been configured for this process.
pub fn active_profile() -> Option<ActiveProfile> {
    ACTIVE_PROFILE.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Returns the single authoritative directory for Zendia's own profile files:
///
/// 1. The active profile set at startup via [`set_active_profile`] (`--profile`, `--profile-path`, `--temporary-profile`,
///    or the profile picker).
/// 2. `$ZENDIA_PROFILE_DIR` when non-empty (harness/script override).
/// 3. Legacy fallback `$XDG_CONFIG_HOME/zendia` or `$HOME/.config/zendia`.
pub fn active_profile_dir() -> Option<PathBuf> {
    if let Some(active) = ACTIVE_PROFILE.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return Some(active.zendia_dir.clone());
    }
    if let Ok(dir) = std::env::var("ZENDIA_PROFILE_DIR")
        && !dir.trim().is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    // Unit tests never write into the user's real profile: without a profile of their own they get a throwaway one.
    #[cfg(test)]
    {
        Some(std::env::temp_dir().join(format!("zendia-test-profile-{}", std::process::id())))
    }
    #[cfg(not(test))]
    legacy_config_dir()
}

/// Returns `<active_profile_dir>/<relative_path>`.
pub fn active_profile_file(relative_path: impl AsRef<Path>) -> Option<PathBuf> {
    active_profile_dir().map(|dir| dir.join(relative_path))
}

/// Returns the legacy config directory (`$XDG_CONFIG_HOME/zendia`, `%APPDATA%\zendia` on Windows, or `$HOME/.config/zendia`).
pub fn legacy_config_dir() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join("zendia"));
    }
    #[cfg(windows)]
    {
        for var in ["APPDATA", "LOCALAPPDATA"] {
            if let Ok(dir) = std::env::var(var)
                && !dir.trim().is_empty()
            {
                return Some(PathBuf::from(dir).join("zendia"));
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return Some(PathBuf::from(profile).join("AppData").join("Roaming").join("zendia"));
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|home| PathBuf::from(home).join(".config").join("zendia"))
}

/// Returns the data root for Zendia (`$XDG_DATA_HOME/zendia`, `%LOCALAPPDATA%\zendia` on Windows, or `$HOME/.local/share/zendia`).
pub fn xdg_data_root() -> Option<PathBuf> {
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
        && !xdg.trim().is_empty()
    {
        return Some(PathBuf::from(xdg).join("zendia"));
    }
    #[cfg(windows)]
    {
        for var in ["LOCALAPPDATA", "APPDATA"] {
            if let Ok(dir) = std::env::var(var)
                && !dir.trim().is_empty()
            {
                return Some(PathBuf::from(dir).join("zendia"));
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return Some(PathBuf::from(profile).join("AppData").join("Local").join("zendia"));
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.trim().is_empty())
        .map(|home| PathBuf::from(home).join(".local").join("share").join("zendia"))
}

/// Returns the root directories `(config_root, data_root)` where `profiles.json` and managed profile folders live.
pub fn default_registry_roots() -> Option<(PathBuf, PathBuf)> {
    let config_root = std::env::var("ZENDIA_PROFILES_CONFIG_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(legacy_config_dir)?;
    let data_root = std::env::var("ZENDIA_PROFILES_DATA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(xdg_data_root)?;
    Some((config_root, data_root))
}

/// One registered user profile in `profiles.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileEntry {
    pub id: String,
    pub name: String,
    /// Absolute path to the profile root directory (`<root>/zendia` holds Zendia's stores; `<root>/{config,data,...}`
    /// holds the engine's stores via Hub `--profile-path`).
    pub path: PathBuf,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub created_at_unix: u64,
}

impl ProfileEntry {
    /// Directory inside this profile where Zendia writes its own stores.
    pub fn zendia_dir(&self) -> PathBuf {
        self.path.join(ZENDIA_SUBDIR)
    }

    /// Converts this registry entry into an [`ActiveProfile`].
    pub fn to_active(&self) -> ActiveProfile {
        ActiveProfile {
            id: self.id.clone(),
            name: self.name.clone(),
            root_dir: self.path.clone(),
            zendia_dir: self.zendia_dir(),
            temporary: false,
        }
    }

    /// Tooltip matching Firefox's `profileSelection.properties` (`profileTooltip`).
    pub fn tooltip(&self) -> String {
        format!("Profile: '{}' — Path: '{}'", self.name, self.path.display())
    }
}

/// Persisted list of user profiles (`profiles.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfilesRegistry {
    pub version: u32,
    /// Firefox's `"Use the selected profile without asking at startup"` preference.
    pub start_with_last_profile: bool,
    pub profiles: Vec<ProfileEntry>,
}

impl Default for ProfilesRegistry {
    fn default() -> Self {
        Self {
            version: PROFILES_REGISTRY_VERSION,
            start_with_last_profile: true,
            profiles: Vec::new(),
        }
    }
}

/// Core-owned snapshot exposed in `BrowserModel` for `about:profiles`, Settings → General, and the picker gallery.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileManagerState {
    pub open: bool,
    pub active_profile_id: Option<String>,
    pub active_profile_name: String,
    pub active_profile_dir: String,
    pub temporary: bool,
    pub start_with_last_profile: bool,
    pub profiles: Vec<ProfileSummary>,
    pub last_error: Option<String>,
}

/// Lightweight profile row exposed in `BrowserModel`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_default: bool,
    pub is_active: bool,
    pub in_use: bool,
}

impl ProfileSummary {
    pub fn from_entry(entry: &ProfileEntry, active_id: Option<&str>) -> Self {
        let is_active = active_id == Some(entry.id.as_str());
        let in_use = is_active || is_profile_locked_by_another_process(&entry.path);
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            path: entry.path.to_string_lossy().into_owned(),
            is_default: entry.is_default,
            is_active,
            in_use,
        }
    }
}

/// Validates a profile name using Firefox's exact `createProfileWizard.js` / `profileSelection.properties` rules.
pub fn validate_profile_name(raw: &str, existing: &[ProfileEntry], exclude_id: Option<&str>) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("An empty profile name is not allowed.".to_string());
    }
    for ch in trimmed.chars() {
        if DISALLOWED_NAME_CHARS.contains(&ch) || ch.is_control() {
            return Err(format!(
                "The character \"{ch}\" is not allowed in profile names. Please choose a different name."
            ));
        }
    }
    let lowered = trimmed.to_lowercase();
    if existing
        .iter()
        .any(|p| exclude_id != Some(p.id.as_str()) && p.name.to_lowercase() == lowered)
    {
        return Err("A profile with this name already exists. Please choose another name.".to_string());
    }
    Ok(trimmed.to_string())
}

/// Validates a profile name against [`ProfileSummary`] entries (used by UI forms).
pub fn validate_profile_summary_name(
    raw: &str,
    existing: &[ProfileSummary],
    exclude_id: Option<&str>,
) -> Result<String, String> {
    let entries: Vec<ProfileEntry> = existing
        .iter()
        .map(|s| ProfileEntry {
            id: s.id.clone(),
            name: s.name.clone(),
            path: PathBuf::from(&s.path),
            is_default: s.is_default,
            created_at_unix: 0,
        })
        .collect();
    validate_profile_name(raw, &entries, exclude_id)
}

/// Generates an 8-character lowercase alphanumeric salt like Firefox's `createProfileWizard.js`.
pub fn generate_salt() -> String {
    let mut bytes = [0u8; 8];
    let _ = SystemRandom::new().fill(&mut bytes);
    bytes
        .iter()
        .map(|b| SALT_ALPHABET[(*b as usize) % SALT_ALPHABET.len()] as char)
        .collect()
}

/// Converts a display name into a safe directory suffix.
pub fn sanitize_folder_slug(name: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "profile".to_string()
    } else {
        trimmed
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Computes the short, deterministic Hub `--profile` identifier (`z-<12 hex>`) for `profile_root`.
///
/// Passing `--profile <id>` together with per-profile `XDG_{CONFIG,DATA,CACHE}_HOME` inside `profile_root/engine/`
/// keeps all Ladybird engine state inside `profile_root` while letting Hub place its Unix domain socket under the
/// short `$XDG_RUNTIME_DIR/Ladybird/Profiles/<id>/` path so `sockaddr_un.sun_path` (108-byte Linux limit) never
/// overflows even for deeply nested profile directories.
pub fn hub_profile_id(profile_root: &Path) -> String {
    use sha2::{Digest, Sha256};

    let canonical = fs::canonicalize(profile_root).unwrap_or_else(|_| profile_root.to_path_buf());
    let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
    let mut hex = String::with_capacity(14);
    hex.push_str("z-");
    for byte in &digest[..6] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Returns whether process `pid` is currently alive on this OS.
pub fn is_pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        is_unix_pid_alive(pid as i32)
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        const STILL_ACTIVE: u32 = 259;
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return false;
        }
        let mut exit_code: u32 = 0;
        let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
        unsafe { CloseHandle(handle) };
        ok != 0 && exit_code == STILL_ACTIVE
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        let _ = pid;
        false
    }
}

fn dir_has_live_pid(runtime_dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(runtime_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("pid") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(pid) = raw.trim().parse::<u32>() else {
            continue;
        };
        if pid > 0 && is_pid_alive(pid) {
            return true;
        }
    }
    false
}

/// Checks whether Ladybird's Hub currently holds an active PID lock for `profile_root` (either in the short
/// `$XDG_RUNTIME_DIR/Ladybird/Profiles/<hub_profile_id>/` directory, `%LOCALAPPDATA%\Ladybird\Profiles\<hub_profile_id>`,
/// or `<profile_root>/runtime/`).
pub fn is_profile_locked_by_another_process(profile_root: &Path) -> bool {
    if dir_has_live_pid(&profile_root.join("runtime")) {
        return true;
    }
    if let Some(xdg_runtime) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        let hub_runtime = PathBuf::from(xdg_runtime)
            .join("Ladybird")
            .join("Profiles")
            .join(hub_profile_id(profile_root));
        if dir_has_live_pid(&hub_runtime) {
            return true;
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        let hub_runtime = PathBuf::from(local_app_data)
            .join("Ladybird")
            .join("Profiles")
            .join(hub_profile_id(profile_root));
        if dir_has_live_pid(&hub_runtime) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn is_unix_pid_alive(pid: i32) -> bool {
    let proc_stat = PathBuf::from(format!("/proc/{pid}/stat"));
    if let Ok(contents) = fs::read_to_string(&proc_stat) {
        if let Some(end) = contents.rfind(')') {
            let state = contents.as_bytes().get(end + 2).copied();
            if state == Some(b'Z') {
                return false;
            }
        }
        return true;
    }
    false
}

/// The engine profiles the browser used before Zendia had profiles: Ladybird names its profile `developer` in
/// development builds and `default` in release builds.
const LEGACY_ENGINE_PROFILES: &[&str] = &["developer", "default"];

/// Copies the engine's data from before profiles (cookies, site storage, permissions, history and sessions databases,
/// extensions, the download and agent services' state) into the initial profile's engine directories once, so existing
/// users stay signed in to their sites. `config_root` and `data_root` are Zendia's (`$XDG_CONFIG_HOME/zendia`,
/// `$XDG_DATA_HOME/zendia`); the engine's live beside them (`…/Ladybird/Profiles/<name>`). Of the two engine profiles
/// the one used last is taken. The cache and crash reports are left behind.
fn seed_initial_engine_from_legacy(config_root: &Path, data_root: &Path, profile_root: &Path) {
    let (Some(config_home), Some(data_home)) = (config_root.parent(), data_root.parent()) else {
        return;
    };
    let legacy_config = config_home.join("Ladybird").join("Profiles");
    let legacy_data = data_home.join("Ladybird").join("Profiles");
    // An engine profile may have only its settings (config) or only its data so far.
    let Some(name) = LEGACY_ENGINE_PROFILES
        .iter()
        .filter(|name| legacy_data.join(name).is_dir() || legacy_config.join(name).is_dir())
        .max_by_key(|name| newest_mtime(&legacy_data.join(name)).max(newest_mtime(&legacy_config.join(name))))
    else {
        return;
    };

    let id = hub_profile_id(profile_root);
    let engine = profile_root.join("engine");
    for (from, to) in [
        (legacy_config.join(name), engine.join("config")),
        (legacy_data.join(name), engine.join("data")),
    ] {
        let dest = to.join("Ladybird").join("Profiles").join(&id);
        if dest.exists() || !from.is_dir() {
            continue;
        }
        if let Err(error) = copy_dir_recursive(&from, &dest, &["CrashReports"]) {
            eprintln!(
                "zendia: could not copy the engine data from {}: {error}",
                from.display()
            );
        }
    }
}

/// The latest modification time of `dir` and the entries directly in it.
fn newest_mtime(dir: &Path) -> SystemTime {
    let mtime = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
    let mut newest = mtime(dir);
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            newest = newest.max(mtime(&entry.path()));
        }
    }
    newest
}

/// Copies the directories and regular files under `from` into `to` (created private), leaving out the top-level
/// entries named in `skip`. Links, sockets and other special files are not copied.
fn copy_dir_recursive(from: &Path, to: &Path, skip: &[&str]) -> io::Result<()> {
    create_dir_private(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.iter().any(|s| name == *s) {
            continue;
        }
        let kind = entry.file_type()?;
        let target = to.join(&name);
        if kind.is_dir() {
            copy_dir_recursive(&entry.path(), &target, &[])?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Copies legacy pre-profiles Zendia files from `legacy_dir` into `dest_zendia_dir` once when creating the initial
/// `"Default (release)"` profile so existing users keep their settings, bookmarks, history, sessions, and shortcuts.
fn seed_initial_profile_from_legacy(legacy_dir: &Path, dest_zendia_dir: &Path) {
    if dest_zendia_dir.exists() || !legacy_dir.is_dir() {
        return;
    }
    const LEGACY_FILES: &[&str] = &[
        "settings.json",
        "bookmarks.json",
        "history.jsonl",
        "session.json",
        "session.conf",
        "last-session.conf",
        "shortcuts.json",
        "onboarding.conf",
        "layout.conf",
        "vim.conf",
        "logins.json",
        "autofill.json",
        "form-history.json",
        "site-settings.json",
        "zendia-yank.json",
        "persdict.dat",
        "upload-dirs.json",
        "update-state.json",
        "zendia.json",
    ];
    let has_any_legacy = LEGACY_FILES.iter().any(|name| legacy_dir.join(name).is_file())
        || legacy_dir.join("downloads").is_dir()
        || legacy_dir.join("zendia").is_dir();
    if !has_any_legacy {
        return;
    }
    if fs::create_dir_all(dest_zendia_dir).is_err() {
        return;
    }
    for name in LEGACY_FILES {
        let src = legacy_dir.join(name);
        if src.is_file() {
            let _ = fs::copy(&src, dest_zendia_dir.join(name));
        }
    }
    for subdir in ["downloads", "zendia", "dictionaries"] {
        let src = legacy_dir.join(subdir);
        if src.is_dir() {
            let _ = copy_dir_recursive(&src, &dest_zendia_dir.join(subdir), &[]);
        }
    }
}

fn create_dir_private(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

impl ProfilesRegistry {
    /// Path to `profiles.json` inside `config_root`.
    pub fn registry_path(config_root: &Path) -> PathBuf {
        config_root.join(PROFILES_REGISTRY_FILE)
    }

    /// Directory where new managed profiles are created by default (`<data_root>/profiles`).
    pub fn profiles_dir(data_root: &Path) -> PathBuf {
        data_root.join("profiles")
    }

    /// Loads `profiles.json` or initializes it with `"Default (release)"` if absent or empty.
    pub fn load_or_init(config_root: &Path, data_root: &Path) -> Self {
        let path = Self::registry_path(config_root);
        let mut registry = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<ProfilesRegistry>(&raw).ok())
            .unwrap_or_default();
        registry.version = PROFILES_REGISTRY_VERSION;

        let mut dirty = false;
        if registry.profiles.is_empty() {
            let id = "default-release".to_string();
            let root_dir = Self::profiles_dir(data_root).join(&id);
            let _ = create_dir_private(&root_dir);
            seed_initial_profile_from_legacy(config_root, &root_dir.join(ZENDIA_SUBDIR));
            seed_initial_engine_from_legacy(config_root, data_root, &root_dir);
            let _ = create_dir_private(&root_dir.join(ZENDIA_SUBDIR));
            registry.profiles.push(ProfileEntry {
                id,
                name: DEFAULT_FIRST_PROFILE_NAME.to_string(),
                path: root_dir,
                is_default: true,
                created_at_unix: now_unix_secs(),
            });
            registry.start_with_last_profile = true;
            dirty = true;
        } else if !registry.profiles.iter().any(|p| p.is_default) {
            registry.profiles[0].is_default = true;
            dirty = true;
        }
        if dirty {
            let _ = registry.save(config_root);
        }
        registry
    }

    /// Atomically persists `profiles.json`.
    pub fn save(&self, config_root: &Path) -> Result<(), String> {
        fs::create_dir_all(config_root).map_err(|e| format!("unable to create {}: {e}", config_root.display()))?;
        let path = Self::registry_path(config_root);
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, text).map_err(|e| format!("unable to write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path).map_err(|e| format!("unable to commit {}: {e}", path.display()))
    }

    /// Returns the default profile (or the first profile if none is marked).
    pub fn default_profile(&self) -> Option<&ProfileEntry> {
        self.profiles
            .iter()
            .find(|p| p.is_default)
            .or_else(|| self.profiles.first())
    }

    /// Looks up a profile by display name (case-insensitive, matching Firefox `-P <name>`) or by id.
    pub fn find_by_name(&self, name: &str) -> Option<&ProfileEntry> {
        let query = name.trim().to_lowercase();
        self.profiles
            .iter()
            .find(|p| p.name.to_lowercase() == query || p.id.to_lowercase() == query)
    }

    /// Looks up a profile by id.
    pub fn find_by_id(&self, id: &str) -> Option<&ProfileEntry> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Whether startup should show the Profile Picker window.
    ///
    /// - Always shown when `-P` / `--ProfileManager` is passed.
    /// - Shown on bare startup when at least two profiles exist and `"Use the selected profile without asking at
    ///   startup"` (`start_with_last_profile`) is unchecked.
    pub fn should_show_picker(&self, explicit_manager_flag: bool) -> bool {
        if explicit_manager_flag {
            return true;
        }
        self.profiles.len() >= 2 && !self.start_with_last_profile
    }

    /// Creates a new profile, creates its directory on disk, and persists the registry.
    ///
    /// When a second profile is added (`1 -> 2`), `start_with_last_profile` flips to `false` so subsequent starts show
    /// the picker unless the user checks `"Use the selected profile without asking at startup"`.
    pub fn create_profile(
        &mut self,
        config_root: &Path,
        data_root: &Path,
        name: &str,
        custom_dir: Option<PathBuf>,
    ) -> Result<ProfileEntry, String> {
        let valid_name = validate_profile_name(name, &self.profiles, None)?;
        let slug = sanitize_folder_slug(&valid_name);
        let id = format!("{}.{slug}", generate_salt());
        let root_dir = match custom_dir {
            Some(dir) if !dir.as_os_str().is_empty() => {
                if dir.is_absolute() {
                    dir
                } else {
                    std::env::current_dir().map(|cwd| cwd.join(&dir)).unwrap_or(dir)
                }
            }
            _ => Self::profiles_dir(data_root).join(&id),
        };
        create_dir_private(&root_dir)
            .map_err(|e| format!("Profile couldn't be created. Probably the chosen folder isn't writable. ({e})"))?;
        create_dir_private(&root_dir.join(ZENDIA_SUBDIR))
            .map_err(|e| format!("Profile couldn't be created. Probably the chosen folder isn't writable. ({e})"))?;
        let canonical = fs::canonicalize(&root_dir).unwrap_or(root_dir);
        let was_single = self.profiles.len() == 1;
        let is_first = self.profiles.is_empty();
        let entry = ProfileEntry {
            id,
            name: valid_name,
            path: canonical,
            is_default: is_first,
            created_at_unix: now_unix_secs(),
        };
        self.profiles.push(entry.clone());
        if was_single {
            self.start_with_last_profile = false;
        }
        self.save(config_root)?;
        Ok(entry)
    }

    /// Renames a profile without moving its directory on disk (matching Firefox `profileSelection.js`).
    pub fn rename_profile(&mut self, config_root: &Path, id: &str, new_name: &str) -> Result<ProfileEntry, String> {
        if self.find_by_id(id).is_none() {
            return Err(format!("Profile `{id}` was not found."));
        }
        let valid_name = validate_profile_name(new_name, &self.profiles, Some(id))?;
        let entry = self
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| format!("Profile `{id}` was not found."))?;
        entry.name = valid_name;
        let updated = entry.clone();
        self.save(config_root)?;
        Ok(updated)
    }

    /// Deletes a profile from the registry and optionally deletes its folder on disk.
    pub fn delete_profile(
        &mut self,
        config_root: &Path,
        id: &str,
        delete_files: bool,
        active_profile_id: Option<&str>,
    ) -> Result<(), String> {
        let Some(index) = self.profiles.iter().position(|p| p.id == id) else {
            return Err(format!("Profile `{id}` was not found."));
        };
        if active_profile_id == Some(id) || is_profile_locked_by_another_process(&self.profiles[index].path) {
            return Err("Profile couldn't be deleted as it may be in use.".to_string());
        }
        let removed = self.profiles.remove(index);
        if removed.is_default
            && let Some(first) = self.profiles.first_mut()
        {
            first.is_default = true;
        }
        if self.profiles.len() <= 1 {
            self.start_with_last_profile = true;
        }
        if delete_files && removed.path.exists() {
            fs::remove_dir_all(&removed.path)
                .map_err(|e| format!("Profile couldn't be deleted as it may be in use. ({e})"))?;
        }
        self.save(config_root)
    }

    /// Marks `id` as the default profile.
    pub fn set_default(&mut self, config_root: &Path, id: &str) -> Result<(), String> {
        if !self.profiles.iter().any(|p| p.id == id) {
            return Err(format!("Profile `{id}` was not found."));
        }
        for p in &mut self.profiles {
            p.is_default = p.id == id;
        }
        self.save(config_root)
    }

    /// Updates `"Use the selected profile without asking at startup"` and persists.
    pub fn set_start_with_last_profile(&mut self, config_root: &Path, enabled: bool) -> Result<(), String> {
        self.start_with_last_profile = enabled;
        self.save(config_root)
    }
}

/// Parsed profile-related CLI selector before launching the Hub.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliProfileFlags {
    /// `-P` (without a profile name) or `--ProfileManager` / `--profile-manager`.
    pub open_profile_manager: bool,
    /// `--profile <name>` or `-P <name>`.
    pub profile_name: Option<String>,
    /// `--profile-path <dir>` or `-profile <dir>`.
    pub profile_path: Option<PathBuf>,
    /// `--temporary-profile`.
    pub temporary_profile: bool,
    /// Internal flag set after the standalone picker re-execs Zendia.
    pub skip_profile_picker: bool,
}

/// Decision made at CLI startup before connecting to the Hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupProfileDecision {
    /// Show the standalone Liquid Glass Profile Picker window first.
    ShowPicker,
    /// Connect to the Hub with `--profile-path <active.root_dir>` and use `active.zendia_dir`.
    LaunchProfile(ActiveProfile),
    /// Connect to the Hub with `--temporary-profile`.
    LaunchTemporary { zendia_dir_override: Option<PathBuf> },
}

/// Resolves CLI profile flags against `ProfilesRegistry` (pure logic, unit-tested).
pub fn resolve_startup_profile(
    flags: &CliProfileFlags,
    config_root: &Path,
    data_root: &Path,
    env_profile_dir: Option<&Path>,
) -> Result<StartupProfileDecision, String> {
    if flags.open_profile_manager && !flags.skip_profile_picker {
        let _ = ProfilesRegistry::load_or_init(config_root, data_root);
        return Ok(StartupProfileDecision::ShowPicker);
    }

    if flags.temporary_profile {
        return Ok(StartupProfileDecision::LaunchTemporary {
            zendia_dir_override: env_profile_dir.map(Path::to_path_buf),
        });
    }

    if let Some(raw_path) = &flags.profile_path {
        let abs = if raw_path.is_absolute() {
            raw_path.clone()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(raw_path))
                .unwrap_or_else(|_| raw_path.clone())
        };
        create_dir_private(&abs).map_err(|e| format!("unable to create profile folder {}: {e}", abs.display()))?;
        let canonical = fs::canonicalize(&abs).unwrap_or(abs);
        let zendia_dir = canonical.join(ZENDIA_SUBDIR);
        create_dir_private(&zendia_dir)
            .map_err(|e| format!("unable to create profile data folder {}: {e}", zendia_dir.display()))?;
        let name = canonical
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Custom".to_string());
        let registry = ProfilesRegistry::load_or_init(config_root, data_root);
        if let Some(matched) = registry
            .profiles
            .iter()
            .find(|p| fs::canonicalize(&p.path).unwrap_or_else(|_| p.path.clone()) == canonical)
        {
            return Ok(StartupProfileDecision::LaunchProfile(matched.to_active()));
        }
        return Ok(StartupProfileDecision::LaunchProfile(ActiveProfile {
            id: "custom".to_string(),
            name,
            root_dir: canonical,
            zendia_dir,
            temporary: false,
        }));
    }

    let mut registry = ProfilesRegistry::load_or_init(config_root, data_root);

    if let Some(name) = &flags.profile_name {
        if let Some(existing) = registry.find_by_name(name) {
            let _ = create_dir_private(&existing.path);
            let _ = create_dir_private(&existing.zendia_dir());
            return Ok(StartupProfileDecision::LaunchProfile(existing.to_active()));
        }
        let created = registry.create_profile(config_root, data_root, name, None)?;
        return Ok(StartupProfileDecision::LaunchProfile(created.to_active()));
    }

    if !flags.skip_profile_picker && registry.should_show_picker(false) {
        return Ok(StartupProfileDecision::ShowPicker);
    }

    let entry = registry
        .default_profile()
        .cloned()
        .ok_or_else(|| "No profiles available.".to_string())?;
    let _ = create_dir_private(&entry.path);
    let _ = create_dir_private(&entry.zendia_dir());
    Ok(StartupProfileDecision::LaunchProfile(entry.to_active()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_roots(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "zendia-profiles-test-{}-{}-{}",
            tag,
            std::process::id(),
            generate_salt()
        ));
        let cfg = base.join("cfg");
        let data = base.join("data");
        fs::create_dir_all(&cfg).unwrap();
        fs::create_dir_all(&data).unwrap();
        (base, cfg, data)
    }

    #[test]
    fn first_profile_is_named_default_release_and_skips_picker() {
        let (base, cfg, data) = temp_roots("first");
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        assert_eq!(reg.profiles.len(), 1);
        assert_eq!(reg.profiles[0].name, "Default (release)");
        assert!(reg.profiles[0].is_default);
        assert!(reg.start_with_last_profile);
        assert!(!reg.should_show_picker(false));
        assert!(reg.should_show_picker(true));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn adding_second_profile_triggers_picker_until_use_without_asking_checked() {
        let (base, cfg, data) = temp_roots("second");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let work = reg.create_profile(&cfg, &data, "Work", None).unwrap();
        assert_eq!(work.name, "Work");
        assert!(work.path.is_dir());
        assert!(work.zendia_dir().is_dir());
        assert!(!reg.start_with_last_profile);
        assert!(reg.should_show_picker(false));

        reg.set_start_with_last_profile(&cfg, true).unwrap();
        assert!(!reg.should_show_picker(false));
        assert!(reg.should_show_picker(true));

        // Reload from disk and verify persistence.
        let reloaded = ProfilesRegistry::load_or_init(&cfg, &data);
        assert_eq!(reloaded.profiles.len(), 2);
        assert!(reloaded.start_with_last_profile);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn profile_name_validation_matches_firefox_rules() {
        let (base, cfg, data) = temp_roots("validate");
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        assert!(validate_profile_name("   ", &reg.profiles, None).is_err());
        assert!(validate_profile_name("bad/name", &reg.profiles, None).is_err());
        assert!(validate_profile_name("bad:name", &reg.profiles, None).is_err());
        assert!(validate_profile_name("bad*name", &reg.profiles, None).is_err());
        assert!(validate_profile_name("default (release)", &reg.profiles, None).is_err());
        assert_eq!(
            validate_profile_name("Default (RELEASE)", &reg.profiles, Some(&reg.profiles[0].id)).unwrap(),
            "Default (RELEASE)"
        );
        assert_eq!(
            validate_profile_name("  Personal  ", &reg.profiles, None).unwrap(),
            "Personal"
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn rename_and_delete_profiles_with_and_without_files() {
        let (base, cfg, data) = temp_roots("crud");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let p2 = reg.create_profile(&cfg, &data, "Alpha", None).unwrap();
        let p3 = reg.create_profile(&cfg, &data, "Beta", None).unwrap();
        fs::write(p2.zendia_dir().join("marker.txt"), "keep").unwrap();
        fs::write(p3.zendia_dir().join("marker.txt"), "remove").unwrap();

        let renamed = reg.rename_profile(&cfg, &p2.id, "Alpha Renamed").unwrap();
        assert_eq!(renamed.name, "Alpha Renamed");
        assert_eq!(renamed.path, p2.path);

        // Cannot delete active profile.
        assert!(reg.delete_profile(&cfg, &p2.id, false, Some(&p2.id)).is_err());

        // Delete p2 without deleting files.
        reg.delete_profile(&cfg, &p2.id, false, None).unwrap();
        assert!(p2.zendia_dir().join("marker.txt").is_file());

        // Delete p3 WITH deleting files.
        reg.delete_profile(&cfg, &p3.id, true, None).unwrap();
        assert!(!p3.path.exists());
        assert_eq!(reg.profiles.len(), 1);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn legacy_engine_data_seeds_into_initial_default_profile() {
        let (base, cfg, data) = temp_roots("engine");
        // Zendia's roots sit in the XDG homes, beside the engine's.
        let (cfg, data) = (cfg.join("zendia"), data.join("zendia"));
        let engine_data = base.join("data").join("Ladybird").join("Profiles");
        let engine_cfg = base.join("cfg").join("Ladybird").join("Profiles");
        fs::create_dir_all(engine_data.join("default")).unwrap();
        fs::write(engine_data.join("default").join("Ladybird.db"), b"old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::create_dir_all(engine_data.join("developer").join("CrashReports")).unwrap();
        fs::create_dir_all(engine_data.join("developer").join("Extensions").join("x")).unwrap();
        fs::write(engine_data.join("developer").join("Ladybird.db"), b"cookies").unwrap();
        fs::write(
            engine_data
                .join("developer")
                .join("Extensions")
                .join("x")
                .join("m.json"),
            b"{}",
        )
        .unwrap();
        fs::create_dir_all(engine_cfg.join("developer")).unwrap();
        fs::write(engine_cfg.join("developer").join("Permissions.json"), b"{}").unwrap();

        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let root = &reg.profiles[0].path;
        let id = hub_profile_id(root);
        let copied = root
            .join("engine")
            .join("data")
            .join("Ladybird")
            .join("Profiles")
            .join(&id);
        assert_eq!(fs::read(copied.join("Ladybird.db")).unwrap(), b"cookies");
        assert!(copied.join("Extensions").join("x").join("m.json").is_file());
        assert!(!copied.join("CrashReports").exists());
        let copied_cfg = root
            .join("engine")
            .join("config")
            .join("Ladybird")
            .join("Profiles")
            .join(&id);
        assert!(copied_cfg.join("Permissions.json").is_file());
        // The legacy data stays where it was.
        assert!(engine_data.join("developer").join("Ladybird.db").is_file());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn legacy_engine_settings_alone_seed_into_initial_default_profile() {
        let (base, cfg, data) = temp_roots("engine-cfg");
        let (cfg, data) = (cfg.join("zendia"), data.join("zendia"));
        let engine_cfg = base.join("cfg").join("Ladybird").join("Profiles").join("developer");
        fs::create_dir_all(&engine_cfg).unwrap();
        fs::write(engine_cfg.join("Settings.json"), br#"{"firstRunComplete":true}"#).unwrap();

        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let root = &reg.profiles[0].path;
        let copied = root
            .join("engine")
            .join("config")
            .join("Ladybird")
            .join("Profiles")
            .join(hub_profile_id(root));
        assert!(copied.join("Settings.json").is_file());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn legacy_files_seed_into_initial_default_profile() {
        let (base, cfg, data) = temp_roots("legacy");
        fs::write(cfg.join("settings.json"), r#"{"vim_enabled":false}"#).unwrap();
        fs::write(cfg.join("bookmarks.json"), r#"{"version":1}"#).unwrap();
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let zendia_dir = reg.profiles[0].zendia_dir();
        assert!(zendia_dir.join("settings.json").is_file());
        assert!(zendia_dir.join("bookmarks.json").is_file());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn cli_profile_resolution_isolates_named_and_path_profiles() {
        let (base, cfg, data) = temp_roots("cli");
        let d1 = resolve_startup_profile(
            &CliProfileFlags {
                profile_name: Some("Alpha".to_string()),
                ..Default::default()
            },
            &cfg,
            &data,
            None,
        )
        .unwrap();
        let d2 = resolve_startup_profile(
            &CliProfileFlags {
                profile_name: Some("Beta".to_string()),
                ..Default::default()
            },
            &cfg,
            &data,
            None,
        )
        .unwrap();
        let (StartupProfileDecision::LaunchProfile(a), StartupProfileDecision::LaunchProfile(b)) = (d1, d2) else {
            panic!("expected LaunchProfile for both");
        };
        assert_ne!(a.root_dir, b.root_dir);
        assert_ne!(a.zendia_dir, b.zendia_dir);

        // Bare startup now shows the picker because >1 profile exists.
        let bare = resolve_startup_profile(&CliProfileFlags::default(), &cfg, &data, None).unwrap();
        assert_eq!(bare, StartupProfileDecision::ShowPicker);

        // Explicit --profile-path uses that directory.
        let custom = base.join("custom-prof");
        let c = resolve_startup_profile(
            &CliProfileFlags {
                profile_path: Some(custom.clone()),
                ..Default::default()
            },
            &cfg,
            &data,
            None,
        )
        .unwrap();
        let StartupProfileDecision::LaunchProfile(cp) = c else {
            panic!("expected custom profile");
        };
        assert_eq!(cp.root_dir, fs::canonicalize(&custom).unwrap());
        assert_eq!(cp.zendia_dir, cp.root_dir.join(ZENDIA_SUBDIR));
        let _ = fs::remove_dir_all(&base);
    }
}
