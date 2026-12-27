/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Profile readers for Chromium-family browsers, Arc, Dia, Firefox, Zen, and Netscape HTML / Firefox JSON bookmark files.

use crate::import::crypto::{ChromiumPasswordDecryptor, FirefoxKey4Decryptor};
use crate::import::sqlite::SqliteDb;
use crate::import::{
    ImportedBookmarkNode, ImportedBookmarkTree, ImportedHistoryEntry, ImportedLogin, ImportedSidebarItem,
    ImportedSpacePlan, ImportedSpaceTheme,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// Chrome epoch offset between 1601-01-01 and 1970-01-01 in microseconds.
const CHROME_EPOCH_OFFSET_US: i64 = 11_644_473_600_000_000;
/// Maximum history age in seconds (Firefox `browser.migrate.history.maxAgeInDays = 180`).
pub const HISTORY_MAX_AGE_SECS: i64 = 180 * 24 * 60 * 60;
/// Maximum Chrome history rows imported (Firefox `browser.migrate.chrome.history.limit = 2000`).
pub const CHROME_HISTORY_LIMIT: usize = 2000;
/// Maximum nesting depth when walking bookmark or sidebar trees (matches `ZenMigrationUtils.kMaxTreeDepth`).
pub(super) const MAX_TREE_DEPTH: usize = 32;

const ARC_DEFAULT_SPACE_ID: &str = "thebrowser.company.defaultPersonalSpaceID";
const ARC_DEFAULT_PROFILE: &str = "Default";

/// Imported essentials `(title, url)` plus space plans returned by Zen and Arc sidebar readers.
pub type ImportedSpacesData = (Vec<(String, String)>, Vec<ImportedSpacePlan>);

/// Converts Chromium microsecond WebKit timestamp (since 1601-01-01) to Unix seconds.
pub fn chrome_time_to_unix_secs(chrome_us: i64, fallback_unix_secs: u64) -> u64 {
    if chrome_us <= CHROME_EPOCH_OFFSET_US {
        return fallback_unix_secs;
    }
    ((chrome_us - CHROME_EPOCH_OFFSET_US) / 1_000_000) as u64
}

/// Converts Chromium microsecond WebKit timestamp to Unix milliseconds.
pub fn chrome_time_to_unix_ms(chrome_us: i64, fallback_unix_ms: i64) -> i64 {
    if chrome_us <= CHROME_EPOCH_OFFSET_US {
        return fallback_unix_ms;
    }
    (chrome_us - CHROME_EPOCH_OFFSET_US) / 1_000
}

/// Converts Unix seconds into Chromium microsecond WebKit timestamp.
pub fn unix_secs_to_chrome_time(unix_secs: i64) -> i64 {
    unix_secs
        .saturating_mul(1_000_000)
        .saturating_add(CHROME_EPOCH_OFFSET_US)
}

/// Normalizes an importable tab/bookmark URL, accepting only `http:`, `https:`, `file:`, and `ftp:`
/// (matching `ZenMigrationUtils.kImportableSchemes`).
pub fn normalize_importable_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    match parsed.scheme() {
        "http" | "https" | "file" | "ftp" => Some(parsed.into()),
        _ => None,
    }
}

fn login_origin_from_url(raw: &str) -> Option<String> {
    let parsed = url::Url::parse(raw.trim()).ok()?;
    match parsed.scheme() {
        "http" | "https" | "ftp" => {
            let host = parsed.host_str()?;
            match parsed.port() {
                Some(port) => Some(format!("{}://{host}:{port}", parsed.scheme())),
                None => Some(format!("{}://{host}", parsed.scheme())),
            }
        }
        _ => None,
    }
}

fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// =====================================================================================================================
// Mozilla mozLz40 decompression (used by Zen zen-sessions.jsonlz4 and Firefox bookmark backups)

/// Decompresses a Mozilla `mozLz40\0` file (8-byte magic + 4-byte LE uncompressed length + raw LZ4 block).
pub fn decompress_mozlz4(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 12 || &data[..8] != b"mozLz40\0" {
        return Err("not a mozLz40 file".to_string());
    }
    let expected_len = u32::from_le_bytes(data[8..12].try_into().expect("4")) as usize;
    if expected_len > 128 * 1024 * 1024 {
        return Err("mozLz40 uncompressed size exceeds 128 MiB safety limit".to_string());
    }
    let src = &data[12..];
    let mut out = Vec::with_capacity(expected_len);
    let mut pos = 0usize;

    while pos < src.len() {
        let token = src[pos];
        pos += 1;

        let mut lit_len = (token >> 4) as usize;
        if lit_len == 15 {
            loop {
                if pos >= src.len() {
                    return Err("truncated mozLz40 literal length".to_string());
                }
                let extra = src[pos] as usize;
                pos += 1;
                lit_len += extra;
                if extra != 255 {
                    break;
                }
            }
        }
        if pos + lit_len > src.len() {
            return Err("truncated mozLz40 literal bytes".to_string());
        }
        out.extend_from_slice(&src[pos..pos + lit_len]);
        pos += lit_len;

        if pos >= src.len() {
            break;
        }
        if pos + 2 > src.len() {
            return Err("truncated mozLz40 match offset".to_string());
        }
        let offset = u16::from_le_bytes([src[pos], src[pos + 1]]) as usize;
        pos += 2;
        if offset == 0 || offset > out.len() {
            return Err("invalid mozLz40 match offset".to_string());
        }

        let mut match_len = ((token & 0x0f) as usize) + 4;
        if (token & 0x0f) == 15 {
            loop {
                if pos >= src.len() {
                    return Err("truncated mozLz40 match length".to_string());
                }
                let extra = src[pos] as usize;
                pos += 1;
                match_len += extra;
                if extra != 255 {
                    break;
                }
            }
        }
        for _ in 0..match_len {
            let b = out[out.len() - offset];
            out.push(b);
        }
    }

    if out.len() != expected_len {
        return Err(format!(
            "mozLz40 length mismatch: expected {expected_len}, decoded {}",
            out.len()
        ));
    }
    Ok(out)
}

/// Encodes `plain` as an uncompressed-literals `mozLz40\0` payload (useful in tests).
#[cfg(test)]
pub fn compress_mozlz4_literals(plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + plain.len() + 16);
    out.extend_from_slice(b"mozLz40\0");
    out.extend_from_slice(&(plain.len() as u32).to_le_bytes());
    if plain.len() < 15 {
        out.push((plain.len() as u8) << 4);
    } else {
        out.push(0xf0);
        let mut rem = plain.len() - 15;
        while rem >= 255 {
            out.push(255);
            rem -= 255;
        }
        out.push(rem as u8);
    }
    out.extend_from_slice(plain);
    out
}

// =====================================================================================================================
// Chromium readers (Chrome, Chromium, Brave, Edge, Opera, Vivaldi, Arc, Dia, Ardia)

/// Reads Chromium `Local State` and returns `(profile_dir_id, display_name)` entries.
pub fn discover_chromium_profiles(user_data_dir: &Path) -> Vec<(String, String, PathBuf)> {
    let mut profiles = Vec::new();
    let local_state_path = user_data_dir.join("Local State");
    if let Ok(raw) = std::fs::read_to_string(&local_state_path)
        && let Ok(json) = serde_json::from_str::<Value>(&raw)
        && let Some(cache) = json
            .get("profile")
            .and_then(|p| p.get("info_cache"))
            .and_then(Value::as_object)
    {
        for (dir_name, meta) in cache {
            let profile_path = user_data_dir.join(dir_name);
            if profile_path.is_dir() {
                let display = meta
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(dir_name)
                    .to_string();
                profiles.push((dir_name.clone(), display, profile_path));
            }
        }
    }

    if profiles.is_empty() {
        let default_dir = user_data_dir.join("Default");
        if default_dir.is_dir() {
            profiles.push(("Default".to_string(), "Default".to_string(), default_dir));
        } else if user_data_dir.join("Bookmarks").is_file()
            || user_data_dir.join("History").is_file()
            || user_data_dir.join("Login Data").is_file()
        {
            // Opera sometimes keeps profile files directly in the user data directory.
            profiles.push((
                "Default".to_string(),
                "Default".to_string(),
                user_data_dir.to_path_buf(),
            ));
        }
    }

    profiles.sort_by(|a, b| {
        let a_def = a.0 == "Default";
        let b_def = b.0 == "Default";
        b_def
            .cmp(&a_def)
            .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
    });
    profiles
}

