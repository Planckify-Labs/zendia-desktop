/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! User profiles. A profile is a browser of its own, with its own spaces, logins, extensions and settings
//! (`Documentation/Profiles.md`). Here are the one active profile's directory for every Zendia store, the list of
//! profiles (`profiles.json`), and which of them a start of Zendia opens.
//!
//! Layout per profile root directory `<profile_root>`:
//! - `<profile_root>/{config,data,cache,runtime}` — owned by Ladybird's Hub (`--profile-path <profile_root>`).
//! - `<profile_root>/zendia/` — owned by Zendia's core (`settings.json`, `bookmarks.json`, `history.jsonl`,
//!   `session.json`, `shortcuts.json`, `logins.json`, `autofill.json`, `form-history.json`, `site-settings.json`,
//!   `onboarding.conf`, `layout.conf`, `vim.conf`, `zendia-yank.json`, `persdict.dat`, `upload-dirs.json`,
//!   `downloads/`, `update-state.json`).

pub mod avatar;
pub mod copy;
pub mod look;

use look::{ProfileColour, ProfileLook, ProfileSymbol, look_for_name};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// The id of the profile Zendia makes at its first start.
/// The toolbar item that shows this browser's mark, there once there are profiles to tell apart.
pub const MARK_ITEM_ID: &str = "builtin.profile";
const FIRST_PROFILE_ID: &str = "default-release";

/// Its name, until somebody gives it another.
pub const FIRST_PROFILE_NAME: &str = "Personal";

/// What it was called before profiles had marks. It's renamed when the list is read, and still found by this name.
const FORMER_FIRST_PROFILE_NAME: &str = "Default (release)";

/// Subdirectory inside a profile root where Zendia stores its own configuration and profile data.
pub const ZENDIA_SUBDIR: &str = "zendia";
/// Where the engine keeps its part of a profile.
const ENGINE_SUBDIR: &str = "engine";

/// Registry file stored under the user's XDG config root (`<config_home>/zendia/profiles.json`).
pub const PROFILES_REGISTRY_FILE: &str = "profiles.json";

/// Current schema version of `profiles.json`.
pub const PROFILES_REGISTRY_VERSION: u32 = 1;

/// The most characters a profile's name has.
pub const MAX_PROFILE_NAME_CHARS: usize = 40;

/// Lies in a profile that was made and not used yet, with the id of the profile it was made from. Until it's gone, the
/// profile's first tab offers to copy things from there.
const NEW_PROFILE_FILE: &str = "new-profile.json";
/// Holds the colour somebody just picked for the profile, until its window has taken it.
const PICKED_COLOUR_FILE: &str = "picked-colour";

/// [`ActiveProfile::id`] of a folder that isn't in the list of profiles.
const LOOSE_ID: &str = "custom";

/// The mark of such a folder, once somebody picked one. Profiles in the list have theirs there.
const LOOSE_LOOK_FILE: &str = "profile-look.json";

/// Its modification time is when a window of the profile last came to the front.
const LAST_USED_FILE: &str = "last-used";

/// Alphabet of the random part of a profile's id.
const SALT_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz1234567890";

/// Process-wide active profile for the current Zendia instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveProfile {
    /// Registry id when launched from a managed profile, or `"custom"` / `"temporary"`.
    pub id: String,
    /// Human-readable profile name (e.g. `"Personal"`, `"Work"`, `"Temporary"`).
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
        keyring_scope_of(&self.zendia_dir)
    }

    /// The profile as if it were in the list, for a folder given with `--profile-path` that isn't. It's named after the
    /// folder, and has the mark that goes with that until somebody picks another.
    pub fn loose_entry(&self) -> Option<ProfileEntry> {
        let look = || serde_json::from_slice(&fs::read(self.zendia_dir.join(LOOSE_LOOK_FILE)).ok()?).ok();
        (self.id == LOOSE_ID).then(|| ProfileEntry {
            id: self.id.clone(),
            name: self.name.clone(),
            path: self.root_dir.clone(),
            is_default: false,
            created_at_unix: 0,
            look: look(),
        })
    }
}

/// Changes the mark of a folder that isn't in the list. Its name stays the folder's.
pub fn edit_loose_look(
    mut entry: ProfileEntry,
    symbol: Option<ProfileSymbol>,
    colour: Option<ProfileColour>,
) -> Result<(), String> {
    entry.change_look(symbol, colour);
    let file = entry.zendia_dir().join(LOOSE_LOOK_FILE);
    let json = serde_json::to_vec_pretty(&entry.look()).map_err(|error| error.to_string())?;
    fs::write(&file, json).map_err(|error| format!("unable to write {}: {error}", file.display()))?;
    entry.note_picked_colour(colour);
    Ok(())
}

/// [`ActiveProfile::keyring_scope`] of the profile whose own files are in `zendia_dir`.
pub fn keyring_scope_of(zendia_dir: &Path) -> String {
    let canonical = fs::canonicalize(zendia_dir).unwrap_or_else(|_| zendia_dir.to_path_buf());
    let digest = Sha256::digest(canonical.to_string_lossy().as_bytes());
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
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
    /// Its mark. Missing in a list written before profiles had one, which gets it when it's read.
    #[serde(default)]
    pub look: Option<ProfileLook>,
}

