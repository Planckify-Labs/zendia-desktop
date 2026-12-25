/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Default web browser detection, OS registration, and Firefox's startup prompt rules behind a single cross-platform
//! backend trait.
//!
//! On Linux this follows upstream `UI/Qt/DefaultBrowserLinux.cpp`: checking `/.flatpak-info`, verifying the
//! browser's `.desktop` entry exists in XDG data directories, updating `mimeapps.list` for `http`, `https`,
//! `text/html` and `application/xhtml+xml`, and invoking `xdg-settings`. macOS (Launch Services) and Windows
//! (Default Apps / registry) plug into the same [`DefaultBrowserBackend`] trait.
//!
//! Startup prompt rules match the old Zendia (Firefox 160 `DefaultBrowserCheck.sys.mjs` and `firefox.js`):
//! `browser.shell.checkDefaultBrowser = true`, `browser.shell.skipDefaultBrowserCheckOnFirstRun = true`,
//! `browser.shell.didSkipDefaultBrowserCheckOnFirstRun = false`, `browser.shell.defaultBrowserCheckCount = 0`.

use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Default desktop entry file name used on Linux (`$ZENDIA_DESKTOP_ID` overrides it).
pub const DEFAULT_LINUX_DESKTOP_ID: &str = "zendia.desktop";

/// Content types a default web browser handles on Linux (matching upstream `DefaultBrowserLinux.cpp`).
pub const BROWSER_CONTENT_TYPES: &[&str] = &[
    "x-scheme-handler/http",
    "x-scheme-handler/https",
    "text/html",
    "application/xhtml+xml",
];

/// Whether the operating system opens links from other applications in Zendia.
///
/// Mirrors `WebView::DefaultBrowserStatus` in `Libraries/LibWebView/DefaultBrowser.h`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum DefaultBrowserStatus {
    /// The OS has not been queried yet.
    #[default]
    Unknown,
    /// The OS cannot tell or does not allow setting the default browser (e.g. Flatpak or missing `.desktop` file).
    Unavailable,
    /// Another application is currently the default browser.
    NotDefault,
    /// Zendia is the system's default browser.
    Default,
}

impl DefaultBrowserStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Unavailable => "unavailable",
            Self::NotDefault => "not-default",
            Self::Default => "default",
        }
    }

    pub fn is_default(self) -> bool {
        matches!(self, Self::Default)
    }
}

/// Result of asking the operating system to make Zendia the default browser.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MakeDefaultBrowserResult {
    pub failed: bool,
    pub system_message: Option<String>,
    pub status: DefaultBrowserStatus,
}

/// Core-owned default-browser state displayed in Settings, onboarding, and the startup prompt.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DefaultBrowserState {
    pub status: DefaultBrowserStatus,
    pub checking: bool,
    pub making_default: bool,
    /// Whether the startup "Make Zendia your default browser?" prompt is open.
    pub prompt_visible: bool,
    pub last_error: Option<String>,
}

/// Startup decision produced by [`evaluate_startup_prompt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupPromptDecision {
    /// Do not prompt and do not modify startup prefs.
    NoPrompt,
    /// First run skipped per `browser.shell.skipDefaultBrowserCheckOnFirstRun`; caller should record
    /// `did_skip_default_browser_check_on_first_run = true`.
    SkipFirstRun,
    /// Show the "Make Zendia your default browser?" prompt and increment `default_browser_check_count`.
    ShowPrompt,
}

/// Evaluates the old Zendia's (Firefox 160 `DefaultBrowserCheck.willCheckDefaultBrowser`) startup prompt rules.
pub fn evaluate_startup_prompt(
    status: DefaultBrowserStatus,
    always_check: bool,
    skip_on_first_run: bool,
    did_skip_first_run: bool,
    onboarding_active: bool,
    recovering_session: bool,
    running_under_flatpak: bool,
) -> StartupPromptDecision {
    if running_under_flatpak || !always_check || onboarding_active || recovering_session {
        return StartupPromptDecision::NoPrompt;
    }
    if status != DefaultBrowserStatus::NotDefault {
        return StartupPromptDecision::NoPrompt;
    }
    if skip_on_first_run && !did_skip_first_run {
        return StartupPromptDecision::SkipFirstRun;
    }
    StartupPromptDecision::ShowPrompt
}

