// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The applications of the desktop that open what the browser doesn't: links of other schemes (`mailto:`, `tel:`,
//! `zoommtg:`), and the file types an upload accepts.
//!
//! One interface for every platform. Linux reads the freedesktop databases (`xdg-mime`, `.desktop` entries,
//! shared-mime-info's `globs2`) and launches through `gio` or `xdg-open`; macOS (Launch Services) and Windows (the
//! registry's URL associations) are to come, and say they have no application until then.

#[cfg(any(target_os = "linux", test))]
use std::path::Path;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::process::{Command, Stdio};

/// An application that opens links of a scheme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalApp {
    /// The desktop entry's id (`thunderbird.desktop`), or a path where the platform has no ids.
    pub id: String,
    /// The name people know it by ("Thunderbird").
    pub name: String,
    /// The entry's file, where the platform has one.
    pub path: Option<PathBuf>,
    /// The application is Zendia itself (the link comes back to the browser).
    pub is_zendia: bool,
}

/// The application the desktop opens `scheme` links with.
pub fn default_app_for_scheme(scheme: &str) -> Option<ExternalApp> {
    #[cfg(target_os = "linux")]
    {
        let scheme = scheme.to_ascii_lowercase();
        if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return None;
        }
        let output = crate::bounded::output_within(
            Command::new("xdg-mime").args(["query", "default", &format!("x-scheme-handler/{scheme}")]),
            std::time::Duration::from_secs(3),
        )
        .ok()?;
        let id = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if id.is_empty() {
            return None;
        }
        let path = find_desktop_entry(&id);
        let name = path
            .as_deref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|entry| desktop_entry_name(&entry))
            .unwrap_or_else(|| id.trim_end_matches(".desktop").to_string());
        let is_zendia = is_zendia_entry(&id);
        Some(ExternalApp {
            id,
            name,
            path,
            is_zendia,
        })
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
        };
        use windows_sys::Win32::UI::Shell::{
            ASSOCF_NONE, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME, AssocQueryStringW,
        };

        fn read_reg_string(root: HKEY, subkey: &str, value: &str) -> Option<String> {
            let subkey_w: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
            let mut hkey: HKEY = std::ptr::null_mut();
            if unsafe { RegOpenKeyExW(root, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
                return None;
            }
            let val_w: Vec<u16> = value.encode_utf16().chain(std::iter::once(0)).collect();
            let mut ty: u32 = 0;
            let mut len: u32 = 0;
            let rc = unsafe {
                RegQueryValueExW(
                    hkey,
                    val_w.as_ptr(),
                    std::ptr::null(),
                    &mut ty,
                    std::ptr::null_mut(),
                    &mut len,
                )
            };
            if rc != 0 || ty != REG_SZ || len == 0 {
                unsafe { RegCloseKey(hkey) };
                return None;
            }
            let mut buf = vec![0u16; (len as usize).div_ceil(2)];
            let rc2 = unsafe {
                RegQueryValueExW(
                    hkey,
                    val_w.as_ptr(),
                    std::ptr::null(),
                    &mut ty,
                    buf.as_mut_ptr().cast(),
                    &mut len,
                )
            };
            unsafe { RegCloseKey(hkey) };
            if rc2 != 0 {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..end]))
        }

        fn assoc_query(assoc: &str, str_kind: i32) -> Option<String> {
            let assoc_w: Vec<u16> = assoc.encode_utf16().chain(std::iter::once(0)).collect();
            let mut needed: u32 = 0;
            let hr = unsafe {
                AssocQueryStringW(
                    ASSOCF_NONE,
                    str_kind,
                    assoc_w.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    &mut needed,
                )
            };
            if needed <= 1 || (hr != 0 && hr != 1) {
                return None;
            }
            let mut buf = vec![0u16; needed as usize];
            let hr2 = unsafe {
                AssocQueryStringW(
                    ASSOCF_NONE,
                    str_kind,
                    assoc_w.as_ptr(),
                    std::ptr::null(),
                    buf.as_mut_ptr(),
                    &mut needed,
                )
            };
            if hr2 != 0 {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..end]).trim().to_string();
            (!s.is_empty()).then_some(s)
        }

        let scheme = scheme.to_ascii_lowercase();
        if scheme.is_empty() || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            return None;
        }
        let user_choice_progid = read_reg_string(
            HKEY_CURRENT_USER,
            &format!("Software\\Microsoft\\Windows\\Shell\\Associations\\UrlAssociations\\{scheme}\\UserChoice"),
            "ProgId",
        );
        let has_hkcr = {
            let subkey: Vec<u16> = format!("{scheme}\\shell\\open\\command")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut hkey: HKEY = std::ptr::null_mut();
            let ok = unsafe { RegOpenKeyExW(HKEY_CLASSES_ROOT, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } == 0;
            if ok {
                unsafe { RegCloseKey(hkey) };
            }
            ok
        };
        if user_choice_progid.is_none() && !has_hkcr {
            return None;
        }
        let assoc_key = user_choice_progid.as_deref().unwrap_or(&scheme);
        let exe_path = assoc_query(assoc_key, ASSOCSTR_EXECUTABLE).map(PathBuf::from);
        let friendly = assoc_query(assoc_key, ASSOCSTR_FRIENDLYAPPNAME)
            .or_else(|| {
                exe_path
                    .as_deref()
                    .and_then(|p| p.file_stem())
                    .and_then(|s| s.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| format!("Windows handler for {scheme}:"));
        let id = user_choice_progid.unwrap_or_else(|| format!("windows-scheme:{scheme}"));
        let is_zendia = id.to_ascii_lowercase().starts_with("zendia")
            || exe_path
                .as_deref()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("zendia.exe"));
        Some(ExternalApp {
            id,
            name: friendly,
            path: exe_path,
            is_zendia,
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = scheme;
        None
    }
}

/// Returns whether `url` is safe to hand to an OS external protocol launcher (`gio`, `gtk-launch`, `xdg-open`,
/// `ShellExecuteW`), rejecting CLI option flags, control characters, and script/local-file/internal schemes.
pub fn is_safe_external_launch_url(url: &str) -> bool {
    if url.is_empty() || url.starts_with('-') || url.chars().any(char::is_control) {
        return false;
    }
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return false;
    }
    let lower = scheme.to_ascii_lowercase();
    !matches!(
        lower.as_str(),
        "javascript"
            | "vbscript"
            | "data"
            | "blob"
            | "file"
            | "about"
            | "chrome"
            | "chrome-extension"
            | "moz-extension"
    )
}

/// Opens `url` with `app`. Returns whether it started.
pub fn launch(app: &ExternalApp, url: &str) -> bool {
    if !is_safe_external_launch_url(url) {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        let spawn = |program: &str, args: &[&str]| {
            let mut command = Command::new(program);
            command
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            zendia_service::detach_from_terminal(&mut command);
            command
                .spawn()
                .map(|mut child| {
                    // NB: Reap it from a thread so it never lingers as a zombie.
                    std::thread::spawn(move || child.wait());
                })
                .is_ok()
        };
        if let Some(path) = app.path.as_deref().and_then(Path::to_str)
            && spawn("gio", &["launch", path, url])
        {
            return true;
        }
        spawn("gtk-launch", &[app.id.as_str(), url]) || spawn("xdg-open", &[url])
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = app;
        open::that(url).is_ok()
    }
}

/// Whether a desktop entry id names Zendia.
#[cfg(any(target_os = "linux", test))]
fn is_zendia_entry(id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    id == format!("{}.desktop", crate::desktop::app_id()) || id.starts_with("zendia")
}

/// The `.desktop` file of `id` in the XDG data directories.
#[cfg(any(target_os = "linux", test))]
fn find_desktop_entry(id: &str) -> Option<PathBuf> {
    let mut dirs = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => dirs.push(PathBuf::from(dir)),
        None => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        }
    }
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    dirs.extend(system.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from));
    // NB: A desktop id's dashes may stand for subdirectories (`kde-okular.desktop` in `kde/okular.desktop`).
    let nested = id.replacen('-', "/", 1);
    dirs.iter().find_map(|dir| {
        let applications = dir.join("applications");
        [applications.join(id), applications.join(&nested)]
            .into_iter()
            .find(|path| path.is_file())
    })
}