impl ProfileEntry {
    pub fn look(&self) -> ProfileLook {
        let mut look = self.look.unwrap_or_else(|| look_for_name(&self.name, &[]));
        if look.symbol == ProfileSymbol::Unset {
            look.symbol = look_for_name(&self.name, &[]).symbol;
        }
        look
    }

    fn change_look(&mut self, symbol: Option<ProfileSymbol>, colour: Option<ProfileColour>) {
        let look = self.look();
        self.look = Some(ProfileLook {
            symbol: symbol.unwrap_or(look.symbol),
            colour: colour.unwrap_or(look.colour),
        });
    }

    /// Its window follows, and that may be another browser's, or open later.
    fn note_picked_colour(&self, colour: Option<ProfileColour>) {
        if let Some(colour) = colour {
            let _ = fs::write(self.zendia_dir().join(PICKED_COLOUR_FILE), colour.as_str());
        }
    }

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

    /// Whether a browser has this profile right now.
    pub fn is_open(&self) -> bool {
        is_profile_locked_by_another_process(&self.path)
    }

    /// When a window of this profile last came to the front.
    fn last_used(&self) -> Option<SystemTime> {
        fs::metadata(self.zendia_dir().join(LAST_USED_FILE))
            .and_then(|metadata| metadata.modified())
            .ok()
    }
}

/// The folders that go with the profile in `root`: all of it, or only what a browser put there when somebody else's
/// files are in it too. Earlier versions let people pick any folder for a profile.
fn folders_to_delete(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let is_ours = |name: &std::ffi::OsStr| name == ZENDIA_SUBDIR || name == ENGINE_SUBDIR || name == "runtime";
    let (ours, others): (Vec<_>, Vec<_>) = entries.flatten().partition(|entry| is_ours(&entry.file_name()));
    if others.is_empty() {
        vec![root.to_path_buf()]
    } else {
        ours.into_iter().map(|entry| entry.path()).collect()
    }
}

/// Persisted list of user profiles (`profiles.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProfilesRegistry {
    pub version: u32,
    /// Whether to ask which profile to open when Zendia starts and none is open. Only counts with several profiles.
    // NB: Earlier versions kept `start_with_last_profile` here, which making a second profile turned off by itself.
    //     Nobody asked for that, so it isn't read any more.
    pub ask_at_startup: bool,
    pub profiles: Vec<ProfileEntry>,
}

impl Default for ProfilesRegistry {
    fn default() -> Self {
        Self {
            version: PROFILES_REGISTRY_VERSION,
            ask_at_startup: false,
            profiles: Vec::new(),
        }
    }
}

/// The profiles as the views show them, in `BrowserModel`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileManagerState {
    /// The profile this browser has, `"custom"` for a folder that isn't in the list, or `"temporary"`.
    pub active_profile_id: Option<String>,
    pub active_profile_name: String,
    pub active_profile_dir: String,
    pub temporary: bool,
    pub ask_at_startup: bool,
    pub profiles: Vec<ProfileSummary>,
    /// The profile this browser has, if that's a folder that isn't in the list.
    pub loose: Option<ProfileSummary>,
    /// The profile whose window is being closed so it can be deleted.
    pub deleting: Option<String>,
    pub last_error: Option<String>,
    /// Set while this profile was made and not used yet.
    pub new_start: Option<copy::NewProfileStart>,
}

impl ProfileManagerState {
    /// The profile this browser has. None for a temporary one, which has no mark.
    pub fn active(&self) -> Option<&ProfileSummary> {
        self.profiles
            .iter()
            .find(|profile| profile.is_active)
            .or(self.loose.as_ref())
    }

    pub fn default_profile(&self) -> Option<&ProfileSummary> {
        self.profiles
            .iter()
            .find(|profile| profile.is_default)
            .or(self.profiles.first())
    }

    /// Whether there are profiles to tell apart. With only one, nothing in the browser speaks of profiles.
    pub fn are_several(&self) -> bool {
        self.profiles.len() > 1
    }

    /// The profile somebody means by `name`.
    pub fn named(&self, name: &str) -> Option<&ProfileSummary> {
        let name = clean_profile_name(name)?.to_lowercase();
        self.profiles.iter().find(|profile| profile.name.to_lowercase() == name)
    }

    /// The mark a new profile named `name` gets.
    pub fn look_for(&self, name: &str) -> ProfileLook {
        let taken: Vec<_> = self.profiles.iter().map(|profile| profile.look).collect();
        look_for_name(name, &taken)
    }

    /// The names offered for a new profile, without those that are taken.
    pub fn suggested_names(&self) -> Vec<&'static str> {
        look::SUGGESTED_NAMES
            .into_iter()
            .filter(|name| self.named(name).is_none())
            .take(look::SUGGESTIONS_SHOWN)
            .collect()
    }
}

/// A profile as the views show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    pub look: ProfileLook,
    pub path: String,
    pub is_default: bool,
    /// Whether this browser has it.
    pub is_active: bool,
    /// Whether any browser has it.
    pub in_use: bool,
}