/// Cross-platform OS interface for checking and setting the default web browser.
pub trait DefaultBrowserBackend: Send + Sync {
    /// Queries whether Zendia is currently the OS default browser. May perform blocking I/O; invoke on a worker thread.
    fn check_status(&self) -> DefaultBrowserStatus;

    /// Attempts to register Zendia as the OS default browser and re-reads the resulting status.
    fn set_as_default(&self) -> MakeDefaultBrowserResult;

    /// Whether the browser is running inside a Flatpak sandbox (where default browser prompts are suppressed).
    fn is_flatpak(&self) -> bool {
        false
    }
}

/// No-op backend used in unit tests, the gallery, and platforms whose native backend is not wired yet.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopDefaultBrowserBackend {
    pub initial_status: DefaultBrowserStatus,
}

impl DefaultBrowserBackend for NoopDefaultBrowserBackend {
    fn check_status(&self) -> DefaultBrowserStatus {
        self.initial_status
    }

    fn set_as_default(&self) -> MakeDefaultBrowserResult {
        MakeDefaultBrowserResult {
            failed: false,
            system_message: None,
            status: DefaultBrowserStatus::Default,
        }
    }
}

/// Returns the platform default-browser backend for the live browser window.
pub fn platform_default_browser_backend() -> Arc<dyn DefaultBrowserBackend> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(LinuxDefaultBrowserBackend::from_env())
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(WindowsDefaultBrowserBackend)
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        // macOS (Launch Services) plugs in here.
        Arc::new(NoopDefaultBrowserBackend {
            initial_status: DefaultBrowserStatus::Unavailable,
        })
    }
}

/// Whether the Windows program ids that open `http` and `https` links are both Zendia's (`ZendiaURL`).
#[cfg(any(target_os = "windows", test))]
fn opens_with_zendia(http: Option<&str>, https: Option<&str>) -> bool {
    [http, https]
        .iter()
        .all(|id| id.is_some_and(|id| id.to_ascii_lowercase().starts_with("zendia")))
}

#[cfg(target_os = "windows")]
pub struct WindowsDefaultBrowserBackend;

#[cfg(target_os = "windows")]
fn write_hkcu_reg_sz(subkey: &str, name: Option<&str>, value: &str) {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
    };
    let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != 0 || hkey.is_null() {
        return;
    }
    let name_w: Option<Vec<u16>> = name.map(|n| n.encode_utf16().chain(std::iter::once(0)).collect());
    let val_w: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        RegSetValueExW(
            hkey,
            name_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            0,
            REG_SZ,
            val_w.as_ptr().cast(),
            (val_w.len() * 2) as u32,
        );
        RegCloseKey(hkey);
    }
}