fn convert_chrome_bookmark_children(items: &[Value], depth: usize) -> Vec<ImportedBookmarkNode> {
    if depth > MAX_TREE_DEPTH {
        return Vec::new();
    }
    let mut out = Vec::new();
    for item in items {
        let Some(kind) = item.get("type").and_then(Value::as_str) else {
            continue;
        };
        let title = item.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
        match kind {
            "url" => {
                let Some(raw_url) = item.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let trimmed = raw_url.trim();
                let lower = trimmed.to_ascii_lowercase();
                if lower.starts_with("chrome:") || lower.starts_with("edge:") || lower.starts_with("brave:") {
                    continue;
                }
                if let Some(url) = normalize_importable_url(trimmed) {
                    let date_added = item
                        .get("date_added")
                        .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
                        .map(|t| chrome_time_to_unix_secs(t, now_unix_secs()))
                        .unwrap_or_else(now_unix_secs);
                    out.push(ImportedBookmarkNode::Bookmark {
                        title,
                        url,
                        created_at_unix: date_added,
                    });
                }
            }
            "folder" => {
                let children = item
                    .get("children")
                    .and_then(Value::as_array)
                    .map(|arr| convert_chrome_bookmark_children(arr, depth + 1))
                    .unwrap_or_default();
                out.push(ImportedBookmarkNode::Folder { title, children });
            }
            _ => {}
        }
    }
    out
}

/// Merges sibling bookmark lists from `Bookmarks` and `AccountBookmarks`, combining folders with identical names
/// recursively (matching `ChromeMigrationUtils.mergeBookmarkChildren`).
fn merge_bookmark_nodes(lists: Vec<Vec<ImportedBookmarkNode>>) -> Vec<ImportedBookmarkNode> {
    let mut merged: Vec<ImportedBookmarkNode> = Vec::new();
    let mut folder_indices: HashMap<String, usize> = HashMap::new();
    for list in lists {
        for node in list {
            match node {
                ImportedBookmarkNode::Folder { title, children } => {
                    if let Some(&idx) = folder_indices.get(&title) {
                        if let ImportedBookmarkNode::Folder {
                            children: existing_children,
                            ..
                        } = &mut merged[idx]
                        {
                            let prev = std::mem::take(existing_children);
                            *existing_children = merge_bookmark_nodes(vec![prev, children]);
                        }
                    } else {
                        let idx = merged.len();
                        folder_indices.insert(title.clone(), idx);
                        merged.push(ImportedBookmarkNode::Folder { title, children });
                    }
                }
                bookmark => merged.push(bookmark),
            }
        }
    }
    merged
}

pub fn has_chromium_bookmarks(profile_dir: &Path) -> bool {
    for name in ["Bookmarks", "AccountBookmarks"] {
        let path = profile_dir.join(name);
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(json) = serde_json::from_str::<Value>(&raw)
            && let Some(roots) = json.get("roots")
        {
            for root_key in ["bookmark_bar", "other", "synced"] {
                if roots
                    .get(root_key)
                    .and_then(|r| r.get("children"))
                    .and_then(Value::as_array)
                    .is_some_and(|c| !c.is_empty())
                {
                    return true;
                }
            }
        }
    }
    false
}

pub fn read_chromium_bookmarks(profile_dir: &Path) -> Result<ImportedBookmarkTree, String> {
    let mut bar_lists = Vec::new();
    let mut other_lists = Vec::new();
    for name in ["Bookmarks", "AccountBookmarks"] {
        let path = profile_dir.join(name);
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let json: Value = serde_json::from_str(&raw).map_err(|e| format!("parse `{}`: {e}", path.display()))?;
        let Some(roots) = json.get("roots") else {
            continue;
        };
        if let Some(arr) = roots
            .get("bookmark_bar")
            .and_then(|r| r.get("children"))
            .and_then(Value::as_array)
        {
            bar_lists.push(convert_chrome_bookmark_children(arr, 0));
        }
        for key in ["other", "synced"] {
            if let Some(arr) = roots.get(key).and_then(|r| r.get("children")).and_then(Value::as_array) {
                other_lists.push(convert_chrome_bookmark_children(arr, 0));
            }
        }
    }
    Ok(ImportedBookmarkTree {
        toolbar: merge_bookmark_nodes(bar_lists),
        menu: Vec::new(),
        other: merge_bookmark_nodes(other_lists),
    })
}

pub fn has_chromium_history(profile_dir: &Path) -> bool {
    let path = profile_dir.join("History");
    let Ok(db) = SqliteDb::open_snapshot(&path) else {
        return false;
    };
    db.query("SELECT COUNT(*) FROM urls WHERE hidden = 0")
        .ok()
        .and_then(|rows| rows.first().and_then(|r| r.first()).and_then(|v| v.as_i64()))
        .is_some_and(|count| count > 0)
}

pub fn read_chromium_history(profile_dir: &Path) -> Result<Vec<ImportedHistoryEntry>, String> {
    let path = profile_dir.join("History");
    let db = SqliteDb::open_snapshot(&path)?;
    let now = now_unix_secs() as i64;
    let min_chrome_time = unix_secs_to_chrome_time(now.saturating_sub(HISTORY_MAX_AGE_SECS));
    let sql = format!(
        "SELECT url, title, last_visit_time, visit_count FROM urls WHERE hidden = 0 AND last_visit_time > {min_chrome_time} ORDER BY last_visit_time DESC LIMIT {CHROME_HISTORY_LIMIT}"
    );
    let rows = db.query(&sql)?;
    let fallback = now_unix_secs();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let url = row.first().map(|v| v.as_string_lossy()).unwrap_or_default();
        if !crate::history_store::is_recordable(&url) {
            continue;
        }
        let title = row.get(1).map(|v| v.as_string_lossy()).unwrap_or_default();
        let visited_at_unix = row
            .get(2)
            .and_then(|v| v.as_i64())
            .map(|t| chrome_time_to_unix_secs(t, fallback))
            .unwrap_or(fallback);
        let visit_count = row.get(3).and_then(|v| v.as_i64()).unwrap_or(1).max(1) as u32;
        out.push(ImportedHistoryEntry {
            url,
            title,
            visited_at_unix,
            visit_count,
        });
    }
    Ok(out)
}

pub fn has_chromium_passwords(profile_dir: &Path) -> bool {
    let path = profile_dir.join("Login Data");
    let Ok(db) = SqliteDb::open_snapshot(&path) else {
        return false;
    };
    db.query("SELECT COUNT(*) FROM logins WHERE blacklisted_by_user = 0")
        .ok()
        .and_then(|rows| rows.first().and_then(|r| r.first()).and_then(|v| v.as_i64()))
        .is_some_and(|count| count > 0)
}