impl ProfileSummary {
    pub fn from_entry(entry: &ProfileEntry, active_id: Option<&str>) -> Self {
        let is_active = active_id == Some(entry.id.as_str());
        Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            look: entry.look(),
            path: entry.path.to_string_lossy().into_owned(),
            is_default: entry.is_default,
            is_active,
            in_use: is_active || entry.is_open(),
        }
    }
}

/// `raw` as a profile's name, or `None` when nothing is left of it. Any character is welcome: the profile's folder
/// has a name of its own.
pub fn clean_profile_name(raw: &str) -> Option<String> {
    let words: Vec<&str> = raw
        .split(|character: char| character.is_whitespace() || character.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    let name: String = words.join(" ").chars().take(MAX_PROFILE_NAME_CHARS).collect();
    let name = name.trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

/// Eight random letters and digits.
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

/// `path` with its links followed, in the form that every program takes.
///
/// Windows answers with `\\?\C:\...`, and in a path of that form it takes a `/` for a part of a name. The engine joins
/// paths with `/`, so it can't use such a folder at all.
fn real_path(path: PathBuf) -> PathBuf {
    plain_path(fs::canonicalize(&path).unwrap_or(path))
}

/// `path` without the `\\?\` that Windows puts in front of a path it has looked up.
fn plain_path(path: PathBuf) -> PathBuf {
    if !cfg!(windows) {
        return path;
    }
    match path.to_str().and_then(without_verbatim_prefix) {
        Some(plain) => PathBuf::from(plain),
        None => path,
    }
}

/// None for a path that has no such prefix, or that has no other form.
fn without_verbatim_prefix(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\?\")?;
    if let Some(share) = rest.strip_prefix(r"UNC\") {
        return Some(format!(r"\\{share}"));
    }
    let drive = rest.as_bytes();
    (drive.len() >= 3 && drive[0].is_ascii_alphabetic() && &drive[1..3] == br":\").then(|| rest.to_string())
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
    let engine = profile_root.join(ENGINE_SUBDIR);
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

/// Copies legacy pre-profiles Zendia files from `legacy_dir` into `dest_zendia_dir` once when creating the first
/// profile so existing users keep their settings, bookmarks, history, sessions, and shortcuts.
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

/// What a new profile is made with. Everything in it has an answer of its own when left out.
#[derive(Clone, Debug, Default)]
pub struct NewProfile<'a> {
    /// Empty for a numbered one, such as "Profile 2".
    pub name: &'a str,
    pub symbol: Option<ProfileSymbol>,
    pub colour: Option<ProfileColour>,
    /// The folder to keep it in, instead of one of our own.
    pub directory: Option<PathBuf>,
    /// The id of the profile it's made from, whose things it can copy. The default one when left out.
    pub from: Option<&'a str>,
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

    /// Reads `profiles.json`, and makes the first profile when there is none yet.
    pub fn load_or_init(config_root: &Path, data_root: &Path) -> Self {
        let path = Self::registry_path(config_root);
        let mut registry = fs::read_to_string(&path)
            .ok()
            .and_then(|raw| serde_json::from_str::<ProfilesRegistry>(&raw).ok())
            .unwrap_or_default();
        registry.version = PROFILES_REGISTRY_VERSION;

        let mut dirty = false;
        if registry.profiles.is_empty() {
            let id = FIRST_PROFILE_ID.to_string();
            let root_dir = Self::profiles_dir(data_root).join(&id);
            let _ = create_dir_private(&root_dir);
            seed_initial_profile_from_legacy(config_root, &root_dir.join(ZENDIA_SUBDIR));
            seed_initial_engine_from_legacy(config_root, data_root, &root_dir);
            let _ = create_dir_private(&root_dir.join(ZENDIA_SUBDIR));
            registry.profiles.push(ProfileEntry {
                id,
                name: FIRST_PROFILE_NAME.to_string(),
                path: root_dir,
                is_default: true,
                created_at_unix: now_unix_secs(),
                look: None,
            });
            dirty = true;
        } else if !registry.profiles.iter().any(|p| p.is_default) {
            registry.profiles[0].is_default = true;
            dirty = true;
        }
        if registry.named(FIRST_PROFILE_NAME).is_none()
            && let Some(first) = registry
                .profiles
                .iter_mut()
                .find(|p| p.id == FIRST_PROFILE_ID && p.name == FORMER_FIRST_PROFILE_NAME)
        {
            first.name = FIRST_PROFILE_NAME.to_string();
            dirty = true;
        }
        // Builds from before 2026-12-23 wrote down paths here that the engine can't use.
        for profile in &mut registry.profiles {
            let plain = plain_path(profile.path.clone());
            if plain != profile.path {
                profile.path = plain;
                dirty = true;
            }
        }
        for index in 0..registry.profiles.len() {
            let look = registry.profiles[index].look;
            if look.is_none_or(|look| look.symbol == ProfileSymbol::Unset) {
                let given = look_for_name(&registry.profiles[index].name, &registry.looks());
                registry.profiles[index].look = Some(ProfileLook {
                    symbol: given.symbol,
                    colour: look.map_or(given.colour, |look| look.colour),
                });
                dirty = true;
            }
        }
        if dirty {
            let _ = registry.save(config_root);
        }
        registry
    }

    /// Reads the list, lets `change` change it, and writes it. Every open profile is a process of its own with the same
    /// list, so only one of them changes it at a time.
    pub fn update<T>(
        config_root: &Path,
        data_root: &Path,
        change: impl FnOnce(&mut Self) -> Result<T, String>,
    ) -> Result<T, String> {
        let _ = fs::create_dir_all(config_root);
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(config_root.join("profiles.lock"))
            .ok()
            .filter(|file| file.lock().is_ok());
        let result = change(&mut Self::load_or_init(config_root, data_root));
        drop(lock);
        result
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

    /// The profile that opens by itself: the first one made, until somebody makes another the default. Using a profile
    /// never changes this.
    pub fn default_profile(&self) -> Option<&ProfileEntry> {
        self.profiles
            .iter()
            .find(|p| p.is_default)
            .or_else(|| self.profiles.first())
    }

    /// The profile somebody means by `name` on a command line: by its name in any case, or its id.
    pub fn find_by_name(&self, name: &str) -> Option<&ProfileEntry> {
        let query = name.trim().to_lowercase();
        self.named(name)
            .or_else(|| self.profiles.iter().find(|p| p.id.to_lowercase() == query))
            .or_else(|| {
                (query == FORMER_FIRST_PROFILE_NAME.to_lowercase())
                    .then(|| self.find_by_id(FIRST_PROFILE_ID))
                    .flatten()
            })
    }

    /// Looks up a profile by id.
    pub fn find_by_id(&self, id: &str) -> Option<&ProfileEntry> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// The profile named `name`, in any case.
    pub fn named(&self, name: &str) -> Option<&ProfileEntry> {
        let name = clean_profile_name(name)?.to_lowercase();
        self.profiles.iter().find(|p| p.name.to_lowercase() == name)
    }

    /// The profile that is open and whose window was used last.
    pub fn last_used_open_profile(&self) -> Option<&ProfileEntry> {
        self.profiles
            .iter()
            .filter(|profile| profile.is_open())
            .max_by_key(|profile| (profile.last_used(), profile.is_default))
    }

    fn looks(&self) -> Vec<ProfileLook> {
        self.profiles.iter().filter_map(|profile| profile.look).collect()
    }

    /// The next numbered name that is free.
    fn numbered_name(&self) -> String {
        (self.profiles.len() + 1..)
            .map(|number| format!("Profile {number}"))
            .find(|name| self.named(name).is_none())
            .unwrap_or_default()
    }

    /// Makes a profile: its folder, and its place at the end of the list. The default stays the one it was.
    pub fn create_profile(
        &mut self,
        config_root: &Path,
        data_root: &Path,
        new: NewProfile,
    ) -> Result<ProfileEntry, String> {
        let name = clean_profile_name(new.name).unwrap_or_else(|| self.numbered_name());
        if let Some(twin) = self.named(&name) {
            return Err(already_have(&twin.name));
        }
        let guessed = look_for_name(&name, &self.looks());
        let look = ProfileLook {
            symbol: new.symbol.unwrap_or(guessed.symbol),
            colour: new.colour.unwrap_or(guessed.colour),
        };
        let id = format!("{}.{}", generate_salt(), sanitize_folder_slug(&name));
        let root_dir = match new.directory {
            Some(dir) if !dir.as_os_str().is_empty() => {
                if dir.is_absolute() {
                    dir
                } else {
                    std::env::current_dir().map(|cwd| cwd.join(&dir)).unwrap_or(dir)
                }
            }
            _ => Self::profiles_dir(data_root).join(&id),
        };
        let zendia_dir = root_dir.join(ZENDIA_SUBDIR);
        // NB: A folder that has a browser's things in it already is taken as it is, and has nothing new about it.
        let is_new = !zendia_dir.exists();
        create_dir_private(&root_dir)
            .and_then(|()| create_dir_private(&zendia_dir))
            .map_err(|error| format!("{name} couldn’t be made: {error}."))?;
        let from = new
            .from
            .and_then(|id| self.find_by_id(id))
            .or_else(|| self.default_profile())
            .map(|giver| giver.id.clone());
        if is_new && let Some(from) = from {
            let record = NewProfileRecord { from };
            let _ = serde_json::to_vec(&record)
                .map_err(io::Error::other)
                .and_then(|bytes| fs::write(zendia_dir.join(NEW_PROFILE_FILE), bytes));
        }
        let entry = ProfileEntry {
            id,
            name,
            path: real_path(root_dir),
            is_default: self.profiles.is_empty(),
            created_at_unix: now_unix_secs(),
            look: Some(look),
        };
        self.profiles.push(entry.clone());
        self.save(config_root)?;
        Ok(entry)
    }

    /// Changes a profile's name and mark, or what's given of them. Its folder stays where it is.
    pub fn edit_profile(
        &mut self,
        config_root: &Path,
        id: &str,
        name: Option<&str>,
        symbol: Option<ProfileSymbol>,
        colour: Option<ProfileColour>,
    ) -> Result<ProfileEntry, String> {
        let name = match name {
            Some(name) => Some(clean_profile_name(name).ok_or("A profile needs a name.")?),
            None => None,
        };
        if let Some(twin) = name.as_deref().and_then(|name| self.named(name))
            && twin.id != id
        {
            return Err(already_have(&twin.name));
        }
        let entry = self
            .profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| not_found(id))?;
        if let Some(name) = name {
            entry.name = name;
        }
        entry.change_look(symbol, colour);
        let changed = entry.clone();
        self.save(config_root)?;
        changed.note_picked_colour(colour);
        Ok(changed)
    }

    /// Why the profile `id` can't be deleted by the browser that has `active_id`, if it can't.
    pub fn reason_to_keep(&self, id: &str, active_id: Option<&str>) -> Option<String> {
        if self.find_by_id(id).is_none() {
            return Some(not_found(id));
        }
        if self.profiles.len() < 2 {
            return Some("Your only profile stays.".to_string());
        }
        (active_id == Some(id)).then(|| "To delete it, use another profile’s window.".to_string())
    }

    /// Takes a profile that isn't open off the list, and with `delete_files` its folder with it. The default goes to
    /// the oldest profile left.
    pub fn delete_profile(
        &mut self,
        config_root: &Path,
        id: &str,
        delete_files: bool,
        active_profile_id: Option<&str>,
    ) -> Result<(), String> {
        if let Some(reason) = self.reason_to_keep(id, active_profile_id) {
            return Err(reason);
        }
        let index = self
            .profiles
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| not_found(id))?;
        if self.profiles[index].is_open() {
            return Err(format!("{} is still open.", self.profiles[index].name));
        }
        // NB: The folder gets out of the way in one step first, so a profile that can't be deleted is still whole.
        let mut doomed = Vec::new();
        for folder in delete_files
            .then(|| folders_to_delete(&self.profiles[index].path))
            .unwrap_or_default()
        {
            let aside = folder.with_extension("deleted");
            fs::rename(&folder, &aside)
                .map_err(|error| format!("{} couldn’t be deleted: {error}.", self.profiles[index].name))?;
            doomed.push(aside);
        }
        let removed = self.profiles.remove(index);
        if removed.is_default
            && let Some(oldest) = self.profiles.iter_mut().min_by_key(|p| p.created_at_unix)
        {
            oldest.is_default = true;
        }
        if self.profiles.len() < 2 {
            self.ask_at_startup = false;
        }
        self.save(config_root)?;
        for folder in doomed {
            fs::remove_dir_all(&folder).map_err(|error| {
                format!(
                    "{} is gone, but files of it are left in {}: {error}.",
                    removed.name,
                    folder.display()
                )
            })?;
        }
        Ok(())
    }

    /// Marks `id` as the default profile.
    pub fn set_default(&mut self, config_root: &Path, id: &str) -> Result<(), String> {
        if self.find_by_id(id).is_none() {
            return Err(not_found(id));
        }
        for p in &mut self.profiles {
            p.is_default = p.id == id;
        }
        self.save(config_root)
    }

    pub fn set_ask_at_startup(&mut self, config_root: &Path, enabled: bool) -> Result<(), String> {
        self.ask_at_startup = enabled;
        self.save(config_root)
    }
}

fn already_have(name: &str) -> String {
    format!("You already have {name}.")
}

fn not_found(id: &str) -> String {
    format!("There is no profile `{id}`.")
}

/// What [`NEW_PROFILE_FILE`] holds.
#[derive(Serialize, Deserialize)]
struct NewProfileRecord {
    from: String,
}

/// The id of the profile that the unused one in `zendia_dir` was made from.
pub fn made_from(zendia_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(zendia_dir.join(NEW_PROFILE_FILE)).ok()?;
    serde_json::from_str::<NewProfileRecord>(&text)
        .ok()
        .map(|record| record.from)
}

/// The profile in `zendia_dir` is in use from now on.
pub fn note_no_longer_new(zendia_dir: &Path) {
    let _ = fs::remove_file(zendia_dir.join(NEW_PROFILE_FILE));
}

/// The colour picked for the profile in `zendia_dir` that its window hasn't taken yet. It's asked for once.
pub fn take_picked_colour(zendia_dir: &Path) -> Option<ProfileColour> {
    let file = zendia_dir.join(PICKED_COLOUR_FILE);
    let colour = ProfileColour::parse(&fs::read_to_string(&file).ok()?);
    let _ = fs::remove_file(file);
    colour
}

/// A window of the active profile came to the front.
pub fn note_used() {
    let Some(file) = active_profile_file(LAST_USED_FILE).and_then(|path| {
        fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .ok()
    }) else {
        return;
    };
    let _ = file.set_modified(SystemTime::now());
}

/// Parsed profile-related CLI selector before launching the Hub.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CliProfileFlags {
    /// `-P` (without a profile name) or `--ProfileManager` / `--profile-manager`: ask, whatever the setting says.
    pub open_profile_manager: bool,
    /// `--profile <name>` or `-P <name>`.
    pub profile_name: Option<String>,
    /// `--profile-path <dir>` or `-profile <dir>`.
    pub profile_path: Option<PathBuf>,
    /// `--temporary-profile`.
    pub temporary_profile: bool,
    /// Never ask, as when Zendia starts again by itself after an update.
    pub skip_profile_picker: bool,
    /// Whether this start is to open a link or a file.
    pub opens_link: bool,
}

/// Decision made at CLI startup before connecting to the Hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StartupProfileDecision {
    /// Ask which profile to open.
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
        let canonical = real_path(abs);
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
            .find(|p| real_path(p.path.clone()) == canonical)
        {
            return Ok(StartupProfileDecision::LaunchProfile(matched.to_active()));
        }
        return Ok(StartupProfileDecision::LaunchProfile(ActiveProfile {
            id: LOOSE_ID.to_string(),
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
        let created = registry.create_profile(
            config_root,
            data_root,
            NewProfile {
                name,
                ..NewProfile::default()
            },
        )?;
        return Ok(StartupProfileDecision::LaunchProfile(created.to_active()));
    }

    let mut entry = registry.default_profile();
    if !flags.skip_profile_picker && registry.profiles.len() > 1 {
        let last_used = registry.last_used_open_profile();
        if registry.ask_at_startup && last_used.is_none() {
            return Ok(StartupProfileDecision::ShowPicker);
        }
        // A link goes to the window that was used last, as with any other browser. So does a start by somebody who
        // wants to be asked: there's a window open already, which is no moment to ask.
        if flags.opens_link || registry.ask_at_startup {
            entry = last_used.or(entry);
        }
    }
    let entry = entry.cloned().ok_or_else(|| "No profiles available.".to_string())?;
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

    fn named(name: &str) -> NewProfile<'_> {
        NewProfile {
            name,
            ..NewProfile::default()
        }
    }

    fn opened(flags: &CliProfileFlags, cfg: &Path, data: &Path) -> Option<String> {
        match resolve_startup_profile(flags, cfg, data, None).unwrap() {
            StartupProfileDecision::LaunchProfile(profile) => Some(profile.name),
            _ => None,
        }
    }

    /// Leaves the sign of a browser that has `profile`, whose window was used `seconds` after the epoch.
    fn pretend_open(profile: &ProfileEntry, seconds: u64) {
        let runtime = profile.path.join("runtime");
        fs::create_dir_all(&runtime).unwrap();
        fs::write(runtime.join("Hub.pid"), std::process::id().to_string()).unwrap();
        let used = fs::File::create(profile.zendia_dir().join(LAST_USED_FILE)).unwrap();
        used.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(seconds))
            .unwrap();
    }

    #[test]
    fn the_first_profile_is_the_default_and_opens_without_asking() {
        let (base, cfg, data) = temp_roots("first");
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        assert_eq!(reg.profiles.len(), 1);
        assert_eq!(reg.profiles[0].name, "Personal");
        assert!(reg.profiles[0].look().symbol.avatar().is_some());
        assert!(reg.profiles[0].is_default);
        assert!(made_from(&reg.profiles[0].zendia_dir()).is_none());
        assert_eq!(
            opened(&CliProfileFlags::default(), &cfg, &data).as_deref(),
            Some("Personal")
        );
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_second_profile_changes_neither_the_default_nor_how_zendia_starts() {
        let (base, cfg, data) = temp_roots("second");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let work = reg.create_profile(&cfg, &data, named("Work")).unwrap();
        assert!(work.zendia_dir().is_dir());
        assert_eq!(made_from(&work.zendia_dir()).as_deref(), Some(FIRST_PROFILE_ID));
        assert_eq!(
            opened(&CliProfileFlags::default(), &cfg, &data).as_deref(),
            Some("Personal")
        );

        // Asking is a choice, and `--profile-manager` asks without it.
        let manager = CliProfileFlags {
            open_profile_manager: true,
            ..Default::default()
        };
        assert_eq!(opened(&manager, &cfg, &data), None);
        reg.set_ask_at_startup(&cfg, true).unwrap();
        assert_eq!(opened(&CliProfileFlags::default(), &cfg, &data), None);
        let restart = CliProfileFlags {
            skip_profile_picker: true,
            ..Default::default()
        };
        assert_eq!(opened(&restart, &cfg, &data).as_deref(), Some("Personal"));

        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        assert!(reg.ask_at_startup);
        assert_eq!(reg.default_profile().unwrap().name, "Personal");
        reg.set_default(&cfg, &work.id).unwrap();
        assert_eq!(opened(&restart, &cfg, &data).as_deref(), Some("Work"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_link_goes_to_the_window_used_last_and_nothing_asks_while_one_is_open() {
        let (base, cfg, data) = temp_roots("link");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let work = reg.create_profile(&cfg, &data, named("Work")).unwrap();
        let school = reg.create_profile(&cfg, &data, named("School")).unwrap();
        let link = CliProfileFlags {
            opens_link: true,
            ..Default::default()
        };
        let plain = CliProfileFlags::default();
        assert_eq!(opened(&link, &cfg, &data).as_deref(), Some("Personal"));

        pretend_open(&work, 2000);
        pretend_open(&school, 1000);
        assert_eq!(opened(&link, &cfg, &data).as_deref(), Some("Work"));
        assert_eq!(opened(&plain, &cfg, &data).as_deref(), Some("Personal"));

        reg.set_ask_at_startup(&cfg, true).unwrap();
        assert_eq!(opened(&link, &cfg, &data).as_deref(), Some("Work"));
        assert_eq!(opened(&plain, &cfg, &data).as_deref(), Some("Work"));
        fs::remove_dir_all(work.path.join("runtime")).unwrap();
        fs::remove_dir_all(school.path.join("runtime")).unwrap();
        assert_eq!(opened(&link, &cfg, &data), None);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_name_can_be_anything_or_nothing_but_not_taken() {
        let (base, cfg, data) = temp_roots("names");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let odd = reg.create_profile(&cfg, &data, named("  Zoë & co /  2027?\n")).unwrap();
        assert_eq!(odd.name, "Zoë & co / 2027?");
        assert!(odd.path.is_dir());
        assert_eq!(
            reg.create_profile(&cfg, &data, named("personal")).unwrap_err(),
            "You already have Personal."
        );
        assert_eq!(reg.create_profile(&cfg, &data, named(" ")).unwrap().name, "Profile 3");
        assert_eq!(reg.create_profile(&cfg, &data, named("")).unwrap().name, "Profile 4");
        assert_eq!(clean_profile_name(&"x".repeat(90)).unwrap().chars().count(), 40);

        let looks: Vec<_> = reg.profiles.iter().map(|p| p.look().colour).collect();
        for (index, colour) in looks.iter().enumerate() {
            assert!(!looks[..index].contains(colour), "{looks:?}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_list_from_before_marks_gets_them_and_asks_nobody() {
        let (base, cfg, data) = temp_roots("before");
        let first = data.join("profiles").join(FIRST_PROFILE_ID);
        fs::create_dir_all(&first).unwrap();
        let old = format!(
            r#"{{"version":1,"start_with_last_profile":false,"profiles":[
                {{"id":"default-release","name":"Default (release)","path":{first:?},"is_default":true,"created_at_unix":5}},
                {{"id":"abc.work","name":"Work","path":"/nowhere/abc.work","is_default":false,"created_at_unix":9}}]}}"#
        );
        fs::write(ProfilesRegistry::registry_path(&cfg), old).unwrap();
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        assert!(!reg.ask_at_startup);
        assert_eq!(reg.profiles[0].name, "Personal");
        assert_ne!(reg.profiles[0].look().symbol, reg.profiles[1].look().symbol);
        assert_ne!(reg.profiles[0].look().colour, reg.profiles[1].look().colour);
        assert_eq!(reg.find_by_name("default (RELEASE)").unwrap().id, FIRST_PROFILE_ID);
        assert_eq!(ProfilesRegistry::load_or_init(&cfg, &data), reg);
        let _ = fs::remove_dir_all(&base);
    }

    /// Every profile without a symbol of its own used to be written down with "letter".
    #[test]
    fn a_letter_nobody_picked_becomes_an_avatar_that_stays() {
        let (base, cfg, data) = temp_roots("letters");
        fs::create_dir_all(&cfg).unwrap();
        let entry = |id: &str, symbol: &str| {
            format!(
                r#"{{"id":"{id}","name":"{id}","path":"/nowhere/{id}","is_default":false,"look":{{"symbol":"{symbol}","colour":"coral"}}}}"#
            )
        };
        let old = format!(
            r#"{{"version":1,"profiles":[{},{},{}]}}"#,
            entry("Research", "letter"),
            entry("Work", "briefcase"),
            entry("Rest", "first-letter")
        );
        fs::write(ProfilesRegistry::registry_path(&cfg), old).unwrap();
        let reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let looks: Vec<_> = reg.profiles.iter().map(ProfileEntry::look).collect();
        assert!(looks[0].symbol.avatar().is_some());
        assert_eq!(looks[1].symbol, ProfileSymbol::Briefcase);
        assert_eq!(looks[2].symbol, ProfileSymbol::Letter);
        assert!(looks.iter().all(|look| look.colour == ProfileColour::Coral));
        assert_eq!(ProfilesRegistry::load_or_init(&cfg, &data), reg);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn deleting_the_default_hands_it_to_the_oldest_left() {
        let (base, cfg, data) = temp_roots("crud");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let alpha = reg.create_profile(&cfg, &data, named("Alpha")).unwrap();
        let beta = reg.create_profile(&cfg, &data, named("Beta")).unwrap();
        fs::write(alpha.zendia_dir().join("marker.txt"), "keep").unwrap();

        let edited = reg
            .edit_profile(&cfg, &alpha.id, Some("Office"), None, Some(ProfileColour::Teal))
            .unwrap();
        assert_eq!(
            (edited.name.as_str(), edited.look().colour),
            ("Office", ProfileColour::Teal)
        );
        assert_eq!(edited.look().symbol, alpha.look().symbol);
        assert_eq!(edited.path, alpha.path);
        assert!(reg.edit_profile(&cfg, &alpha.id, Some("BETA"), None, None).is_err());
        assert!(reg.edit_profile(&cfg, &alpha.id, Some("  "), None, None).is_err());

        reg.set_default(&cfg, &beta.id).unwrap();
        reg.set_ask_at_startup(&cfg, true).unwrap();
        assert!(reg.delete_profile(&cfg, &beta.id, true, Some(&beta.id)).is_err());
        pretend_open(&beta, 1);
        assert!(reg.delete_profile(&cfg, &beta.id, true, None).is_err());
        fs::remove_dir_all(beta.path.join("runtime")).unwrap();
        reg.delete_profile(&cfg, &beta.id, true, None).unwrap();
        assert!(!beta.path.exists());
        assert_eq!(reg.default_profile().unwrap().id, FIRST_PROFILE_ID);
        assert!(reg.ask_at_startup);

        reg.delete_profile(&cfg, &alpha.id, false, None).unwrap();
        assert!(alpha.zendia_dir().join("marker.txt").is_file());
        assert!(!reg.ask_at_startup);
        assert!(reg.delete_profile(&cfg, FIRST_PROFILE_ID, true, None).is_err());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn deleting_a_profile_spares_what_a_browser_did_not_put_there() {
        let (base, cfg, data) = temp_roots("spares");
        let mut reg = ProfilesRegistry::load_or_init(&cfg, &data);
        let picked = reg.create_profile(&cfg, &data, named("Picked")).unwrap();
        fs::create_dir_all(picked.path.join(ENGINE_SUBDIR)).unwrap();
        fs::write(picked.path.join("thesis.odt"), "years of work").unwrap();
        reg.delete_profile(&cfg, &picked.id, true, None).unwrap();
        assert!(picked.path.join("thesis.odt").is_file());
        assert!(!picked.zendia_dir().exists());
        assert!(!picked.path.join(ENGINE_SUBDIR).exists());
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_that_is_not_in_the_list_has_a_mark_of_its_own_and_keeps_the_one_picked() {
        let (base, cfg, data) = temp_roots("loose");
        let flags = CliProfileFlags {
            profile_path: Some(base.join("trying-things")),
            ..CliProfileFlags::default()
        };
        let Ok(StartupProfileDecision::LaunchProfile(active)) = resolve_startup_profile(&flags, &cfg, &data, None)
        else {
            panic!("it opens");
        };
        let summary = || ProfileSummary::from_entry(&active.loose_entry().unwrap(), Some(&active.id));
        let first = summary();
        assert_eq!(first.name, "trying-things");
        assert!(matches!(first.look.symbol, ProfileSymbol::Avatar(_)));
        assert_eq!(summary(), first, "it's the same one every time");

        let coin = Some(ProfileSymbol::Coin);
        edit_loose_look(active.loose_entry().unwrap(), coin, Some(ProfileColour::Coral)).unwrap();
        edit_loose_look(active.loose_entry().unwrap(), None, None).unwrap();
        let picked = ProfileLook {
            symbol: ProfileSymbol::Coin,
            colour: ProfileColour::Coral,
        };
        assert_eq!(summary().look, picked);
        assert_eq!(take_picked_colour(&active.zendia_dir), Some(ProfileColour::Coral));

        // It stays out of the list, and one that's in there is never loose.
        let registry = ProfilesRegistry::load_or_init(&cfg, &data);
        assert_eq!(registry.profiles.len(), 1);
        assert_eq!(registry.profiles[0].to_active().loose_entry(), None);
        let state = ProfileManagerState {
            loose: Some(summary()),
            ..ProfileManagerState::default()
        };
        assert_eq!(state.active(), Some(&summary()));
        assert!(!state.are_several());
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

        // A plain start still opens the first profile, without asking.
        let bare = resolve_startup_profile(&CliProfileFlags::default(), &cfg, &data, None).unwrap();
        assert!(matches!(bare, StartupProfileDecision::LaunchProfile(profile) if profile.id == FIRST_PROFILE_ID));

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
        assert_eq!(cp.root_dir, real_path(custom));
        assert_eq!(cp.zendia_dir, cp.root_dir.join(ZENDIA_SUBDIR));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn a_path_windows_looked_up_is_made_plain() {
        let plain = |path| without_verbatim_prefix(path);
        assert_eq!(
            plain(r"\\?\C:\Users\Ada\zendia\Profiles\k3v9x2qm.work").as_deref(),
            Some(r"C:\Users\Ada\zendia\Profiles\k3v9x2qm.work")
        );
        assert_eq!(plain(r"\\?\UNC\nas\home\zendia").as_deref(), Some(r"\\nas\home\zendia"));
        for other in [
            r"C:\Users\Ada",
            r"\\nas\home",
            "/home/ada",
            r"\\?\Volume{b75e2c83-0000}\zendia",
        ] {
            assert_eq!(plain(other), None, "{other}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_engine_can_use_the_folder_of_every_profile() {
        let base = std::env::temp_dir().join(format!("zendia-plain-paths-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (cfg, data) = (base.join("config"), base.join("data"));
        let named = |name| NewProfile {
            name,
            ..Default::default()
        };
        let mut registry = ProfilesRegistry::load_or_init(&cfg, &data);
        let made = registry.create_profile(&cfg, &data, named("School")).unwrap();
        // The engine joins paths like this.
        fs::create_dir_all(format!("{}/engine/config", made.path.display())).unwrap();

        // One that was written down like that gets repaired, and is still the same profile.
        let hub_id = hub_profile_id(&made.path);
        registry.profiles[1].path = fs::canonicalize(&made.path).unwrap();
        assert!(registry.profiles[1].path.to_string_lossy().starts_with(r"\\?\"));
        registry.save(&cfg).unwrap();
        let repaired = ProfilesRegistry::load_or_init(&cfg, &data);
        assert_eq!(repaired.profiles[1].path, made.path);
        assert_eq!(hub_profile_id(&repaired.profiles[1].path), hub_id);
        let _ = fs::remove_dir_all(&base);
    }
}