/// Ensures Zendia's per-user browser capabilities (`ZendiaHTML`, `ZendiaURL`, `StartMenuInternet\Zendia`,
/// `RegisteredApplications\Zendia`, and `AppUserModelId\Zendia`) are registered in `HKCU` so even portable / non-MSI
/// builds appear in Windows Default Apps settings.
#[cfg(target_os = "windows")]
pub fn ensure_windows_browser_registered() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let exe_str = exe.to_string_lossy();
    let open_cmd = format!("\"{exe_str}\" \"%1\"");
    let icon_val = format!("{exe_str},0");

    write_hkcu_reg_sz("Software\\Classes\\ZendiaHTML\\shell\\open\\command", None, &open_cmd);
    write_hkcu_reg_sz("Software\\Classes\\ZendiaURL\\shell\\open\\command", None, &open_cmd);
    write_hkcu_reg_sz("Software\\Classes\\ZendiaHTML\\DefaultIcon", None, &icon_val);
    write_hkcu_reg_sz("Software\\Classes\\ZendiaURL\\DefaultIcon", None, &icon_val);
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\DefaultIcon",
        None,
        &icon_val,
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities",
        Some("ApplicationName"),
        "Zendia",
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities",
        Some("ApplicationDescription"),
        "Zendia Web Browser",
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities",
        Some("ApplicationIcon"),
        &icon_val,
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations",
        Some("http"),
        "ZendiaURL",
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\URLAssociations",
        Some("https"),
        "ZendiaURL",
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations",
        Some(".html"),
        "ZendiaHTML",
    );
    write_hkcu_reg_sz(
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities\\FileAssociations",
        Some(".htm"),
        "ZendiaHTML",
    );
    write_hkcu_reg_sz(
        "Software\\RegisteredApplications",
        Some("Zendia"),
        "Software\\Clients\\StartMenuInternet\\Zendia\\Capabilities",
    );
    write_hkcu_reg_sz(
        "Software\\Classes\\AppUserModelId\\Zendia",
        Some("DisplayName"),
        "Zendia",
    );
}

#[cfg(target_os = "windows")]
impl DefaultBrowserBackend for WindowsDefaultBrowserBackend {
    fn check_status(&self) -> DefaultBrowserStatus {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
        use windows_sys::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID, AssocQueryStringW};

        // NB: Newer Windows 11 keeps the choice in `UserChoiceLatest` and leaves the old `UserChoice` naming the browser
        //     from before, so reading that one says "not default" for good. Where there is no newer key, Windows is
        //     asked which program opens the scheme.
        let latest = |scheme: &str| -> Option<String> {
            let subkey: Vec<u16> = format!(
                "Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\{scheme}\\UserChoiceLatest\\ProgId"
            )
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
            let name: Vec<u16> = "ProgId".encode_utf16().chain(std::iter::once(0)).collect();
            let mut buffer = [0u16; 256];
            let mut bytes = (buffer.len() * 2) as u32;
            // SAFETY: NUL-terminated key and value names, and a buffer whose size in bytes is given.
            let result = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    subkey.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    buffer.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            (result == 0).then(|| String::from_utf16_lossy(&buffer[..(bytes as usize / 2).saturating_sub(1)]))
        };
        let asked = |scheme: &str| -> Option<String> {
            let scheme: Vec<u16> = scheme.encode_utf16().chain(std::iter::once(0)).collect();
            let mut buffer = [0u16; 256];
            let mut units = buffer.len() as u32;
            // SAFETY: A NUL-terminated scheme, and a buffer whose size in characters is given.
            let result = unsafe {
                AssocQueryStringW(
                    ASSOCF_IS_PROTOCOL,
                    ASSOCSTR_PROGID,
                    scheme.as_ptr(),
                    std::ptr::null(),
                    buffer.as_mut_ptr(),
                    &mut units,
                )
            };
            (result == 0).then(|| String::from_utf16_lossy(&buffer[..(units as usize).saturating_sub(1)]))
        };

        let handler = |scheme: &str| latest(scheme).or_else(|| asked(scheme));

        // Short-circuit `https` lookup when `http` is already not Zendia, avoiding a second registry / AssocQueryStringW call.
        let http = handler("http");
        let https = if opens_with_zendia(http.as_deref(), http.as_deref()) {
            handler("https")
        } else {
            None
        };
        if opens_with_zendia(http.as_deref(), https.as_deref()) {
            DefaultBrowserStatus::Default
        } else {
            DefaultBrowserStatus::NotDefault
        }
    }

    fn set_as_default(&self) -> MakeDefaultBrowserResult {
        // Ensure portable/non-MSI installations are also registered in HKCU so Windows Default Apps lists Zendia.
        ensure_windows_browser_registered();
        // Windows 10/11 requires users to confirm default browser changes in Windows Settings.
        match open::that("ms-settings:defaultapps") {
            Ok(()) => MakeDefaultBrowserResult {
                failed: false,
                system_message: Some("Choose Zendia in Windows Default Apps settings.".to_string()),
                status: self.check_status(),
            },
            Err(err) => MakeDefaultBrowserResult {
                failed: true,
                system_message: Some(format!("Could not open Windows Default Apps settings: {err}")),
                status: self.check_status(),
            },
        }
    }
}