pub fn read_chromium_passwords(
    profile_dir: &Path,
    decryptor: &dyn ChromiumPasswordDecryptor,
) -> Result<(Vec<ImportedLogin>, Vec<String>), String> {
    let path = profile_dir.join("Login Data");
    let db = SqliteDb::open_snapshot(&path)?;

    // Check Chromium Login Data schema version (>= 24 prepends a 32-byte SHA-256 domain hash inside ciphertext).
    let schema_version = db
        .query("SELECT value FROM meta WHERE key = 'version' LIMIT 1")
        .ok()
        .and_then(|rows| rows.first().and_then(|r| r.first()).and_then(|v| v.as_i64()))
        .unwrap_or(0);
    let strip_domain_hash = schema_version >= 24;

    let rows = db.query(
        "SELECT origin_url, action_url, username_element, username_value, password_element, password_value, signon_realm, scheme, date_created, times_used FROM logins WHERE blacklisted_by_user = 0",
    )?;
    let fallback_ms = (now_unix_secs() as i64) * 1000;
    let mut logins = Vec::new();
    let mut warnings = Vec::new();
    let mut failed_decrypts = 0usize;
    let mut app_bound_decrypts = 0usize;

    for row in rows {
        let origin_raw = row.first().map(|v| v.as_string_lossy()).unwrap_or_default();
        let Some(origin) = login_origin_from_url(&origin_raw) else {
            continue;
        };
        let action_raw = row.get(1).map(|v| v.as_string_lossy()).unwrap_or_default();
        let username_field = row.get(2).map(|v| v.as_string_lossy()).unwrap_or_default();
        let username = row.get(3).map(|v| v.as_string_lossy()).unwrap_or_default();
        let password_field = row.get(4).map(|v| v.as_string_lossy()).unwrap_or_default();
        let password_blob = row.get(5).and_then(|v| v.as_bytes()).unwrap_or_default();
        let signon_realm = row.get(6).map(|v| v.as_string_lossy()).unwrap_or_default();
        let scheme = row.get(7).and_then(|v| v.as_i64()).unwrap_or(0);
        let time_created = row
            .get(8)
            .and_then(|v| v.as_i64())
            .map(|t| chrome_time_to_unix_ms(t, fallback_ms))
            .unwrap_or(fallback_ms);
        let times_used = row.get(9).and_then(|v| v.as_i64()).unwrap_or(0).max(0) as u32;

        let password = match decryptor.decrypt(password_blob, strip_domain_hash) {
            Ok(pw) => pw,
            Err(err) => {
                if err.contains("App-Bound Encryption") {
                    app_bound_decrypts += 1;
                } else {
                    failed_decrypts += 1;
                }
                continue;
            }
        };

        let (form_action_origin, http_realm) = match scheme {
            0 => {
                if action_raw.trim().is_empty() {
                    (Some(String::new()), None)
                } else if let Some(action_origin) = login_origin_from_url(&action_raw) {
                    (Some(action_origin), None)
                } else {
                    continue;
                }
            }
            1 | 2 => {
                let realm = signon_realm
                    .strip_prefix(&origin)
                    .map(|rest| rest.trim_start_matches('/').to_string())
                    .unwrap_or_else(|| signon_realm.clone());
                (None, Some(realm))
            }
            _ => continue,
        };

        logins.push(ImportedLogin {
            origin,
            form_action_origin,
            http_realm,
            username,
            password,
            username_field,
            password_field,
            time_created,
            time_last_used: time_created,
            time_password_changed: time_created,
            times_used,
        });
    }

    if app_bound_decrypts > 0 {
        warnings.push(format!(
            "{app_bound_decrypts} password{} use Windows App-Bound Encryption (v20) and cannot be read directly; export passwords as CSV from that browser and use Import from File.",
            if app_bound_decrypts == 1 { "" } else { "s" }
        ));
    }
    if failed_decrypts > 0 {
        warnings.push(format!(
            "{failed_decrypts} encrypted password{} could not be decrypted (keyring locked or unavailable).",
            if failed_decrypts == 1 { "" } else { "s" }
        ));
    }
    Ok((logins, warnings))
}

// =====================================================================================================================
// Arc StorableSidebar.json reader (re-expressed from ZenMigrationUtils.sys.mjs)

fn swift_pairs(list: Option<&Value>) -> Vec<(&Value, &Value)> {
    let Some(arr) = list.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len() / 2);
    let mut i = 0;
    while i + 1 < arr.len() {
        out.push((&arr[i], &arr[i + 1]));
        i += 2;
    }
    out
}