/// The unlocalized `Name=` of a desktop entry's main group.
pub fn desktop_entry_name(entry: &str) -> Option<String> {
    let mut in_main = false;
    for line in entry.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_main = line == "[Desktop Entry]";
            continue;
        }
        if in_main
            && let Some(name) = line.strip_prefix("Name=")
            && !name.trim().is_empty()
        {
            return Some(name.trim().to_string());
        }
    }
    None
}

/// The file name patterns (`*.png`) for a MIME type (`image/png`) or a whole kind (`image/*`, as `prefix`
/// `image/`), from shared-mime-info's `globs2` on Unix or the Windows MIME database + built-in map on Windows.
pub fn glob_patterns_for_mime(mime: &str) -> Vec<String> {
    let mime = mime.trim().to_ascii_lowercase();
    if let Some(globs) = read_globs2() {
        let patterns = patterns_from_globs2(&globs, &mime);
        if !patterns.is_empty() {
            return patterns;
        }
    }
    #[cfg(target_os = "windows")]
    {
        let reg_patterns = windows_mime_patterns(&mime);
        if !reg_patterns.is_empty() {
            return reg_patterns;
        }
    }
    builtin_mime_patterns(&mime)
}

#[cfg(target_os = "windows")]
fn windows_mime_patterns(mime: &str) -> Vec<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CLASSES_ROOT, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
    };
    if mime.ends_with("/*") {
        return Vec::new();
    }
    let subkey: Vec<u16> = format!("MIME\\Database\\Content Type\\{mime}")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut hkey: HKEY = std::ptr::null_mut();
    if unsafe { RegOpenKeyExW(HKEY_CLASSES_ROOT, subkey.as_ptr(), 0, KEY_READ, &mut hkey) } != 0 {
        return Vec::new();
    }
    let val_w: Vec<u16> = "Extension\0".encode_utf16().collect();
    let mut ty: u32 = 0;
    let mut len: u32 = 0;
    let rc = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null(),
            &mut ty,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    if rc != 0 || ty != REG_SZ || len == 0 {
        unsafe { RegCloseKey(hkey) };
        return Vec::new();
    }
    let mut buf = vec![0u16; (len as usize).div_ceil(2)];
    let rc2 = unsafe {
        RegQueryValueExW(
            hkey,
            val_w.as_ptr(),
            std::ptr::null(),
            &mut ty,
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    unsafe { RegCloseKey(hkey) };
    if rc2 != 0 {
        return Vec::new();
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let ext = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    if let Some(stripped) = ext.strip_prefix('.')
        && !stripped.is_empty()
    {
        return vec![format!("*.{stripped}")];
    }
    Vec::new()
}

fn builtin_mime_patterns(mime: &str) -> Vec<String> {
    let list: &[&str] = match mime {
        "image/*" => &[
            "*.png", "*.jpg", "*.jpeg", "*.gif", "*.webp", "*.bmp", "*.svg", "*.avif", "*.ico",
        ],
        "video/*" => &["*.mp4", "*.webm", "*.mkv", "*.mov", "*.avi", "*.m4v"],
        "audio/*" => &["*.mp3", "*.wav", "*.ogg", "*.flac", "*.m4a", "*.aac", "*.opus"],
        "text/*" => &[
            "*.txt", "*.csv", "*.md", "*.html", "*.htm", "*.css", "*.js", "*.json", "*.xml",
        ],
        "image/png" => &["*.png"],
        "image/jpeg" => &["*.jpg", "*.jpeg"],
        "image/gif" => &["*.gif"],
        "image/webp" => &["*.webp"],
        "image/svg+xml" => &["*.svg"],
        "image/bmp" => &["*.bmp"],
        "image/avif" => &["*.avif"],
        "video/mp4" => &["*.mp4", "*.m4v"],
        "video/webm" => &["*.webm"],
        "audio/mpeg" => &["*.mp3"],
        "audio/wav" => &["*.wav"],
        "audio/ogg" => &["*.ogg"],
        "application/pdf" => &["*.pdf"],
        "application/json" => &["*.json"],
        "application/zip" => &["*.zip"],
        "text/plain" => &["*.txt"],
        "text/csv" => &["*.csv"],
        "text/html" => &["*.html", "*.htm"],
        _ => &[],
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

fn read_globs2() -> Option<String> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("XDG_DATA_HOME").filter(|dir| !dir.is_empty()) {
        dirs.push(PathBuf::from(home));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share"));
    }
    let system = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".to_string());
    dirs.extend(system.split(':').filter(|dir| !dir.is_empty()).map(PathBuf::from));
    let mut all = String::new();
    for dir in dirs {
        if let Ok(text) = std::fs::read_to_string(dir.join("mime/globs2")) {
            all.push_str(&text);
            all.push('\n');
        }
    }
    (!all.is_empty()).then_some(all)
}

/// Patterns for `mime` in a `globs2` text (`weight:type:pattern` lines). `type/*` takes every type of the kind.
pub fn patterns_from_globs2(globs: &str, mime: &str) -> Vec<String> {
    let kind_prefix = mime.strip_suffix('*').filter(|prefix| prefix.ends_with('/'));
    let mut patterns: Vec<String> = Vec::new();
    for line in globs.lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut fields = line.splitn(4, ':');
        let (Some(_weight), Some(ty), Some(pattern)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let matches = match kind_prefix {
            Some(prefix) => ty.starts_with(prefix),
            None => ty == mime,
        };
        if matches && pattern.starts_with("*.") && !patterns.iter().any(|known| known == pattern) {
            patterns.push(pattern.to_string());
        }
    }
    patterns
}

#[cfg(test)]
mod tests {
    use super::*;

    const GLOBS: &str = "# comment\n50:image/png:*.png\n50:image/jpeg:*.jpg\n50:image/jpeg:*.jpeg\n50:text/plain:*.txt\n\
                         50:image/png:*.png\n";

    #[test]
    fn globs_give_patterns_per_type_and_kind() {
        assert_eq!(patterns_from_globs2(GLOBS, "image/png"), vec!["*.png"]);
        assert_eq!(patterns_from_globs2(GLOBS, "image/*"), vec!["*.png", "*.jpg", "*.jpeg"]);
        assert!(patterns_from_globs2(GLOBS, "audio/*").is_empty());
    }

    #[test]
    fn desktop_entries_give_their_main_name() {
        let entry = "[Desktop Entry]\nName[de]=Post\nName=Thunderbird\n[Desktop Action new]\nName=Write\n";
        assert_eq!(desktop_entry_name(entry).as_deref(), Some("Thunderbird"));
        assert_eq!(desktop_entry_name("[Desktop Action x]\nName=Write\n"), None);
    }

    #[test]
    fn zendia_entries_are_recognised() {
        assert!(is_zendia_entry("zendia.desktop"));
        assert!(is_zendia_entry("Zendia-dev.desktop"));
        assert!(!is_zendia_entry("thunderbird.desktop"));
    }

    #[test]
    fn external_launch_url_guard_blocks_cli_flags_controls_and_unsafe_schemes() {
        assert!(is_safe_external_launch_url("mailto:hello@example.com"));
        assert!(is_safe_external_launch_url("tg://resolve?domain=zendia"));
        assert!(is_safe_external_launch_url("web+custom:payload"));
        for unsafe_url in [
            "",
            "--help",
            "-option=mailto:a@b",
            "mailto:a@b\n--evil",
            "mailto:a@b\0",
            "javascript:alert(1)",
            "DATA:text/html,<script>",
            "file:///etc/passwd",
            "about:config",
            "chrome-extension://abc/bg.html",
            "moz-extension://abc/bg.html",
            "not-a-scheme",
        ] {
            assert!(
                !is_safe_external_launch_url(unsafe_url),
                "{unsafe_url:?} must be refused by external launcher guard"
            );
        }
    }
}