/// Explicit XDG directory configuration for Linux default-browser operations.
///
/// Allows tests to point `LinuxDefaultBrowserBackend` at isolated temporary XDG directories with `DESKTOP_SESSION`
/// unset so the user's real default browser is never modified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinuxXdgEnv {
    pub desktop_id: String,
    pub config_home: PathBuf,
    pub data_home: PathBuf,
    pub data_dirs: Vec<PathBuf>,
    pub check_flatpak: bool,
    pub clear_desktop_session: bool,
}

impl LinuxXdgEnv {
    /// Builds the XDG paths from the current process environment.
    pub fn from_env() -> Self {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let config_home = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/share"));
        let data_dirs = std::env::var_os("XDG_DATA_DIRS")
            .filter(|v| !v.is_empty())
            .map(|raw| {
                std::env::split_paths(&raw)
                    .filter(|p| !p.as_os_str().is_empty())
                    .collect()
            })
            .unwrap_or_else(|| vec![PathBuf::from("/usr/local/share"), PathBuf::from("/usr/share")]);
        let desktop_id = std::env::var("ZENDIA_DESKTOP_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_LINUX_DESKTOP_ID.to_string());
        Self {
            desktop_id,
            config_home,
            data_home,
            data_dirs,
            check_flatpak: true,
            clear_desktop_session: false,
        }
    }

    pub fn mimeapps_path(&self) -> PathBuf {
        self.config_home.join("mimeapps.list")
    }

    /// Whether `<desktop_id>` exists under `$XDG_DATA_HOME/applications` or any `$XDG_DATA_DIRS/applications`.
    pub fn desktop_file_exists(&self) -> bool {
        if self.data_home.join("applications").join(&self.desktop_id).is_file() {
            return true;
        }
        self.data_dirs
            .iter()
            .any(|dir| dir.join("applications").join(&self.desktop_id).is_file())
    }
}

/// Linux implementation matching upstream `UI/Qt/DefaultBrowserLinux.cpp`: checks `/.flatpak-info`, verifies the
/// `.desktop` entry exists, updates `$XDG_CONFIG_HOME/mimeapps.list`, and queries/updates `xdg-settings`.
#[derive(Clone, Debug)]
pub struct LinuxDefaultBrowserBackend {
    env: LinuxXdgEnv,
}

impl LinuxDefaultBrowserBackend {
    pub fn from_env() -> Self {
        Self {
            env: LinuxXdgEnv::from_env(),
        }
    }

    pub fn with_env(env: LinuxXdgEnv) -> Self {
        Self { env }
    }

    fn run_xdg_settings(&self, operation: &str, desktop_id: Option<&str>) -> Option<(bool, String, String)> {
        let mut cmd = std::process::Command::new("xdg-settings");
        cmd.arg(operation).arg("default-web-browser");
        if let Some(id) = desktop_id {
            cmd.arg(id);
        }
        cmd.env("XDG_CONFIG_HOME", &self.env.config_home);
        cmd.env("XDG_DATA_HOME", &self.env.data_home);
        if let Ok(joined) = std::env::join_paths(&self.env.data_dirs) {
            cmd.env("XDG_DATA_DIRS", joined);
        }
        if self.env.clear_desktop_session {
            cmd.env_remove("DESKTOP_SESSION");
            cmd.env_remove("XDG_CURRENT_DESKTOP");
            cmd.env_remove("KDE_FULL_SESSION");
            cmd.env_remove("GNOME_DESKTOP_SESSION_ID");
        }
        let output = crate::bounded::output_within(&mut cmd, std::time::Duration::from_secs(10)).ok()?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Some((output.status.success(), stdout, stderr))
    }