fn arc_profile_id(marker: Option<&Value>) -> String {
    marker
        .and_then(|m| m.get("custom"))
        .and_then(|c| c.get("_0"))
        .and_then(|z| z.get("directoryBasename"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(ARC_DEFAULT_PROFILE)
        .to_string()
}

fn arc_space_title(space: &Value, index: usize) -> String {
    if let Some(title) = space.get("title").and_then(Value::as_str)
        && !title.trim().is_empty()
    {
        return title.trim().to_string();
    }
    if space.get("id").and_then(Value::as_str) == Some(ARC_DEFAULT_SPACE_ID) {
        "Personal".to_string()
    } else {
        format!("Space {}", index + 1)
    }
}

fn arc_space_icon(space: &Value) -> Option<String> {
    let icon_type = space.get("customInfo")?.get("iconType")?;
    if let Some(s) = icon_type.get("emoji_v2").and_then(Value::as_str)
        && !s.is_empty()
    {
        return Some(s.to_string());
    }
    if let Some(cp) = icon_type.get("emoji").and_then(Value::as_u64)
        && let Ok(u) = u32::try_from(cp)
        && let Some(ch) = char::from_u32(u)
    {
        return Some(ch.to_string());
    }
    None
}

fn arc_color_rgb(color: &Value) -> Option<[u8; 3]> {
    let r = color.get("red")?.as_f64()?;
    let g = color.get("green")?.as_f64()?;
    let b = color.get("blue")?.as_f64()?;
    if let Some(a) = color.get("alpha").and_then(Value::as_f64)
        && a <= 0.0
    {
        return None;
    }
    let ch = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some([ch(r), ch(g), ch(b)])
}

fn arc_space_theme(space: &Value) -> Option<ImportedSpaceTheme> {
    let style = space
        .get("customInfo")?
        .get("windowTheme")?
        .get("background")?
        .get("single")?
        .get("_0")?
        .get("style")?
        .get("color")?
        .get("_0")?;

    let mut candidates: Vec<&Value> = Vec::new();
    let mut modifiers: Option<&Value> = None;
    if let Some(info) = style.get("blendedSingleColor").and_then(|v| v.get("_0")) {
        if let Some(c) = info.get("color") {
            candidates.push(c);
        }
        modifiers = info.get("modifiers");
    } else if let Some(info) = style.get("blendedGradient").and_then(|v| v.get("_0")) {
        if let Some(arr) = info.get("baseColors").and_then(Value::as_array) {
            candidates.extend(arr.iter());
        }
        if let Some(arr) = info.get("overlayColors").and_then(Value::as_array) {
            candidates.extend(arr.iter());
        }
        modifiers = info.get("modifiers");
    }

    let mut colors = Vec::new();
    for cand in candidates {
        if let Some(rgb) = arc_color_rgb(cand)
            && !colors.contains(&rgb)
            && colors.len() < 3
        {
            colors.push(rgb);
        }
    }
    if colors.is_empty() {
        return None;
    }
    let intensity = modifiers.and_then(|m| m.get("intensityFactor")).and_then(Value::as_f64);
    let noise = modifiers.and_then(|m| m.get("noiseFactor")).and_then(Value::as_f64);
    Some(imported_theme(colors, intensity, noise))
}

/// A space's theme here, from the strength and the grain (both 0 to 1) that Arc and Ardia give theirs.
pub(super) fn imported_theme(colors: Vec<[u8; 3]>, intensity: Option<f64>, grain: Option<f64>) -> ImportedSpaceTheme {
    let min_op = if cfg!(target_os = "macos") { 0.3 } else { 0.25 };
    ImportedSpaceTheme {
        colors,
        opacity: match intensity {
            Some(v) => (min_op + v.clamp(0.0, 1.0) * (0.8 - min_op)) as f32,
            None => 0.5,
        },
        texture: grain
            .map(|n| ((n.clamp(0.0, 1.0) * 16.0).round() / 16.0).min(15.0 / 16.0) as f32)
            .unwrap_or(0.0),
    }
}

fn flatten_sidebar_tabs(items: &[ImportedSidebarItem], out: &mut Vec<(String, String)>) {
    for item in items {
        match item {
            ImportedSidebarItem::Tab { title, url } => out.push((title.clone(), url.clone())),
            ImportedSidebarItem::Folder { items, .. } => flatten_sidebar_tabs(items, out),
        }
    }
}

/// Parses Arc's `StorableSidebar.json` into spaces and essentials (favorites), filtered by `profile_id` when given.
pub fn parse_arc_sidebar(sidebar: &Value, profile_id: Option<&str>) -> (Vec<(String, String)>, Vec<ImportedSpacePlan>) {
    let mut favorites: Vec<(String, String, String)> = Vec::new();
    let mut spaces: Vec<(String, ImportedSpacePlan)> = Vec::new();

    let containers = sidebar.get("sidebar").and_then(|s| s.get("containers"));
    for (kind, container) in swift_pairs(containers) {
        if kind.get("global").is_none() {
            continue;
        }
        let items_in_order: Vec<&Value> = swift_pairs(container.get("items"))
            .into_iter()
            .map(|(_, item)| item)
            .collect();
        let items_map: HashMap<&str, &Value> = items_in_order
            .iter()
            .filter_map(|item| Some((item.get("id")?.as_str()?, *item)))
            .collect();

        fn convert(
            items_map: &HashMap<&str, &Value>,
            items_in_order: &[&Value],
            parent_id: &str,
            depth: usize,
        ) -> Vec<ImportedSidebarItem> {
            if depth > MAX_TREE_DEPTH {
                return Vec::new();
            }
            let mut children: Vec<&Value> = items_map
                .get(parent_id)
                .and_then(|p| p.get("childrenIds"))
                .and_then(Value::as_array)
                .map(|ids| {
                    ids.iter()
                        .filter_map(Value::as_str)
                        .filter_map(|id| items_map.get(id).copied())
                        .collect()
                })
                .unwrap_or_default();
            if children.is_empty() {
                children = items_in_order
                    .iter()
                    .copied()
                    .filter(|item| item.get("parentID").and_then(Value::as_str) == Some(parent_id))
                    .collect();
            }

            let mut out = Vec::new();
            for item in children {
                let Some(data) = item.get("data") else {
                    continue;
                };
                if let Some(tab) = data.get("tab") {
                    if let Some(raw_url) = tab.get("savedURL").and_then(Value::as_str)
                        && let Some(url) = normalize_importable_url(raw_url)
                    {
                        // The item has a title of its own only when the user renamed the tab.
                        let title = [item.get("title"), tab.get("savedTitle")]
                            .into_iter()
                            .filter_map(|title| title?.as_str())
                            .map(str::trim)
                            .find(|title| !title.is_empty())
                            .unwrap_or_default()
                            .to_string();
                        out.push(ImportedSidebarItem::Tab { title, url });
                    }
                } else if data.get("list").is_some() {
                    if let Some(id) = item.get("id").and_then(Value::as_str) {
                        let folder_items = convert(items_map, items_in_order, id, depth + 1);
                        if !folder_items.is_empty() {
                            let title = item
                                .get("title")
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string();
                            out.push(ImportedSidebarItem::Folder {
                                title,
                                collapsed: true,
                                items: folder_items,
                            });
                        }
                    }
                } else if data.get("splitView").is_some()
                    && let Some(id) = item.get("id").and_then(Value::as_str)
                {
                    out.extend(convert(items_map, items_in_order, id, depth + 1));
                }
            }
            out
        }

        for (marker, container_id) in swift_pairs(container.get("topAppsContainerIDs")) {
            if let Some(cid) = container_id.as_str() {
                let prof = arc_profile_id(Some(marker));
                let mut flat = Vec::new();
                flatten_sidebar_tabs(&convert(&items_map, &items_in_order, cid, 0), &mut flat);
                for (title, url) in flat {
                    favorites.push((prof.clone(), title, url));
                }
            }
        }

        for (_, space) in swift_pairs(container.get("spaces")) {
            if !space.is_object() {
                continue;
            }
            // Arc writes the containers of a space in an older and a newer form, and not always both.
            let pinned_id = [space.get("newContainerIDs"), space.get("containerIDs")]
                .into_iter()
                .flat_map(swift_pairs)
                .find(|(kind, _)| kind.as_str() == Some("pinned") || kind.get("pinned").is_some())
                .and_then(|(_, id)| id.as_str());
            let items = pinned_id
                .map(|pinned| convert(&items_map, &items_in_order, pinned, 0))
                .unwrap_or_default();
            let prof = arc_profile_id(space.get("profile"));
            let idx = spaces.len();
            spaces.push((
                prof,
                ImportedSpacePlan {
                    name: arc_space_title(space, idx),
                    icon: arc_space_icon(space),
                    theme: arc_space_theme(space),
                    items,
                },
            ));
        }
    }

    let filter = |p: &str| profile_id.is_none_or(|target| target == p);
    let favs = favorites
        .into_iter()
        .filter(|(p, _, _)| filter(p))
        .map(|(_, t, u)| (t, u))
        .collect();
    let sp = spaces.into_iter().filter(|(p, _)| filter(p)).map(|(_, s)| s).collect();
    (favs, sp)
}

pub fn arc_sidebar_path(user_data_dir: &Path) -> Option<PathBuf> {
    let direct = user_data_dir.join("StorableSidebar.json");
    if direct.is_file() {
        return Some(direct);
    }
    let parent = user_data_dir.parent()?.join("StorableSidebar.json");
    parent.is_file().then_some(parent)
}

// =====================================================================================================================
// Firefox & Zen profile readers (profiles.ini, places.sqlite, logins.json + key4.db, zen-sessions.jsonlz4)

/// Parses a Mozilla `profiles.ini` file into `(profile_id, display_name, absolute_dir)` entries.
pub fn discover_mozilla_profiles(base_dir: &Path) -> Vec<(String, String, PathBuf)> {
    let mut profiles = Vec::new();
    let ini_path = base_dir.join("profiles.ini");
    if let Ok(content) = std::fs::read_to_string(&ini_path) {
        let mut sections: Vec<HashMap<String, String>> = Vec::new();
        let mut install_defaults: Vec<String> = Vec::new();
        let mut current: Option<HashMap<String, String>> = None;
        let mut in_install_section = false;
        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                if let Some(sec) = current.take() {
                    sections.push(sec);
                }
                let header = &line[1..line.len() - 1];
                in_install_section = header.starts_with("Install");
                if header.starts_with("Profile") {
                    current = Some(HashMap::new());
                }
            } else if in_install_section
                && let Some((k, v)) = line.split_once('=')
                && k.trim().eq_ignore_ascii_case("Default")
            {
                let val = v.trim();
                if !val.is_empty() {
                    install_defaults.push(val.replace('\\', "/"));
                }
            } else if let Some(sec) = current.as_mut()
                && let Some((k, v)) = line.split_once('=')
            {
                sec.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        if let Some(sec) = current {
            sections.push(sec);
        }

        let mut ranked: Vec<(bool, String, String, PathBuf)> = Vec::new();
        for sec in sections {
            let Some(path_str) = sec.get("Path") else {
                continue;
            };
            let is_relative = sec.get("IsRelative").map(String::as_str).unwrap_or("1") != "0";
            let dir = if is_relative {
                base_dir.join(path_str)
            } else {
                PathBuf::from(path_str)
            };
            if !dir.is_dir() {
                continue;
            }
            let name = sec
                .get("Name")
                .filter(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| path_str.clone());
            let norm_path = path_str.replace('\\', "/");
            let is_default = sec.get("Default").map(String::as_str) == Some("1")
                || install_defaults.iter().any(|d| d.eq_ignore_ascii_case(&norm_path));
            let id = dir.to_string_lossy().into_owned();
            ranked.push((is_default, id, name, dir));
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.to_lowercase().cmp(&b.2.to_lowercase())));
        for (_, id, name, dir) in ranked {
            profiles.push((id, name, dir));
        }
    }

    // Fallback: scan immediate subdirectories containing `places.sqlite` or `zen-sessions.jsonlz4`.
    if profiles.is_empty()
        && let Ok(entries) = std::fs::read_dir(base_dir)
    {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir()
                && (path.join("places.sqlite").is_file()
                    || path.join("logins.json").is_file()
                    || path.join("zen-sessions.jsonlz4").is_file()
                    || path.join("zen-sessions.json").is_file())
            {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Default")
                    .to_string();
                profiles.push((path.to_string_lossy().into_owned(), name, path));
            }
        }
    }
    profiles
}

pub fn has_firefox_bookmarks(profile_dir: &Path) -> bool {
    let path = profile_dir.join("places.sqlite");
    let Ok(db) = SqliteDb::open_snapshot(&path) else {
        return false;
    };
    db.query("SELECT COUNT(*) FROM moz_bookmarks WHERE type = 1 AND fk IS NOT NULL")
        .ok()
        .and_then(|rows| rows.first().and_then(|r| r.first()).and_then(|v| v.as_i64()))
        .is_some_and(|n| n > 0)
}