    fn xdg_settings_calls_default(&self) -> Option<bool> {
        let (ok, stdout, _) = self.run_xdg_settings("check", Some(&self.env.desktop_id))?;
        if !ok {
            return None;
        }
        match stdout.as_str() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }

    fn xdg_settings_names_as_browser(&self) -> bool {
        let Some((ok, stdout, _)) = self.run_xdg_settings("get", None) else {
            return false;
        };
        ok && stdout == self.env.desktop_id
    }

    fn mimeapps_opens_links(&self) -> bool {
        let defaults = read_mimeapps_defaults(&self.env.mimeapps_path());
        defaults.get("x-scheme-handler/http").map(String::as_str) == Some(self.env.desktop_id.as_str())
            && defaults.get("x-scheme-handler/https").map(String::as_str) == Some(self.env.desktop_id.as_str())
    }
}

impl DefaultBrowserBackend for LinuxDefaultBrowserBackend {
    fn is_flatpak(&self) -> bool {
        self.env.check_flatpak && Path::new("/.flatpak-info").exists()
    }

    fn check_status(&self) -> DefaultBrowserStatus {
        if self.is_flatpak() || !self.env.desktop_file_exists() {
            return DefaultBrowserStatus::Unavailable;
        }
        let opens_links = self.mimeapps_opens_links();
        let mut is_default = self.xdg_settings_calls_default().unwrap_or(opens_links);
        if !is_default && opens_links {
            is_default = self.xdg_settings_names_as_browser();
        }
        if is_default {
            DefaultBrowserStatus::Default
        } else {
            DefaultBrowserStatus::NotDefault
        }
    }

    fn set_as_default(&self) -> MakeDefaultBrowserResult {
        if self.is_flatpak() || !self.env.desktop_file_exists() {
            return MakeDefaultBrowserResult {
                failed: true,
                system_message: Some(format!(
                    "Desktop entry `{}` is not installed in XDG applications directories.",
                    self.env.desktop_id
                )),
                status: DefaultBrowserStatus::Unavailable,
            };
        }

        let mut error_message: Option<String> = None;
        if let Err(err) = set_mimeapps_defaults(&self.env.mimeapps_path(), &self.env.desktop_id) {
            error_message = Some(err);
        }

        // Run xdg-settings last, matching upstream DefaultBrowserLinux.cpp.
        if let Some((ok, _, stderr)) = self.run_xdg_settings("set", Some(&self.env.desktop_id))
            && !ok
            && error_message.is_none()
            && !stderr.is_empty()
        {
            error_message = Some(stderr);
        }

        let status = self.check_status();
        let failed = status != DefaultBrowserStatus::Default;
        MakeDefaultBrowserResult {
            failed,
            system_message: if failed { error_message } else { None },
            status,
        }
    }
}

/// Parses the `[Default Applications]` section of an XDG `mimeapps.list` file.
pub fn read_mimeapps_defaults(path: &Path) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(content) = std::fs::read_to_string(path) else {
        return map;
    };
    let mut in_default_section = false;
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_default_section = line == "[Default Applications]";
            continue;
        }
        if in_default_section && let Some((mime, handler)) = line.split_once('=') {
            let mime = mime.trim();
            let first_handler = handler.trim().split(';').next().unwrap_or_default().trim();
            if !mime.is_empty() && !first_handler.is_empty() {
                map.insert(mime.to_string(), first_handler.to_string());
            }
        }
    }
    map
}

/// Updates `[Default Applications]` in `mimeapps.list` with [`BROWSER_CONTENT_TYPES`] pointing to `desktop_id`,
/// preserving all other sections and keys.
pub fn set_mimeapps_defaults(path: &Path, desktop_id: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create `{}`: {e}", parent.display()))?;
    }
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let mut sections: Vec<(String, Vec<String>)> = Vec::new();
    let mut current_header = String::new();
    let mut current_lines: Vec<String> = Vec::new();

    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if !current_header.is_empty() || !current_lines.is_empty() {
                sections.push((std::mem::take(&mut current_header), std::mem::take(&mut current_lines)));
            }
            current_header = trimmed.to_string();
        } else {
            current_lines.push(line.to_string());
        }
    }
    if !current_header.is_empty() || !current_lines.is_empty() {
        sections.push((current_header, current_lines));
    }

    let default_idx = sections.iter().position(|(h, _)| h == "[Default Applications]");
    let idx = match default_idx {
        Some(idx) => idx,
        None => {
            sections.push(("[Default Applications]".to_string(), Vec::new()));
            sections.len() - 1
        }
    };

    let lines = &mut sections[idx].1;
    for &mime in BROWSER_CONTENT_TYPES {
        let entry = format!("{mime}={desktop_id}");
        if let Some(slot) = lines
            .iter_mut()
            .find(|l| l.trim().split_once('=').is_some_and(|(k, _)| k.trim() == mime))
        {
            *slot = entry;
        } else {
            lines.push(entry);
        }
    }

    let mut out = String::new();
    for (header, body) in sections {
        if !header.is_empty() {
            out.push_str(&header);
            out.push('\n');
        }
        for line in body {
            out.push_str(&line);
            out.push('\n');
        }
    }

    let tmp = path.with_extension("list.tmp");
    std::fs::write(&tmp, out.as_bytes()).map_err(|e| format!("write `{}`: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("rename `{}`: {e}", tmp.display()))
}

/// Command descriptors registered for default browser integration.
pub fn default_browser_command_descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "default_browser.check".to_string(),
            title: "Check Default Browser Status".to_string(),
            description: "Query whether Zendia is currently the operating system's default web browser.".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "default_browser.set".to_string(),
            title: "Make Zendia Default Browser".to_string(),
            description: "Set Zendia as the operating system's default web browser.".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "default_browser.dismiss_prompt".to_string(),
            title: "Dismiss Default Browser Prompt".to_string(),
            description: "Close the default browser prompt and optionally stop asking at startup.".to_string(),
            arguments: vec![ArgumentSchema::new(
                "dont_ask_again",
                ArgumentType::Bool,
                false,
                "Disable future startup default browser checks when true.",
            )],
        },
        CommandDescriptor {
            name: "default_browser.show_prompt".to_string(),
            title: "Show Default Browser Prompt".to_string(),
            description: "Open the 'Make Zendia your default browser?' prompt.".to_string(),
            arguments: Vec::new(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_counts_as_default_only_when_both_schemes_open_zendia() {
        assert!(opens_with_zendia(Some("ZendiaURL"), Some("ZendiaURL")));
        assert!(!opens_with_zendia(Some("ZendiaURL"), Some("MSEdgeHTM")));
        assert!(!opens_with_zendia(Some("ZendiaURL"), None));
    }

    #[test]
    fn startup_prompt_rules_match_firefox_default_browser_check() {
        // Already default -> never prompt.
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::Default, true, true, false, false, false, false),
            StartupPromptDecision::NoPrompt
        );
        // Unavailable -> never prompt.
        assert_eq!(
            evaluate_startup_prompt(
                DefaultBrowserStatus::Unavailable,
                true,
                true,
                false,
                false,
                false,
                false
            ),
            StartupPromptDecision::NoPrompt
        );
        // Flatpak -> never prompt.
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::NotDefault, true, true, true, false, false, true),
            StartupPromptDecision::NoPrompt
        );
        // User disabled always_check -> never prompt.
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::NotDefault, false, true, true, false, false, false),
            StartupPromptDecision::NoPrompt
        );
        // Onboarding active or recovering session -> never prompt.
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::NotDefault, true, true, true, true, false, false),
            StartupPromptDecision::NoPrompt
        );
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::NotDefault, true, true, true, false, true, false),
            StartupPromptDecision::NoPrompt
        );
        // First run with skip_on_first_run=true -> SkipFirstRun once.
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::NotDefault, true, true, false, false, false, false),
            StartupPromptDecision::SkipFirstRun
        );
        // Subsequent run after first-run skip -> ShowPrompt.
        assert_eq!(
            evaluate_startup_prompt(DefaultBrowserStatus::NotDefault, true, true, true, false, false, false),
            StartupPromptDecision::ShowPrompt
        );
    }

    #[test]
    fn mimeapps_read_and_update_preserves_other_entries() {
        let dir = std::env::temp_dir().join(format!("zendia-mimeapps-{}", crate::passwords::new_guid()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mimeapps.list");
        std::fs::write(
            &path,
            "[Default Applications]\nx-scheme-handler/mailto=thunderbird.desktop\nx-scheme-handler/http=firefox.desktop\n[Added Associations]\ntext/plain=vim.desktop\n",
        )
        .unwrap();

        set_mimeapps_defaults(&path, "zendia.desktop").unwrap();
        let defaults = read_mimeapps_defaults(&path);
        assert_eq!(
            defaults.get("x-scheme-handler/http").map(String::as_str),
            Some("zendia.desktop")
        );
        assert_eq!(
            defaults.get("x-scheme-handler/https").map(String::as_str),
            Some("zendia.desktop")
        );
        assert_eq!(defaults.get("text/html").map(String::as_str), Some("zendia.desktop"));
        assert_eq!(
            defaults.get("application/xhtml+xml").map(String::as_str),
            Some("zendia.desktop")
        );
        assert_eq!(
            defaults.get("x-scheme-handler/mailto").map(String::as_str),
            Some("thunderbird.desktop")
        );
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("[Added Associations]"));
        assert!(raw.contains("text/plain=vim.desktop"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn linux_backend_uses_isolated_fake_xdg_dirs_only() {
        let root = std::env::temp_dir().join(format!("zendia-xdg-default-{}", crate::passwords::new_guid()));
        let cfg = root.join("cfg");
        let share = root.join("share");
        let apps = share.join("applications");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::create_dir_all(&apps).unwrap();

        // Without zendia.desktop -> Unavailable.
        let env = LinuxXdgEnv {
            desktop_id: "zendia.desktop".to_string(),
            config_home: cfg.clone(),
            data_home: share.clone(),
            data_dirs: vec![share.clone()],
            check_flatpak: false,
            clear_desktop_session: true,
        };
        let backend = LinuxDefaultBrowserBackend::with_env(env);
        assert_eq!(backend.check_status(), DefaultBrowserStatus::Unavailable);

        // Install another browser as default + install zendia.desktop -> NotDefault.
        // Note: `xdg-settings` validates that the binary in `Exec=` exists on disk.
        std::fs::write(
            apps.join("other.desktop"),
            "[Desktop Entry]\nType=Application\nName=Other\nExec=/bin/true %u\nMimeType=x-scheme-handler/http;x-scheme-handler/https;text/html;\n",
        )
        .unwrap();
        std::fs::write(
            apps.join("zendia.desktop"),
            "[Desktop Entry]\nType=Application\nName=Zendia\nExec=/bin/true %u\nMimeType=x-scheme-handler/http;x-scheme-handler/https;text/html;application/xhtml+xml;\n",
        )
        .unwrap();
        std::fs::write(
            cfg.join("mimeapps.list"),
            "[Default Applications]\nx-scheme-handler/http=other.desktop\nx-scheme-handler/https=other.desktop\ntext/html=other.desktop\n",
        )
        .unwrap();
        assert_eq!(backend.check_status(), DefaultBrowserStatus::NotDefault);

        // Make default -> updates fake mimeapps.list and becomes Default.
        let res = backend.set_as_default();
        assert!(!res.failed, "set_as_default failed: {:?}", res.system_message);
        assert_eq!(res.status, DefaultBrowserStatus::Default);
        assert_eq!(backend.check_status(), DefaultBrowserStatus::Default);
        let defaults = read_mimeapps_defaults(&cfg.join("mimeapps.list"));
        assert_eq!(
            defaults.get("x-scheme-handler/http").map(String::as_str),
            Some("zendia.desktop")
        );
        assert_eq!(
            defaults.get("x-scheme-handler/https").map(String::as_str),
            Some("zendia.desktop")
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