pub fn read_firefox_bookmarks(profile_dir: &Path) -> Result<ImportedBookmarkTree, String> {
    let path = profile_dir.join("places.sqlite");
    let db = SqliteDb::open_snapshot(&path)?;
    let rows = db.query(
        "SELECT b.id, b.type, b.parent, b.position, b.title, b.guid, b.dateAdded, p.url \
         FROM moz_bookmarks b LEFT JOIN moz_places p ON b.fk = p.id \
         ORDER BY b.parent ASC, b.position ASC",
    )?;

    #[derive(Clone)]
    struct BmRow {
        id: i64,
        kind: i64,
        title: String,
        url: Option<String>,
        created_at_unix: u64,
    }

    let mut children_by_parent: BTreeMap<i64, Vec<BmRow>> = BTreeMap::new();
    let mut root_ids: HashMap<String, i64> = HashMap::new();
    let fallback = now_unix_secs();

    for row in rows {
        let id = row.first().and_then(|v| v.as_i64()).unwrap_or(0);
        let kind = row.get(1).and_then(|v| v.as_i64()).unwrap_or(0);
        let parent = row.get(2).and_then(|v| v.as_i64()).unwrap_or(0);
        let title = row.get(4).map(|v| v.as_string_lossy()).unwrap_or_default();
        let guid = row.get(5).map(|v| v.as_string_lossy()).unwrap_or_default();
        let date_added = row
            .get(6)
            .and_then(|v| v.as_i64())
            .filter(|&us| us > 0)
            .map(|us| (us / 1_000_000) as u64)
            .unwrap_or(fallback);
        let url = row.get(7).and_then(|v| v.as_str()).map(str::to_string);

        if matches!(
            guid.as_str(),
            "toolbar_____" | "menu________" | "unfiled_____" | "mobile______"
        ) {
            root_ids.insert(guid, id);
        }
        children_by_parent.entry(parent).or_default().push(BmRow {
            id,
            kind,
            title,
            url,
            created_at_unix: date_added,
        });
    }

    fn build_nodes(
        children_by_parent: &BTreeMap<i64, Vec<BmRow>>,
        parent_id: i64,
        depth: usize,
    ) -> Vec<ImportedBookmarkNode> {
        if depth > MAX_TREE_DEPTH {
            return Vec::new();
        }
        let Some(children) = children_by_parent.get(&parent_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for row in children {
            match row.kind {
                1 => {
                    if let Some(raw_url) = &row.url
                        && let Some(url) = normalize_importable_url(raw_url)
                    {
                        out.push(ImportedBookmarkNode::Bookmark {
                            title: row.title.clone(),
                            url,
                            created_at_unix: row.created_at_unix,
                        });
                    }
                }
                2 => {
                    let sub = build_nodes(children_by_parent, row.id, depth + 1);
                    out.push(ImportedBookmarkNode::Folder {
                        title: row.title.clone(),
                        children: sub,
                    });
                }
                _ => {}
            }
        }
        out
    }

    let toolbar = root_ids
        .get("toolbar_____")
        .map(|&id| build_nodes(&children_by_parent, id, 0))
        .unwrap_or_default();
    let menu = root_ids
        .get("menu________")
        .map(|&id| build_nodes(&children_by_parent, id, 0))
        .unwrap_or_default();
    let mut other = root_ids
        .get("unfiled_____")
        .map(|&id| build_nodes(&children_by_parent, id, 0))
        .unwrap_or_default();
    if let Some(&mobile_id) = root_ids.get("mobile______") {
        other.extend(build_nodes(&children_by_parent, mobile_id, 0));
    }

    Ok(ImportedBookmarkTree { toolbar, menu, other })
}

pub fn has_firefox_history(profile_dir: &Path) -> bool {
    let path = profile_dir.join("places.sqlite");
    let Ok(db) = SqliteDb::open_snapshot(&path) else {
        return false;
    };
    db.query("SELECT COUNT(*) FROM moz_places WHERE hidden = 0 AND visit_count > 0")
        .ok()
        .and_then(|rows| rows.first().and_then(|r| r.first()).and_then(|v| v.as_i64()))
        .is_some_and(|n| n > 0)
}

/// Reads a Firefox-family profile's cookies (`cookies.sqlite`, `moz_cookies`), the default context only: cookies of
/// containers and private browsing (non-empty `originAttributes`) are left out, as are expired ones. Firefox keeps
/// `expiry` in seconds (older) or milliseconds (newer) and `creationTime` in microseconds.
pub fn read_firefox_cookies(profile_dir: &Path) -> Result<Vec<crate::import::ImportedCookie>, String> {
    let path = profile_dir.join("cookies.sqlite");
    let db = SqliteDb::open_snapshot(&path)?;
    if !db.has_table("moz_cookies") {
        return Ok(Vec::new());
    }
    let rows = db.query(
        "SELECT host, name, value, path, expiry, creationTime, isSecure, isHttpOnly, sameSite, originAttributes \
         FROM moz_cookies",
    )?;
    let now = now_unix_secs() as i64;
    let mut cookies = Vec::new();
    for row in rows {
        let text = |i: usize| row.get(i).map(|v| v.as_string_lossy()).unwrap_or_default();
        let int = |i: usize| row.get(i).and_then(|v| v.as_i64()).unwrap_or(0);
        if !text(9).is_empty() {
            continue;
        }
        let raw_expiry = int(4);
        let expiry = if raw_expiry > 100_000_000_000 {
            raw_expiry / 1000
        } else {
            raw_expiry
        };
        if expiry > 0 && expiry <= now {
            continue;
        }
        let host = text(0);
        let name = text(1);
        if host.is_empty() || name.is_empty() && text(2).is_empty() {
            continue;
        }
        cookies.push(crate::import::ImportedCookie {
            host,
            name,
            value: text(2),
            path: Some(text(3))
                .filter(|p| !p.is_empty())
                .unwrap_or_else(|| "/".to_string()),
            expiry,
            creation: int(5) / 1_000_000,
            secure: int(6) != 0,
            http_only: int(7) != 0,
            same_site: match int(8) {
                0 => "none",
                1 => "lax",
                2 => "strict",
                _ => "",
            }
            .to_string(),
        });
    }
    Ok(cookies)
}

pub fn read_firefox_history(profile_dir: &Path) -> Result<Vec<ImportedHistoryEntry>, String> {
    let path = profile_dir.join("places.sqlite");
    let db = SqliteDb::open_snapshot(&path)?;
    let now = now_unix_secs() as i64;
    let min_prtime = now.saturating_sub(HISTORY_MAX_AGE_SECS).saturating_mul(1_000_000);
    let sql = if db.has_table("moz_historyvisits") {
        format!(
            "SELECT p.url, p.title, p.visit_count, COALESCE(MAX(v.visit_date), p.last_visit_date, 0) AS last_at \
             FROM moz_places p LEFT JOIN moz_historyvisits v ON v.place_id = p.id \
             WHERE p.hidden = 0 AND p.visit_count > 0 \
             GROUP BY p.id \
             HAVING last_at >= {min_prtime} OR last_at = 0 \
             ORDER BY last_at DESC LIMIT 5000"
        )
    } else {
        format!(
            "SELECT p.url, p.title, p.visit_count, COALESCE(p.last_visit_date, 0) AS last_at \
             FROM moz_places p \
             WHERE p.hidden = 0 AND p.visit_count > 0 \
               AND (COALESCE(p.last_visit_date, 0) >= {min_prtime} OR COALESCE(p.last_visit_date, 0) = 0) \
             ORDER BY last_at DESC LIMIT 5000"
        )
    };
    let rows = db.query(&sql)?;
    let fallback = now_unix_secs();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let url = row.first().map(|v| v.as_string_lossy()).unwrap_or_default();
        if !crate::history_store::is_recordable(&url) {
            continue;
        }
        let title = row.get(1).map(|v| v.as_string_lossy()).unwrap_or_default();
        let visit_count = row.get(2).and_then(|v| v.as_i64()).unwrap_or(1).max(1) as u32;
        let visited_at_unix = row
            .get(3)
            .and_then(|v| v.as_i64())
            .filter(|&us| us > 0)
            .map(|us| (us / 1_000_000) as u64)
            .unwrap_or(fallback);
        out.push(ImportedHistoryEntry {
            url,
            title,
            visited_at_unix,
            visit_count,
        });
    }
    Ok(out)
}

pub fn has_firefox_passwords(profile_dir: &Path) -> bool {
    let logins_path = profile_dir.join("logins.json");
    let Ok(raw) = std::fs::read_to_string(&logins_path) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<Value>(&raw) else {
        return false;
    };
    json.get("logins")
        .and_then(Value::as_array)
        .is_some_and(|arr| !arr.is_empty())
}

pub fn read_firefox_passwords(profile_dir: &Path) -> Result<(Vec<ImportedLogin>, Vec<String>), String> {
    let logins_path = profile_dir.join("logins.json");
    let raw = std::fs::read_to_string(&logins_path).map_err(|e| format!("read logins.json: {e}"))?;
    let json: Value = serde_json::from_str(&raw).map_err(|e| format!("parse logins.json: {e}"))?;
    let Some(entries) = json.get("logins").and_then(Value::as_array) else {
        return Ok((Vec::new(), Vec::new()));
    };
    if entries.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }

    let key4_path = profile_dir.join("key4.db");
    let mut warnings = Vec::new();
    let decryptor = if key4_path.is_file() {
        match FirefoxKey4Decryptor::open(&key4_path, "") {
            Ok(dec) => Some(dec),
            Err(err) => {
                warnings.push(err);
                None
            }
        }
    } else {
        None
    };

    let fallback_ms = (now_unix_secs() as i64) * 1000;
    let mut logins = Vec::new();
    let mut failed_decrypts = 0usize;

    for entry in entries {
        let hostname = entry
            .get("hostname")
            .or_else(|| entry.get("origin"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(origin) = login_origin_from_url(hostname) else {
            continue;
        };
        let username = if let Some(enc) = entry.get("encryptedUsername").and_then(Value::as_str) {
            match decryptor.as_ref().map(|d| d.decrypt_login_field(enc)) {
                Some(Ok(u)) => u,
                _ => {
                    failed_decrypts += 1;
                    continue;
                }
            }
        } else {
            entry
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let password = if let Some(enc) = entry.get("encryptedPassword").and_then(Value::as_str) {
            match decryptor.as_ref().map(|d| d.decrypt_login_field(enc)) {
                Some(Ok(p)) => p,
                _ => {
                    failed_decrypts += 1;
                    continue;
                }
            }
        } else {
            entry
                .get("password")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };

        let form_action_origin = entry
            .get("formSubmitURL")
            .and_then(Value::as_str)
            .map(|s| login_origin_from_url(s).unwrap_or_else(|| s.to_string()));
        let http_realm = entry.get("httpRealm").and_then(Value::as_str).map(str::to_string);
        let username_field = entry
            .get("usernameField")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let password_field = entry
            .get("passwordField")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let time_created = entry.get("timeCreated").and_then(Value::as_i64).unwrap_or(fallback_ms);
        let time_last_used = entry
            .get("timeLastUsed")
            .and_then(Value::as_i64)
            .unwrap_or(time_created);
        let time_password_changed = entry
            .get("timePasswordChanged")
            .and_then(Value::as_i64)
            .unwrap_or(time_created);
        let times_used = entry.get("timesUsed").and_then(Value::as_u64).unwrap_or(0) as u32;

        logins.push(ImportedLogin {
            origin,
            form_action_origin,
            http_realm,
            username,
            password,
            username_field,
            password_field,
            time_created,
            time_last_used,
            time_password_changed,
            times_used,
        });
    }

    if failed_decrypts > 0 && warnings.is_empty() {
        warnings.push(format!(
            "{failed_decrypts} Firefox/Zen login{} could not be decrypted.",
            if failed_decrypts == 1 { "" } else { "s" }
        ));
    }
    Ok((logins, warnings))
}

// =====================================================================================================================
// Zen profile spaces, pinned tabs, folders, and essentials reader

pub fn has_zen_spaces(profile_dir: &Path) -> bool {
    if profile_dir.join("zen-sessions.jsonlz4").is_file() || profile_dir.join("zen-sessions.json").is_file() {
        return true;
    }
    let places = profile_dir.join("places.sqlite");
    if let Ok(db) = SqliteDb::open_snapshot(&places) {
        return db.has_table("zen_workspaces") || db.has_table("zen_pins");
    }
    false
}

fn parse_zen_theme_json(theme: &Value) -> Option<ImportedSpaceTheme> {
    let mut colors = Vec::new();
    if let Some(arr) = theme.get("gradientColors").and_then(Value::as_array) {
        for stop in arr {
            if let Some(rgb) = stop.get("c").and_then(Value::as_array)
                && rgb.len() >= 3
            {
                let r = rgb[0].as_u64().unwrap_or(0).min(255) as u8;
                let g = rgb[1].as_u64().unwrap_or(0).min(255) as u8;
                let b = rgb[2].as_u64().unwrap_or(0).min(255) as u8;
                colors.push([r, g, b]);
            }
        }
    }
    if colors.is_empty() {
        return None;
    }
    let opacity = theme.get("opacity").and_then(Value::as_f64).unwrap_or(0.5) as f32;
    let texture = theme.get("texture").and_then(Value::as_f64).unwrap_or(0.0) as f32;
    Some(ImportedSpaceTheme {
        colors,
        opacity,
        texture,
    })
}

/// Reads Zen spaces, essentials, pinned tabs, and folders from `zen-sessions.jsonlz4` / `zen-sessions.json`,
/// falling back to `places.sqlite`'s `zen_workspaces` and `zen_pins` tables (matching `ZenSessionManager.sys.mjs`).
pub fn read_zen_spaces(profile_dir: &Path) -> Result<ImportedSpacesData, String> {
    // 1. Prefer `zen-sessions.jsonlz4` (or plain `zen-sessions.json`).
    let session_json: Option<Value> = if profile_dir.join("zen-sessions.jsonlz4").is_file() {
        let bytes = std::fs::read(profile_dir.join("zen-sessions.jsonlz4"))
            .map_err(|e| format!("read zen-sessions.jsonlz4: {e}"))?;
        let plain = decompress_mozlz4(&bytes)?;
        serde_json::from_slice(&plain).ok()
    } else if profile_dir.join("zen-sessions.json").is_file() {
        let raw = std::fs::read_to_string(profile_dir.join("zen-sessions.json"))
            .map_err(|e| format!("read zen-sessions.json: {e}"))?;
        serde_json::from_str(&raw).ok()
    } else {
        None
    };

    if let Some(json) = session_json
        && let Some(spaces_arr) = json.get("spaces").and_then(Value::as_array)
        && !spaces_arr.is_empty()
    {
        return Ok(parse_zen_session_json(&json));
    }

    // 2. Fallback to `places.sqlite` (`zen_workspaces` + `zen_pins` tables).
    let places = profile_dir.join("places.sqlite");
    if places.is_file() {
        let db = SqliteDb::open_snapshot(&places)?;
        return read_zen_spaces_from_sqlite(&db);
    }

    Ok((Vec::new(), Vec::new()))
}

fn parse_zen_session_json(json: &Value) -> (Vec<(String, String)>, Vec<ImportedSpacePlan>) {
    let mut space_order: Vec<String> = Vec::new();
    let mut space_plans: HashMap<String, ImportedSpacePlan> = HashMap::new();

    if let Some(spaces) = json.get("spaces").and_then(Value::as_array) {
        for (idx, sp) in spaces.iter().enumerate() {
            let uuid = sp
                .get("uuid")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("zen-space-{idx}"));
            let name = sp
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|| format!("Space {}", idx + 1));
            let icon = sp
                .get("icon")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let theme = sp.get("theme").and_then(parse_zen_theme_json);
            space_order.push(uuid.clone());
            space_plans.insert(
                uuid,
                ImportedSpacePlan {
                    name,
                    icon,
                    theme,
                    items: Vec::new(),
                },
            );
        }
    }

    #[derive(Clone)]
    struct RawFolder {
        id: String,
        name: String,
        space_uuid: String,
        parent_id: Option<String>,
        collapsed: bool,
    }

    let mut folders: Vec<RawFolder> = Vec::new();
    if let Some(arr) = json.get("folders").and_then(Value::as_array) {
        for f in arr {
            let Some(id) = f.get("id").and_then(Value::as_str) else {
                continue;
            };
            let name = f
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Folder")
                .to_string();
            let space_uuid = f
                .get("workspaceId")
                .or_else(|| f.get("zenWorkspace"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let parent_id = f
                .get("parentId")
                .or_else(|| f.get("parent"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let collapsed = f.get("collapsed").and_then(Value::as_bool).unwrap_or(true);
            folders.push(RawFolder {
                id: id.to_string(),
                name,
                space_uuid,
                parent_id,
                collapsed,
            });
        }
    }

    let mut essentials: Vec<(String, String)> = Vec::new();
    let mut tabs_by_folder: HashMap<String, Vec<ImportedSidebarItem>> = HashMap::new();
    let mut loose_pinned_by_space: HashMap<String, Vec<ImportedSidebarItem>> = HashMap::new();

    if let Some(tabs) = json.get("tabs").and_then(Value::as_array) {
        for tab in tabs {
            let is_essential = tab.get("zenEssential").and_then(Value::as_bool).unwrap_or(false);
            let is_pinned = tab.get("pinned").and_then(Value::as_bool).unwrap_or(false) || is_essential;
            if !is_pinned {
                continue;
            }
            let raw_url = tab
                .get("entries")
                .and_then(Value::as_array)
                .and_then(|e| e.last())
                .and_then(|e| e.get("url"))
                .and_then(Value::as_str)
                .or_else(|| tab.get("url").and_then(Value::as_str))
                .unwrap_or_default();
            let Some(url) = normalize_importable_url(raw_url) else {
                continue;
            };
            let title = tab
                .get("zenStaticLabel")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    tab.get("entries")
                        .and_then(Value::as_array)
                        .and_then(|e| e.last())
                        .and_then(|e| e.get("title"))
                        .and_then(Value::as_str)
                })
                .or_else(|| tab.get("title").and_then(Value::as_str))
                .unwrap_or_default()
                .to_string();

            if is_essential {
                essentials.push((title, url));
                continue;
            }
            let item = ImportedSidebarItem::Tab { title, url };
            if let Some(gid) = tab
                .get("groupId")
                .or_else(|| tab.get("folderId"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                tabs_by_folder.entry(gid.to_string()).or_default().push(item);
            } else {
                let ws = tab
                    .get("zenWorkspace")
                    .or_else(|| tab.get("workspaceId"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                loose_pinned_by_space.entry(ws).or_default().push(item);
            }
        }
    }

    fn build_folder_tree(
        folder: &RawFolder,
        all_folders: &[RawFolder],
        tabs_by_folder: &HashMap<String, Vec<ImportedSidebarItem>>,
        depth: usize,
    ) -> ImportedSidebarItem {
        let mut items = tabs_by_folder.get(&folder.id).cloned().unwrap_or_default();
        if depth < MAX_TREE_DEPTH {
            for child in all_folders
                .iter()
                .filter(|c| c.parent_id.as_deref() == Some(folder.id.as_str()))
            {
                items.push(build_folder_tree(child, all_folders, tabs_by_folder, depth + 1));
            }
        }
        ImportedSidebarItem::Folder {
            title: folder.name.clone(),
            collapsed: folder.collapsed,
            items,
        }
    }

    let first_space_uuid = space_order.first().cloned().unwrap_or_default();
    for folder in folders.iter().filter(|f| f.parent_id.is_none()) {
        let target_ws = if space_plans.contains_key(&folder.space_uuid) {
            folder.space_uuid.clone()
        } else {
            first_space_uuid.clone()
        };
        if let Some(plan) = space_plans.get_mut(&target_ws) {
            plan.items.push(build_folder_tree(folder, &folders, &tabs_by_folder, 0));
        }
    }
    for (ws, items) in loose_pinned_by_space {
        let target_ws = if space_plans.contains_key(&ws) {
            ws
        } else {
            first_space_uuid.clone()
        };
        if let Some(plan) = space_plans.get_mut(&target_ws) {
            plan.items.extend(items);
        }
    }

    let ordered_plans = space_order
        .into_iter()
        .filter_map(|uuid| space_plans.remove(&uuid))
        .collect();
    (essentials, ordered_plans)
}

fn read_zen_spaces_from_sqlite(db: &SqliteDb) -> Result<ImportedSpacesData, String> {
    let mut space_order: Vec<String> = Vec::new();
    let mut space_plans: HashMap<String, ImportedSpacePlan> = HashMap::new();

    if db.has_table("zen_workspaces")
        && let Ok(rows) = db.query(
            "SELECT uuid, name, icon, theme_colors, theme_opacity, theme_texture FROM zen_workspaces ORDER BY position ASC",
        )
    {
        for (idx, row) in rows.into_iter().enumerate() {
            let uuid = row.first().map(|v| v.as_string_lossy()).unwrap_or_default();
            let name = row
                .get(1)
                .map(|v| v.as_string_lossy())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("Space {}", idx + 1));
            let icon = row
                .get(2)
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let theme = row
                .get(3)
                .and_then(|v| v.as_str())
                .and_then(|s| serde_json::from_str::<Value>(s).ok())
                .and_then(|colors_val| {
                    let mut obj = serde_json::Map::new();
                    obj.insert("gradientColors".to_string(), colors_val);
                    if let Some(op) = row.get(4).and_then(|v| v.as_f64()) {
                        obj.insert("opacity".to_string(), Value::from(op));
                    }
                    if let Some(tex) = row.get(5).and_then(|v| v.as_f64()) {
                        obj.insert("texture".to_string(), Value::from(tex));
                    }
                    parse_zen_theme_json(&Value::Object(obj))
                });
            space_order.push(uuid.clone());
            space_plans.insert(
                uuid,
                ImportedSpacePlan {
                    name,
                    icon,
                    theme,
                    items: Vec::new(),
                },
            );
        }
    }

    let mut essentials = Vec::new();
    if db.has_table("zen_pins")
        && let Ok(rows) = db.query(
            "SELECT uuid, title, url, workspace_uuid, is_essential, is_group, folder_parent_uuid, is_folder_collapsed \
             FROM zen_pins ORDER BY position ASC",
        )
    {
        #[derive(Clone)]
        struct PinRow {
            uuid: String,
            title: String,
            url: String,
            workspace_uuid: String,
            is_essential: bool,
            is_group: bool,
            parent_uuid: Option<String>,
            collapsed: bool,
        }

        let pins: Vec<PinRow> = rows
            .into_iter()
            .map(|r| PinRow {
                uuid: r.first().map(|v| v.as_string_lossy()).unwrap_or_default(),
                title: r.get(1).map(|v| v.as_string_lossy()).unwrap_or_default(),
                url: r.get(2).map(|v| v.as_string_lossy()).unwrap_or_default(),
                workspace_uuid: r.get(3).map(|v| v.as_string_lossy()).unwrap_or_default(),
                is_essential: r.get(4).and_then(|v| v.as_i64()).unwrap_or(0) != 0,
                is_group: r.get(5).and_then(|v| v.as_i64()).unwrap_or(0) != 0,
                parent_uuid: r
                    .get(6)
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
                collapsed: r.get(7).and_then(|v| v.as_i64()).unwrap_or(1) != 0,
            })
            .collect();

        fn build_pin_children(pins: &[PinRow], parent: &str, depth: usize) -> Vec<ImportedSidebarItem> {
            if depth > MAX_TREE_DEPTH {
                return Vec::new();
            }
            let mut out = Vec::new();
            for p in pins.iter().filter(|p| p.parent_uuid.as_deref() == Some(parent)) {
                if p.is_group {
                    let sub = build_pin_children(pins, &p.uuid, depth + 1);
                    out.push(ImportedSidebarItem::Folder {
                        title: if p.title.trim().is_empty() {
                            "Folder".to_string()
                        } else {
                            p.title.clone()
                        },
                        collapsed: p.collapsed,
                        items: sub,
                    });
                } else if let Some(url) = normalize_importable_url(&p.url) {
                    out.push(ImportedSidebarItem::Tab {
                        title: p.title.clone(),
                        url,
                    });
                }
            }
            out
        }

        let first_ws = space_order.first().cloned().unwrap_or_default();
        for p in &pins {
            if p.parent_uuid.is_some() {
                continue;
            }
            if p.is_essential {
                if let Some(url) = normalize_importable_url(&p.url) {
                    essentials.push((p.title.clone(), url));
                }
                continue;
            }
            let target_ws = if space_plans.contains_key(&p.workspace_uuid) {
                p.workspace_uuid.clone()
            } else {
                first_ws.clone()
            };
            let Some(plan) = space_plans.get_mut(&target_ws) else {
                continue;
            };
            if p.is_group {
                let sub = build_pin_children(&pins, &p.uuid, 0);
                plan.items.push(ImportedSidebarItem::Folder {
                    title: if p.title.trim().is_empty() {
                        "Folder".to_string()
                    } else {
                        p.title.clone()
                    },
                    collapsed: p.collapsed,
                    items: sub,
                });
            } else if let Some(url) = normalize_importable_url(&p.url) {
                plan.items.push(ImportedSidebarItem::Tab {
                    title: p.title.clone(),
                    url,
                });
            }
        }
    }

    let ordered_plans = space_order
        .into_iter()
        .filter_map(|uuid| space_plans.remove(&uuid))
        .collect();
    Ok((essentials, ordered_plans))
}

// =====================================================================================================================
// Bookmark HTML & Firefox JSON file parsers

fn unescape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let mut entity = String::new();
        while let Some(&next) = chars.peek() {
            chars.next();
            if next == ';' {
                break;
            }
            entity.push(next);
            if entity.len() > 10 {
                break;
            }
        }
        match entity.as_str() {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" | "#39" | "#x27" => out.push('\''),
            "nbsp" => out.push(' '),
            s if s.starts_with("#x") || s.starts_with("#X") => {
                if let Some(c) = u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            s if s.starts_with('#') => {
                if let Some(c) = s[1..].parse::<u32>().ok().and_then(char::from_u32) {
                    out.push(c);
                }
            }
            other => {
                out.push('&');
                out.push_str(other);
                out.push(';');
            }
        }
    }
    out
}

fn extract_html_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{attr_name}=");
    let pos = lower.find(&needle)?;
    let rest = &tag[pos + needle.len()..];
    let rest = rest.trim_start();
    if let Some(after_q) = rest.strip_prefix('"') {
        let end = after_q.find('"')?;
        Some(unescape_html(&after_q[..end]))
    } else if let Some(after_q) = rest.strip_prefix('\'') {
        let end = after_q.find('\'')?;
        Some(unescape_html(&after_q[..end]))
    } else {
        let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
        Some(unescape_html(&rest[..end]))
    }
}

/// Parses a Netscape Bookmark HTML file (`<!DOCTYPE NETSCAPE-Bookmark-file-1>`) into an [`ImportedBookmarkTree`].
pub fn parse_bookmarks_html(html: &str) -> ImportedBookmarkTree {
    let mut stack: Vec<(String, bool, Vec<ImportedBookmarkNode>)> = vec![(String::new(), false, Vec::new())];
    let mut pending_folder: Option<(String, bool)> = None;
    let fallback = now_unix_secs();

    let mut pos = 0usize;
    while pos < html.len() {
        let Some(lt_rel) = html[pos..].find('<') else {
            break;
        };
        let tag_start = pos + lt_rel;
        let Some(gt_rel) = html[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + gt_rel + 1;
        let tag_inner = html[tag_start + 1..tag_end - 1].trim();
        let tag_lower = tag_inner.to_ascii_lowercase();
        pos = tag_end;

        if tag_lower.starts_with("h3") && (tag_lower.len() == 2 || tag_lower.as_bytes()[2].is_ascii_whitespace()) {
            let is_toolbar = tag_lower.contains("personal_toolbar_folder=\"true\"");
            let end_idx = html[pos..]
                .to_ascii_lowercase()
                .find("</h3")
                .map(|r| pos + r)
                .unwrap_or(pos);
            let title = unescape_html(html[pos..end_idx].trim());
            pending_folder = Some((title, is_toolbar));
            pos = end_idx;
        } else if tag_lower.starts_with("dl") && (tag_lower.len() == 2 || tag_lower.as_bytes()[2].is_ascii_whitespace())
        {
            if let Some((title, is_toolbar)) = pending_folder.take() {
                stack.push((title, is_toolbar, Vec::new()));
            }
        } else if tag_lower.starts_with("/dl") {
            if stack.len() > 1 {
                let (title, is_toolbar, children) = stack.pop().expect("len > 1");
                if is_toolbar && stack.len() == 1 {
                    // Place the Personal Toolbar Folder directly as a tagged top-level folder so the caller routes it.
                    stack[0].2.push(ImportedBookmarkNode::Folder {
                        title: format!("__toolbar__:{title}"),
                        children,
                    });
                } else if let Some(parent) = stack.last_mut() {
                    parent.2.push(ImportedBookmarkNode::Folder { title, children });
                }
            }
        } else if tag_lower.starts_with('a') && tag_lower.len() > 1 && tag_lower.as_bytes()[1].is_ascii_whitespace() {
            let href = extract_html_attr(tag_inner, "href");
            let add_date = extract_html_attr(tag_inner, "add_date")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(fallback);
            let end_idx = html[pos..]
                .to_ascii_lowercase()
                .find("</a")
                .map(|r| pos + r)
                .unwrap_or(pos);
            let title = unescape_html(html[pos..end_idx].trim());
            pos = end_idx;
            if let Some(raw_url) = href
                && let Some(url) = normalize_importable_url(&raw_url)
                && let Some(parent) = stack.last_mut()
            {
                parent.2.push(ImportedBookmarkNode::Bookmark {
                    title,
                    url,
                    created_at_unix: add_date,
                });
            }
        }
    }

    // Drain any unclosed `<DL>` levels cleanly.
    while stack.len() > 1 {
        let (title, _, children) = stack.pop().expect("len > 1");
        if let Some(parent) = stack.last_mut() {
            parent.2.push(ImportedBookmarkNode::Folder { title, children });
        }
    }

    let mut toolbar = Vec::new();
    let mut other = Vec::new();
    for node in stack.pop().map(|(_, _, c)| c).unwrap_or_default() {
        match node {
            ImportedBookmarkNode::Folder { title, children } if title.starts_with("__toolbar__:") => {
                toolbar.extend(children);
            }
            node => other.push(node),
        }
    }
    ImportedBookmarkTree {
        toolbar,
        menu: Vec::new(),
        other,
    }
}

/// Parses a Firefox JSON or `.jsonlz4` bookmark backup file.
pub fn parse_firefox_bookmarks_json(bytes: &[u8]) -> Result<ImportedBookmarkTree, String> {
    let raw = if bytes.starts_with(b"mozLz40\0") {
        decompress_mozlz4(bytes)?
    } else {
        bytes.to_vec()
    };
    let root: Value = serde_json::from_slice(&raw).map_err(|e| format!("parse bookmarks JSON: {e}"))?;
    let fallback = now_unix_secs();

    fn convert(node: &Value, depth: usize, fallback: u64) -> Vec<ImportedBookmarkNode> {
        if depth > MAX_TREE_DEPTH {
            return Vec::new();
        }
        let Some(children) = node.get("children").and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for child in children {
            let type_code = child.get("typeCode").and_then(Value::as_u64).unwrap_or(0);
            let title = child
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            match type_code {
                1 => {
                    if let Some(raw_url) = child.get("uri").and_then(Value::as_str)
                        && let Some(url) = normalize_importable_url(raw_url)
                    {
                        let created = child
                            .get("dateAdded")
                            .and_then(Value::as_i64)
                            .filter(|&us| us > 0)
                            .map(|us| (us / 1_000_000) as u64)
                            .unwrap_or(fallback);
                        out.push(ImportedBookmarkNode::Bookmark {
                            title,
                            url,
                            created_at_unix: created,
                        });
                    }
                }
                2 => {
                    out.push(ImportedBookmarkNode::Folder {
                        title,
                        children: convert(child, depth + 1, fallback),
                    });
                }
                _ => {}
            }
        }
        out
    }

    let mut tree = ImportedBookmarkTree::default();
    if let Some(children) = root.get("children").and_then(Value::as_array) {
        for child in children {
            let root_name = child.get("root").and_then(Value::as_str).unwrap_or_default();
            let nodes = convert(child, 0, fallback);
            match root_name {
                "toolbarFolder" => tree.toolbar.extend(nodes),
                "bookmarksMenuFolder" => tree.menu.extend(nodes),
                _ => tree.other.extend(nodes),
            }
        }
    }
    Ok(tree)
}
