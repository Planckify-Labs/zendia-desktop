/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Digital Rights Management (DRM) and Widevine CDM state, package verification/extraction, and profile persistence.
//!
//! Matches old Zendia's Firefox/Zen Widevine UX:
//! - Settings → General → Digital Rights Management (DRM) Content ("Play DRM-controlled content")
//! - Settings → Extensions → "Widevine Content Decryption Module provided by Google Inc."
//!   (version, last updated, Always Activate / Never Activate, automatic updates, Check for updates)
//! - Tab-level notification bars (Installing, Enable DRM, Crashed) — never showing the "Playing DRM content" doorhanger.

use crate::model::TabId;
use flate2::read::DeflateDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Google's Widevine CDM Chromium component app ID.
pub const WIDEVINE_APP_ID: &str = "oimompecagnajdejgnnjijobebaeigek";
/// Official Google Omaha v3 JSON component update endpoint.
pub const WIDEVINE_OMAHA_URL: &str = "https://update.googleapis.com/service/update2/json";
/// Environment variable overriding the Omaha endpoint (for offline/mock tests).
pub const WIDEVINE_UPDATE_URL_ENV: &str = "ZENDIA_WIDEVINE_UPDATE_URL";
/// Documentation link shown on the Enable DRM bar and Settings → General DRM section.
pub const WIDEVINE_LEARN_MORE_URL: &str = "https://support.mozilla.org/kb/enable-drm";
/// Automatic update check cadence (24 hours, matching Firefox's GMP update check).
pub const WIDEVINE_UPDATE_INTERVAL_SECS: u64 = 24 * 60 * 60;
/// Maximum archive size accepted when downloading a Widevine CDM package (64 MiB).
pub const WIDEVINE_MAX_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
/// Display name shown in Settings → Extensions and crash notifications.
pub const WIDEVINE_NAME: &str = "Widevine Content Decryption Module provided by Google Inc.";
/// Display description shown in Settings → Extensions.
pub const WIDEVINE_DESCRIPTION: &str =
    "This module enables playback of encrypted media in compliance with the Encrypted Media Extensions specification.";

/// Activation state for the Widevine CDM (mirrors Firefox's `about:addons` Plugins dropdown).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidevineActivation {
    #[default]
    AlwaysActivate,
    NeverActivate,
}

impl WidevineActivation {
    pub fn label(self) -> &'static str {
        match self {
            Self::AlwaysActivate => "Always Activate",
            Self::NeverActivate => "Never Activate",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::AlwaysActivate => "always_activate",
            Self::NeverActivate => "never_activate",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "always_activate" | "always" | "true" | "enabled" => Some(Self::AlwaysActivate),
            "never_activate" | "never" | "false" | "disabled" => Some(Self::NeverActivate),
            _ => None,
        }
    }
}

/// Lifecycle status of the Widevine CDM component download/installation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "snake_case")]
pub enum WidevineInstallStatus {
    #[default]
    NotInstalled,
    Checking,
    Downloading,
    Installed,
    Error(String),
}

impl WidevineInstallStatus {
    pub fn label(&self) -> &str {
        match self {
            Self::NotInstalled => "Not installed",
            Self::Checking => "Checking for updates…",
            Self::Downloading => "Installing…",
            Self::Installed => "Installed",
            Self::Error(_) => "Update failed",
        }
    }
}

/// Tab-level DRM notification bar variants (matching old Zendia's Firefox/Zen notification bars).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DrmBarKind {
    /// "Installing components needed to play the audio or video on this page"
    Installing,
    /// "To play video/audio on this page, you need to enable DRM" + Enable DRM + Learn more
    EnableDrm,
    /// "The Widevine Content Decryption Module provided by Google Inc. has crashed." + Reload
    Crashed { version: String },
}

/// Parsed capabilities of an installed Widevine CDM (shared with Hub/WebContent/about:support).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidevineCapabilities {
    pub version: String,
    pub codecs: Vec<String>,
    pub encryption_schemes: Vec<String>,
    pub persistent_license: bool,
}

impl Default for WidevineCapabilities {
    fn default() -> Self {
        Self {
            version: String::new(),
            codecs: vec![
                "vp8".to_string(),
                "vp09".to_string(),
                "avc1".to_string(),
                "av01".to_string(),
            ],
            encryption_schemes: vec!["cenc".to_string(), "cbcs".to_string()],
            persistent_license: false,
        }
    }
}

/// Current state of the Widevine CDM component.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WidevineState {
    /// Whether this build was compiled with the `widevine` Cargo feature.
    #[serde(default = "default_compiled_in")]
    pub compiled_in: bool,
    pub installed_version: Option<String>,
    pub cdm_path: Option<String>,
    pub capabilities: Option<WidevineCapabilities>,
    pub last_updated_epoch_secs: Option<u64>,
    pub last_checked_epoch_secs: Option<u64>,
    #[serde(default)]
    pub activation: WidevineActivation,
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default)]
    pub status: WidevineInstallStatus,
}

fn default_compiled_in() -> bool {
    cfg!(feature = "widevine")
}

fn default_true() -> bool {
    true
}

impl Default for WidevineState {
    fn default() -> Self {
        Self {
            compiled_in: default_compiled_in(),
            installed_version: None,
            cdm_path: None,
            capabilities: None,
            last_updated_epoch_secs: None,
            last_checked_epoch_secs: None,
            activation: WidevineActivation::AlwaysActivate,
            auto_update: true,
            status: WidevineInstallStatus::NotInstalled,
        }
    }
}

impl WidevineState {
    /// True when the CDM is compiled in, enabled for activation, installed, and has a valid library path.
    pub fn is_ready(&self) -> bool {
        self.compiled_in
            && self.activation == WidevineActivation::AlwaysActivate
            && matches!(self.status, WidevineInstallStatus::Installed)
            && self.cdm_path.as_deref().is_some_and(|p| !p.is_empty())
    }

    /// Capabilities serialized as JSON for Hub (`zendia_set_widevine_cdm`) and `about:support`.
    pub fn capabilities_json(&self) -> String {
        let caps = self.capabilities.clone().unwrap_or_else(|| WidevineCapabilities {
            version: self.installed_version.clone().unwrap_or_default(),
            ..WidevineCapabilities::default()
        });
        serde_json::to_string(&caps).unwrap_or_else(|_| "{}".to_string())
    }

    /// JSON answer for `widevine.access` when the CDM is ready and allowed.
    pub fn access_allowed_json(&self, is_private: bool) -> String {
        let caps = self.capabilities.clone().unwrap_or_else(|| WidevineCapabilities {
            version: self.installed_version.clone().unwrap_or_default(),
            ..WidevineCapabilities::default()
        });
        serde_json::json!({
            "allowed": true,
            "version": caps.version,
            "codecs": caps.codecs,
            "encryptionSchemes": caps.encryption_schemes,
            "persistentLicense": if is_private { false } else { caps.persistent_license },
            "isPrivate": is_private,
        })
        .to_string()
    }
}

/// Top-level DRM state stored on [`BrowserModel`](crate::model::BrowserModel).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrmState {
    pub widevine: WidevineState,
    #[serde(skip)]
    pub tab_bars: HashMap<TabId, DrmBarKind>,
}

impl DrmState {
    pub fn bar_for_tab(&self, tab_id: TabId) -> Option<&DrmBarKind> {
        self.tab_bars.get(&tab_id)
    }

    /// True if DRM is globally enabled and Widevine is not set to Never Activate.
    pub fn is_enabled_for_sites(&self, drm_enabled: bool) -> bool {
        self.widevine.compiled_in && drm_enabled && self.widevine.activation == WidevineActivation::AlwaysActivate
    }
}

/// Returns the JSON answer rejecting a `widevine.access` request with `message`.
pub fn access_denied_json(message: &str) -> String {
    serde_json::json!({
        "allowed": false,
        "message": message,
    })
    .to_string()
}

/// Returns the configured Omaha update URL (respecting `ZENDIA_WIDEVINE_UPDATE_URL`).
pub fn widevine_update_url() -> String {
    std::env::var(WIDEVINE_UPDATE_URL_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| WIDEVINE_OMAHA_URL.to_string())
}

/// Builds the Google Omaha v3 JSON update check body for the current OS and CPU architecture.
pub fn omaha_request_body(current_version: Option<&str>) -> String {
    let version = current_version.filter(|v| !v.is_empty()).unwrap_or("0.0.0.0");
    let (os_attr, platform_name) = if cfg!(target_os = "macos") {
        ("mac", "Mac OS X")
    } else if cfg!(target_os = "windows") {
        ("win", "Windows")
    } else {
        ("linux", "Linux")
    };
    let (arch_short, os_arch) = if cfg!(target_arch = "aarch64") {
        ("arm64", "arm64")
    } else {
        ("x64", "x86_64")
    };

    serde_json::json!({
        "request": {
            "@os": os_attr,
            "@updater": "chromium",
            "acceptformat": "crx3,puff",
            "app": [{
                "appid": WIDEVINE_APP_ID,
                "enabled": true,
                "updatecheck": {},
                "version": version,
            }],
            "arch": arch_short,
            "dedup": "cr",
            "os": {
                "arch": os_arch,
                "platform": platform_name,
            },
            "protocol": "3.1",
            "updaterversion": "135.0.0.0",
        }
    })
    .to_string()
}

/// Outcome of querying the Omaha update endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OmahaCheckResult {
    /// A package is available to download (version, candidate URLs, SHA-256 hex, optional byte size).
    UpdateAvailable(OmahaPackage),
    /// The server reported `"noupdate"` — already on the latest version.
    UpToDate,
}

/// Package metadata extracted from an Omaha v3 JSON response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OmahaPackage {
    pub version: String,
    pub urls: Vec<String>,
    pub sha256_hex: String,
    pub size: Option<u64>,
}

/// Parses a Google Omaha v3 JSON response (handling the leading `)]}'` XSSI prefix).
pub fn parse_omaha_response(raw: &[u8]) -> Result<OmahaCheckResult, String> {
    let text = std::str::from_utf8(raw).map_err(|e| format!("Omaha response is not UTF-8: {e}"))?;
    let trimmed = text.trim_start();
    let json_text = trimmed.strip_prefix(")]}'").map(str::trim_start).unwrap_or(trimmed);

    let root: serde_json::Value =
        serde_json::from_str(json_text).map_err(|e| format!("Invalid Omaha JSON response: {e}"))?;
    let app = root
        .get("response")
        .and_then(|r| r.get("app"))
        .and_then(|a| a.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| "Omaha response missing response.app[0]".to_string())?;
    let updatecheck = app
        .get("updatecheck")
        .ok_or_else(|| "Omaha response missing updatecheck".to_string())?;
    let status = updatecheck.get("status").and_then(|s| s.as_str()).unwrap_or("");
    if status == "noupdate" {
        return Ok(OmahaCheckResult::UpToDate);
    }
    if status != "ok" {
        return Err(format!("Omaha updatecheck returned status '{status}'"));
    }

    let manifest = updatecheck
        .get("manifest")
        .ok_or_else(|| "Omaha updatecheck missing manifest".to_string())?;
    let version = manifest
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Omaha manifest missing version".to_string())?
        .to_string();

    let pkg = manifest
        .get("packages")
        .and_then(|p| p.get("package"))
        .and_then(|p| p.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| "Omaha manifest missing package entry".to_string())?;
    let pkg_name = pkg
        .get("name")
        .and_then(|n| n.as_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| "Omaha package missing name".to_string())?;
    let sha256_hex = pkg
        .get("hash_sha256")
        .and_then(|h| h.as_str())
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "Omaha package missing hash_sha256".to_string())?
        .to_ascii_lowercase();
    let size = pkg.get("size").and_then(|s| s.as_u64());

    let url_entries = updatecheck
        .get("urls")
        .and_then(|u| u.get("url"))
        .and_then(|u| u.as_array())
        .ok_or_else(|| "Omaha updatecheck missing urls".to_string())?;

    let mut https_urls = Vec::new();
    let mut other_urls = Vec::new();
    for entry in url_entries {
        let Some(codebase) = entry.get("codebase").and_then(|c| c.as_str()) else {
            continue;
        };
        let full = if codebase.ends_with('/') {
            format!("{codebase}{pkg_name}")
        } else {
            format!("{codebase}/{pkg_name}")
        };
        if full.starts_with("https://") {
            https_urls.push(full);
        } else if full.starts_with("http://") {
            other_urls.push(full);
        }
    }
    let mut urls = https_urls;
    urls.extend(other_urls);
    if urls.is_empty() {
        return Err("Omaha response contained no usable download URLs".to_string());
    }

    Ok(OmahaCheckResult::UpdateAvailable(OmahaPackage {
        version,
        urls,
        sha256_hex,
        size,
    }))
}

/// Computes lowercase hex SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

/// Verifies `bytes` against an expected lowercase/uppercase hex SHA-256 string.
pub fn verify_sha256_hex(bytes: &[u8], expected_hex: &str) -> Result<(), String> {
    let actual = sha256_hex(bytes);
    let expected = expected_hex.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(format!("SHA-256 mismatch: expected {expected}, got {actual}"));
    }
    Ok(())
}

/// Strips a CRX3 header (`Cr24` magic, version 3, header length) and returns the inner ZIP slice.
/// Plain ZIP payloads (`PK\x03\x04`) are returned unchanged.
pub fn strip_crx3_header(archive: &[u8]) -> Result<&[u8], String> {
    if archive.starts_with(b"PK\x03\x04") {
        return Ok(archive);
    }
    if archive.len() < 12 || &archive[..4] != b"Cr24" {
        return Err("Archive is neither a CRX3 nor a ZIP file".to_string());
    }
    let version = u32::from_le_bytes([archive[4], archive[5], archive[6], archive[7]]);
    if version != 3 {
        return Err(format!("Unsupported CRX version {version}"));
    }
    let header_len = u32::from_le_bytes([archive[8], archive[9], archive[10], archive[11]]) as usize;
    let zip_offset = 12usize
        .checked_add(header_len)
        .ok_or_else(|| "CRX3 header size overflow".to_string())?;
    if zip_offset >= archive.len() {
        return Err("CRX3 header exceeds archive size".to_string());
    }
    let zip_slice = &archive[zip_offset..];
    if !zip_slice.starts_with(b"PK\x03\x04") {
        return Err("CRX3 payload does not start with a ZIP header".to_string());
    }
    Ok(zip_slice)
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| "Unexpected EOF reading ZIP u16".to_string())?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| "Unexpected EOF reading ZIP u32".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn sanitize_zip_rel_path(raw: &str) -> Result<Option<PathBuf>, String> {
    if raw.chars().any(char::is_control) {
        return Err("ZIP entry name contains control character".to_string());
    }
    if raw.contains(':') {
        return Err(format!("Unsafe ZIP path '{raw}'"));
    }
    let normalized = raw.replace('\\', "/");
    if normalized.ends_with('/') {
        return Ok(None);
    }
    let mut out = PathBuf::new();
    for component in Path::new(&normalized).components() {
        match component {
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s.ends_with('.') || s.ends_with(' ') {
                    return Err(format!("Unsafe ZIP path '{raw}'"));
                }
                out.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("Unsafe ZIP path '{raw}'"));
            }
        }
    }
    if out.as_os_str().is_empty() {
        return Ok(None);
    }
    Ok(Some(out))
}

/// Extracts a standard ZIP archive (stored or deflate) into `dest_dir`, rejecting unsafe paths and decompression bombs.
pub fn extract_zip_to_dir(zip: &[u8], dest_dir: &Path) -> Result<Vec<PathBuf>, String> {
    extract_zip_to_dir_with_limits(
        zip,
        dest_dir,
        WIDEVINE_MAX_ARCHIVE_BYTES * 2,
        WIDEVINE_MAX_ARCHIVE_BYTES * 3,
    )
}

fn extract_zip_to_dir_with_limits(
    zip: &[u8],
    dest_dir: &Path,
    max_entry_uncomp_bytes: usize,
    max_total_uncomp_bytes: usize,
) -> Result<Vec<PathBuf>, String> {
    if zip.len() < 22 {
        return Err("ZIP archive is too small".to_string());
    }
    // Find End of Central Directory (EOCD) record (signature 0x06054b50) within last 65 KiB + 22 bytes.
    let search_start = zip.len().saturating_sub(65557);
    let eocd_pos = (search_start..=zip.len() - 22)
        .rev()
        .find(|&pos| &zip[pos..pos + 4] == b"PK\x05\x06")
        .ok_or_else(|| "ZIP missing End of Central Directory record".to_string())?;

    let entry_count = read_u16_le(zip, eocd_pos + 10)? as usize;
    let cd_size = read_u32_le(zip, eocd_pos + 12)? as usize;
    let cd_offset = read_u32_le(zip, eocd_pos + 16)? as usize;
    let cd_end = cd_offset
        .checked_add(cd_size)
        .ok_or_else(|| "ZIP central directory overflow".to_string())?;
    if cd_end > zip.len() {
        return Err("ZIP central directory out of bounds".to_string());
    }

    std::fs::create_dir_all(dest_dir).map_err(|e| format!("create_dir_all {}: {e}", dest_dir.display()))?;

    let mut extracted = Vec::new();
    let mut total_extracted_bytes = 0usize;
    let mut cursor = cd_offset;
    for _ in 0..entry_count {
        if cursor + 46 > cd_end || &zip[cursor..cursor + 4] != b"PK\x01\x02" {
            return Err("Invalid ZIP central directory header".to_string());
        }
        let method = read_u16_le(zip, cursor + 10)?;
        let comp_size = read_u32_le(zip, cursor + 20)? as usize;
        let uncomp_size = read_u32_le(zip, cursor + 24)? as usize;
        let name_len = read_u16_le(zip, cursor + 28)? as usize;
        let extra_len = read_u16_le(zip, cursor + 30)? as usize;
        let comment_len = read_u16_le(zip, cursor + 32)? as usize;
        let local_header_offset = read_u32_le(zip, cursor + 42)? as usize;

        let name_start = cursor + 46;
        let name_end = name_start
            .checked_add(name_len)
            .ok_or_else(|| "ZIP entry name overflow".to_string())?;
        if name_end > cd_end {
            return Err("ZIP entry name out of bounds".to_string());
        }
        let name = std::str::from_utf8(&zip[name_start..name_end])
            .map_err(|e| format!("Invalid UTF-8 ZIP entry name: {e}"))?;
        cursor = name_end
            .checked_add(extra_len)
            .and_then(|n| n.checked_add(comment_len))
            .ok_or_else(|| "ZIP central directory cursor overflow".to_string())?;

        let Some(rel_path) = sanitize_zip_rel_path(name)? else {
            continue;
        };

        if local_header_offset + 30 > zip.len() || &zip[local_header_offset..local_header_offset + 4] != b"PK\x03\x04" {
            return Err(format!("Invalid ZIP local file header for '{name}'"));
        }
        let local_name_len = read_u16_le(zip, local_header_offset + 26)? as usize;
        let local_extra_len = read_u16_le(zip, local_header_offset + 28)? as usize;
        let data_start = local_header_offset
            .checked_add(30)
            .and_then(|n| n.checked_add(local_name_len))
            .and_then(|n| n.checked_add(local_extra_len))
            .ok_or_else(|| "ZIP local header overflow".to_string())?;
        let data_end = data_start
            .checked_add(comp_size)
            .ok_or_else(|| "ZIP entry size overflow".to_string())?;
        if data_end > zip.len() {
            return Err(format!("ZIP entry data out of bounds for '{name}'"));
        }
        if uncomp_size > max_entry_uncomp_bytes {
            return Err(format!("ZIP entry '{name}' exceeds maximum allowed size"));
        }
        let remaining_budget = max_total_uncomp_bytes.saturating_sub(total_extracted_bytes);
        let entry_cap = max_entry_uncomp_bytes.min(remaining_budget);

        let compressed = &zip[data_start..data_end];
        let payload = match method {
            0 => {
                if compressed.len() > entry_cap {
                    return Err(format!("ZIP entry '{name}' exceeds maximum allowed uncompressed size"));
                }
                compressed.to_vec()
            }
            8 => {
                let mut bounded = DeflateDecoder::new(compressed).take((entry_cap as u64).saturating_add(1));
                let mut out = Vec::with_capacity(uncomp_size.min(entry_cap).min(8 * 1024 * 1024));
                bounded
                    .read_to_end(&mut out)
                    .map_err(|e| format!("Deflate decode failed for '{name}': {e}"))?;
                if out.len() > entry_cap {
                    return Err(format!(
                        "ZIP entry '{name}' actual uncompressed size exceeds safety limit"
                    ));
                }
                out
            }
            other => return Err(format!("Unsupported ZIP compression method {other} for '{name}'")),
        };
        total_extracted_bytes = total_extracted_bytes
            .checked_add(payload.len())
            .filter(|&t| t <= max_total_uncomp_bytes)
            .ok_or_else(|| "ZIP archive exceeds total uncompressed size limit".to_string())?;

        let out_path = dest_dir.join(&rel_path);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create_dir_all {}: {e}", parent.display()))?;
        }
        std::fs::write(&out_path, &payload).map_err(|e| format!("write {}: {e}", out_path.display()))?;

        #[cfg(unix)]
        if matches!(out_path.extension().and_then(|e| e.to_str()), Some("so" | "dylib")) {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(0o755));
        }

        extracted.push(out_path);
    }

    Ok(extracted)
}

/// Parses Widevine's `manifest.json` into [`WidevineCapabilities`].
pub fn parse_widevine_manifest(manifest_bytes: &[u8], fallback_version: &str) -> Result<WidevineCapabilities, String> {
    let val: serde_json::Value =
        serde_json::from_slice(manifest_bytes).map_err(|e| format!("Invalid Widevine manifest.json: {e}"))?;
    let version = val
        .get("version")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
        .unwrap_or(fallback_version)
        .to_string();

    let codecs = val
        .get("x-cdm-codecs")
        .and_then(|v| v.as_str())
        .map(|raw| {
            raw.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| WidevineCapabilities::default().codecs);

    let encryption_schemes = val
        .get("x-cdm-supported-encryption-schemes")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| WidevineCapabilities::default().encryption_schemes);

    let persistent_license = val
        .get("x-cdm-persistent-license-support")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    Ok(WidevineCapabilities {
        version,
        codecs,
        encryption_schemes,
        persistent_license,
    })
}

/// Platform library filename for the Widevine CDM binary.
pub fn platform_cdm_library_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "widevinecdm.dll"
    } else if cfg!(target_os = "macos") {
        "libwidevinecdm.dylib"
    } else {
        "libwidevinecdm.so"
    }
}

/// Locates the platform Widevine CDM library (`widevinecdm.dll` on Windows, `libwidevinecdm.dylib` on macOS,
/// `libwidevinecdm.so` on Linux) inside an unpacked Widevine version directory for an explicit `(target_os, target_arch)`.
pub fn find_cdm_library_for_platform(version_dir: &Path, target_os: &str, target_arch: &str) -> Option<PathBuf> {
    let candidates: &[&str] = match (target_os, target_arch) {
        ("windows", "aarch64") => &["_platform_specific/win_arm64/widevinecdm.dll", "widevinecdm.dll"],
        ("windows", "x86") => &["_platform_specific/win_x86/widevinecdm.dll", "widevinecdm.dll"],
        ("windows", _) => &["_platform_specific/win_x64/widevinecdm.dll", "widevinecdm.dll"],
        ("macos", "aarch64") => &[
            "_platform_specific/mac_arm64/libwidevinecdm.dylib",
            "libwidevinecdm.dylib",
        ],
        ("macos", _) => &[
            "_platform_specific/mac_x64/libwidevinecdm.dylib",
            "libwidevinecdm.dylib",
        ],
        (_, "aarch64") => &["_platform_specific/linux_arm64/libwidevinecdm.so", "libwidevinecdm.so"],
        _ => &["_platform_specific/linux_x64/libwidevinecdm.so", "libwidevinecdm.so"],
    };

    for rel in candidates {
        let candidate = version_dir.join(rel);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Locates `libwidevinecdm.so` (or platform equivalent) inside an unpacked Widevine version directory.
pub fn find_cdm_library(version_dir: &Path) -> Option<PathBuf> {
    find_cdm_library_for_platform(version_dir, std::env::consts::OS, std::env::consts::ARCH)
}

/// Result of verifying and unpacking a downloaded Widevine CDM archive into the profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledWidevine {
    pub version: String,
    pub cdm_path: PathBuf,
    pub capabilities: WidevineCapabilities,
}

/// Verifies (optional SHA-256), unpacks a CRX3/ZIP archive into `<profile_dir>/widevine/<version>/`,
/// validates `libwidevinecdm.so` and `manifest.json`, and removes stale older versions.
pub fn install_cdm_archive(
    profile_dir: &Path,
    version: &str,
    archive_bytes: &[u8],
    expected_sha256_hex: Option<&str>,
) -> Result<InstalledWidevine, String> {
    install_cdm_archive_into_root(
        &widevine_root_dir(profile_dir),
        version,
        archive_bytes,
        expected_sha256_hex,
    )
}

/// Verifies (optional SHA-256), unpacks a CRX3/ZIP archive into `<root_dir>/<version>/`,
/// validates `libwidevinecdm.so` and `manifest.json`, and removes stale older versions.
pub fn install_cdm_archive_into_root(
    root_dir: &Path,
    version: &str,
    archive_bytes: &[u8],
    expected_sha256_hex: Option<&str>,
) -> Result<InstalledWidevine, String> {
    if let Some(expected) = expected_sha256_hex {
        verify_sha256_hex(archive_bytes, expected)?;
    }

    let safe_version: String = version
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if safe_version.is_empty() {
        return Err(format!("Invalid Widevine version string '{version}'"));
    }

    let zip_bytes = strip_crx3_header(archive_bytes)?;
    std::fs::create_dir_all(root_dir).map_err(|e| format!("create_dir_all {}: {e}", root_dir.display()))?;

    let staging_dir = root_dir.join(format!("{safe_version}.staging-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging_dir);

    let extract_result = extract_zip_to_dir(zip_bytes, &staging_dir);
    if let Err(err) = extract_result {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Err(err);
    }

    let cdm_in_staging = match find_cdm_library(&staging_dir) {
        Some(path) => path,
        None => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(format!(
                "Unpacked Widevine package did not contain {}",
                platform_cdm_library_name()
            ));
        }
    };

    let manifest_path = staging_dir.join("manifest.json");
    let capabilities = if manifest_path.is_file() {
        let bytes = std::fs::read(&manifest_path).map_err(|e| format!("read {}: {e}", manifest_path.display()))?;
        parse_widevine_manifest(&bytes, &safe_version)?
    } else {
        WidevineCapabilities {
            version: safe_version.clone(),
            ..WidevineCapabilities::default()
        }
    };

    let final_dir = root_dir.join(&safe_version);
    if final_dir.exists() {
        let _ = std::fs::remove_dir_all(&final_dir);
    }
    std::fs::rename(&staging_dir, &final_dir).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging_dir);
        format!("rename {} -> {}: {e}", staging_dir.display(), final_dir.display())
    })?;

    // Compute final cdm_path relative to final_dir.
    let rel_cdm = cdm_in_staging
        .strip_prefix(&staging_dir)
        .unwrap_or_else(|_| Path::new(platform_cdm_library_name()));
    let final_cdm_path = final_dir.join(rel_cdm);

    // Best-effort cleanup of older unpacked version directories.
    if let Ok(entries) = std::fs::read_dir(root_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path != final_dir {
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }

    Ok(InstalledWidevine {
        version: capabilities.version.clone(),
        cdm_path: final_cdm_path,
        capabilities,
    })
}

/// Shared per-user directory (`$XDG_DATA_HOME/zendia/widevine`) storing the downloaded read-only CDM binary so new
/// profiles reuse it without re-downloading. Per-origin CDM license/storage data remains isolated per profile.
pub fn shared_widevine_root_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("ZENDIA_WIDEVINE_CACHE_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        })
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(std::env::temp_dir);
    data_home.join("zendia").join("widevine")
}

fn version_sort_key(version: &str) -> Vec<u64> {
    version
        .split('.')
        .map(|part| part.parse::<u64>().unwrap_or(0))
        .collect()
}

/// Scans `root_dir` for the newest valid installed Widevine CDM version directory (e.g. `<root>/<version>/`).
pub fn find_installed_cdm_in_root(root_dir: &Path) -> Option<(InstalledWidevine, Option<u64>)> {
    let entries = std::fs::read_dir(root_dir).ok()?;
    let mut candidates: Vec<(Vec<u64>, String, PathBuf, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.contains(".staging-") {
            continue;
        }
        if let Some(cdm_path) = find_cdm_library(&dir) {
            candidates.push((version_sort_key(name), name.to_string(), dir, cdm_path));
        }
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let (_, dir_name, dir, cdm_path) = candidates.into_iter().next()?;
    let manifest_path = dir.join("manifest.json");
    let capabilities = if manifest_path.is_file() {
        std::fs::read(&manifest_path)
            .ok()
            .and_then(|bytes| parse_widevine_manifest(&bytes, &dir_name).ok())
            .unwrap_or_else(|| WidevineCapabilities {
                version: dir_name.clone(),
                ..WidevineCapabilities::default()
            })
    } else {
        WidevineCapabilities {
            version: dir_name.clone(),
            ..WidevineCapabilities::default()
        }
    };
    let mtime_secs = std::fs::metadata(&cdm_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs());
    Some((
        InstalledWidevine {
            version: capabilities.version.clone(),
            cdm_path,
            capabilities,
        },
        mtime_secs,
    ))
}

/// Directory `<profile_dir>/widevine` where CDM versions and metadata are stored.
pub fn widevine_root_dir(profile_dir: &Path) -> PathBuf {
    profile_dir.join("widevine")
}

/// Metadata file `<profile_dir>/widevine/widevine.json`.
pub fn widevine_metadata_path(profile_dir: &Path) -> PathBuf {
    widevine_root_dir(profile_dir).join("widevine.json")
}

/// Loads persisted Widevine metadata from `<profile_dir>/widevine/widevine.json`,
/// validating that any recorded CDM binary still exists on disk.
pub fn load_widevine_state(profile_dir: &Path) -> WidevineState {
    let path = widevine_metadata_path(profile_dir);
    let mut state: WidevineState = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();

    state.compiled_in = cfg!(feature = "widevine");

    let cdm_exists = state.cdm_path.as_deref().map(Path::new).is_some_and(Path::is_file);
    if cdm_exists {
        state.status = WidevineInstallStatus::Installed;
    } else {
        state.cdm_path = None;
        state.installed_version = None;
        state.capabilities = None;
        state.status = WidevineInstallStatus::NotInstalled;
    }
    state
}

/// Saves Widevine metadata to `<profile_dir>/widevine/widevine.json`.
pub fn save_widevine_state(profile_dir: &Path, state: &WidevineState) -> Result<(), String> {
    let root = widevine_root_dir(profile_dir);
    std::fs::create_dir_all(&root).map_err(|e| format!("create_dir_all {}: {e}", root.display()))?;
    let path = widevine_metadata_path(profile_dir);
    let tmp = root.join("widevine.json.tmp");
    let json = serde_json::to_vec_pretty(state).map_err(|e| format!("serialize widevine.json: {e}"))?;
    std::fs::write(&tmp, &json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(())
}

/// Returns current UNIX epoch seconds.
pub fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Whether a periodic 24-hour Widevine update check is due.
pub fn needs_auto_update_check(state: &WidevineState, now_secs: u64) -> bool {
    if !state.compiled_in || !state.auto_update || state.activation != WidevineActivation::AlwaysActivate {
        return false;
    }
    match state.last_checked_epoch_secs {
        None => true,
        Some(prev) => now_secs.saturating_sub(prev) >= WIDEVINE_UPDATE_INTERVAL_SECS,
    }
}

/// Human-readable "Last Updated" date for Settings → Extensions (e.g. "December 14, 2026" or "Not yet installed").
pub fn format_last_updated(epoch_secs: Option<u64>) -> String {
    let Some(secs) = epoch_secs else {
        return "Not yet installed".to_string();
    };
    let Ok(ts) = jiff::Timestamp::from_second(secs as i64) else {
        return "Unknown".to_string();
    };
    let zoned = ts.to_zoned(jiff::tz::TimeZone::system());
    zoned.strftime("%B %-d, %Y").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    /// Builds a minimal valid ZIP archive containing `(path, bytes, deflate)` entries for testing.
    fn build_test_zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central_dir = Vec::new();

        for &(name, data, use_deflate) in entries {
            let local_offset = out.len() as u32;
            let (method, payload): (u16, Vec<u8>) = if use_deflate {
                let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
                enc.write_all(data).unwrap();
                (8, enc.finish().unwrap())
            } else {
                (0, data.to_vec())
            };

            let name_bytes = name.as_bytes();
            let comp_len = payload.len() as u32;
            let uncomp_len = data.len() as u32;

            // Local file header
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc32 (unchecked by reader)
            out.extend_from_slice(&comp_len.to_le_bytes());
            out.extend_from_slice(&uncomp_len.to_le_bytes());
            out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name_bytes);
            out.extend_from_slice(&payload);

            // Central directory header
            central_dir.extend_from_slice(b"PK\x01\x02");
            central_dir.extend_from_slice(&20u16.to_le_bytes());
            central_dir.extend_from_slice(&20u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&method.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes());
            central_dir.extend_from_slice(&0u32.to_le_bytes());
            central_dir.extend_from_slice(&comp_len.to_le_bytes());
            central_dir.extend_from_slice(&uncomp_len.to_le_bytes());
            central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central_dir.extend_from_slice(&0u16.to_le_bytes()); // extra
            central_dir.extend_from_slice(&0u16.to_le_bytes()); // comment
            central_dir.extend_from_slice(&0u16.to_le_bytes()); // disk
            central_dir.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central_dir.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central_dir.extend_from_slice(&local_offset.to_le_bytes());
            central_dir.extend_from_slice(name_bytes);
        }

        let cd_offset = out.len() as u32;
        let cd_size = central_dir.len() as u32;
        out.extend_from_slice(&central_dir);

        // End of central directory
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn wrap_crx3(zip: &[u8]) -> Vec<u8> {
        let fake_header = b"synthetic-crx3-header-bytes";
        let mut crx = Vec::new();
        crx.extend_from_slice(b"Cr24");
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&(fake_header.len() as u32).to_le_bytes());
        crx.extend_from_slice(fake_header);
        crx.extend_from_slice(zip);
        crx
    }

    #[test]
    fn parses_omaha_response_with_xssi_prefix() {
        let body = br#")]}'
{"response":{"app":[{"appid":"oimompecagnajdejgnnjijobebaeigek","updatecheck":{"status":"ok","urls":{"url":[{"codebase":"http://edgedl.me.gvt1.com/widevine/"},{"codebase":"https://edgedl.me.gvt1.com/widevine/"}]},"manifest":{"version":"4.10.3112.0","packages":{"package":[{"name":"widevine.crx3","hash_sha256":"ABCDEF012345","size":12345}]}}}}]}}"#;
        let parsed = parse_omaha_response(body).expect("omaha parses");
        let OmahaCheckResult::UpdateAvailable(pkg) = parsed else {
            panic!("expected update");
        };
        assert_eq!(pkg.version, "4.10.3112.0");
        assert_eq!(pkg.sha256_hex, "abcdef012345");
        assert_eq!(pkg.size, Some(12345));
        // HTTPS URL must be prioritized before HTTP.
        assert_eq!(pkg.urls[0], "https://edgedl.me.gvt1.com/widevine/widevine.crx3");
        assert_eq!(pkg.urls[1], "http://edgedl.me.gvt1.com/widevine/widevine.crx3");
    }

    #[test]
    fn parses_omaha_noupdate() {
        let body = br#")]}'
{"response":{"app":[{"updatecheck":{"status":"noupdate"}}]}}"#;
        assert_eq!(parse_omaha_response(body).unwrap(), OmahaCheckResult::UpToDate);
    }

    /// Where a package has the module of this system.
    fn module_path() -> &'static str {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("windows", "aarch64") => "_platform_specific/win_arm64/widevinecdm.dll",
            ("windows", "x86") => "_platform_specific/win_x86/widevinecdm.dll",
            ("windows", _) => "_platform_specific/win_x64/widevinecdm.dll",
            ("macos", "aarch64") => "_platform_specific/mac_arm64/libwidevinecdm.dylib",
            ("macos", _) => "_platform_specific/mac_x64/libwidevinecdm.dylib",
            (_, "aarch64") => "_platform_specific/linux_arm64/libwidevinecdm.so",
            _ => "_platform_specific/linux_x64/libwidevinecdm.so",
        }
    }

    #[test]
    fn installs_crx3_verifies_sha256_and_persists_metadata() {
        let manifest = br#"{
            "version": "4.10.3112.0",
            "x-cdm-codecs": "vp8,vp09,avc1,av01",
            "x-cdm-supported-encryption-schemes": ["cenc", "cbcs"],
            "x-cdm-persistent-license-support": false
        }"#;
        let zip = build_test_zip(&[
            ("manifest.json", manifest, true),
            (module_path(), b"\x7fELF-fake-cdm", true),
        ]);
        let crx = wrap_crx3(&zip);
        let expected_hash = sha256_hex(&crx);

        let tmp = std::env::temp_dir().join(format!("zendia-drm-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        // Wrong hash must fail.
        assert!(install_cdm_archive(&tmp, "4.10.3112.0", &crx, Some("0000")).is_err());

        // Right hash installs cleanly.
        let installed =
            install_cdm_archive(&tmp, "4.10.3112.0", &crx, Some(&expected_hash)).expect("crx3 install succeeds");
        assert_eq!(installed.version, "4.10.3112.0");
        assert!(installed.cdm_path.is_file());
        assert_eq!(installed.capabilities.codecs, vec!["vp8", "vp09", "avc1", "av01"]);
        assert_eq!(installed.capabilities.encryption_schemes, vec!["cenc", "cbcs"]);
        assert!(!installed.capabilities.persistent_license);

        // Persisting and reloading metadata keeps the installed path.
        let state = WidevineState {
            installed_version: Some(installed.version.clone()),
            cdm_path: Some(installed.cdm_path.to_string_lossy().into_owned()),
            capabilities: Some(installed.capabilities.clone()),
            last_updated_epoch_secs: Some(1_700_000_000),
            last_checked_epoch_secs: Some(1_700_000_000),
            status: WidevineInstallStatus::Installed,
            ..WidevineState::default()
        };
        save_widevine_state(&tmp, &state).expect("save metadata");
        let reloaded = load_widevine_state(&tmp);
        assert_eq!(reloaded.installed_version.as_deref(), Some("4.10.3112.0"));
        assert_eq!(reloaded.status, WidevineInstallStatus::Installed);

        // Deleting the binary causes load_widevine_state to fall back to NotInstalled.
        std::fs::remove_file(&installed.cdm_path).unwrap();
        let after_delete = load_widevine_state(&tmp);
        assert_eq!(after_delete.status, WidevineInstallStatus::NotInstalled);
        assert!(after_delete.cdm_path.is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_zip_path_traversal() {
        let bad_zip = build_test_zip(&[("../escape.txt", b"evil", false)]);
        let tmp = std::env::temp_dir().join(format!("zendia-drm-trav-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(extract_zip_to_dir(&bad_zip, &tmp).is_err());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn auto_update_cadence_checks_24h_boundary() {
        let mut state = WidevineState {
            compiled_in: true,
            auto_update: true,
            activation: WidevineActivation::AlwaysActivate,
            last_checked_epoch_secs: Some(1000),
            ..WidevineState::default()
        };
        assert!(!needs_auto_update_check(
            &state,
            1000 + WIDEVINE_UPDATE_INTERVAL_SECS - 1
        ));
        assert!(needs_auto_update_check(&state, 1000 + WIDEVINE_UPDATE_INTERVAL_SECS));

        state.auto_update = false;
        assert!(!needs_auto_update_check(
            &state,
            1000 + WIDEVINE_UPDATE_INTERVAL_SECS * 10
        ));
    }

    #[test]
    fn finds_newest_shared_cdm_version_across_profiles() {
        let tmp = std::env::temp_dir().join(format!("zendia-drm-shared-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let manifest_old =
            br#"{"version":"4.10.2800.0","x-cdm-codecs":"avc1","x-cdm-supported-encryption-schemes":["cenc"]}"#;
        let manifest_new = br#"{"version":"4.10.3112.0","x-cdm-codecs":"vp8,vp09,avc1,av01","x-cdm-supported-encryption-schemes":["cenc","cbcs"]}"#;
        let zip_old = build_test_zip(&[("manifest.json", manifest_old, false), (module_path(), b"old", false)]);
        let zip_new = build_test_zip(&[("manifest.json", manifest_new, false), (module_path(), b"new", false)]);
        extract_zip_to_dir(&zip_old, &tmp.join("4.10.2800.0")).unwrap();
        extract_zip_to_dir(&zip_new, &tmp.join("4.10.3112.0")).unwrap();
        let (found, _) = find_installed_cdm_in_root(&tmp).expect("shared cdm found");
        assert_eq!(found.version, "4.10.3112.0");
        assert!(found.cdm_path.is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn locates_windows_widevine_cdm_dll_in_crx3_layout() {
        let tmp = std::env::temp_dir().join(format!("zendia-drm-win-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let manifest = br#"{"version":"4.10.3112.0","x-cdm-codecs":"vp8,vp09,avc1,av01","x-cdm-supported-encryption-schemes":["cenc","cbcs"]}"#;
        let zip_x64 = build_test_zip(&[
            ("manifest.json", manifest, false),
            (
                "_platform_specific/win_x64/widevinecdm.dll",
                b"MZ-fake-win64-cdm",
                false,
            ),
        ]);
        let dir_x64 = tmp.join("x64");
        extract_zip_to_dir(&zip_x64, &dir_x64).unwrap();
        let found_x64 = find_cdm_library_for_platform(&dir_x64, "windows", "x86_64").expect("win_x64 dll found");
        assert!(found_x64.ends_with(Path::new("_platform_specific/win_x64/widevinecdm.dll")));

        let zip_arm64 = build_test_zip(&[
            ("manifest.json", manifest, false),
            (
                "_platform_specific/win_arm64/widevinecdm.dll",
                b"MZ-fake-winarm64-cdm",
                false,
            ),
        ]);
        let dir_arm64 = tmp.join("arm64");
        extract_zip_to_dir(&zip_arm64, &dir_arm64).unwrap();
        let found_arm64 = find_cdm_library_for_platform(&dir_arm64, "windows", "aarch64").expect("win_arm64 dll found");
        assert!(found_arm64.ends_with(Path::new("_platform_specific/win_arm64/widevinecdm.dll")));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn zip_extractor_stops_spoofed_uncomp_size_deflate_bomb_and_ads_paths() {
        let tmp = std::env::temp_dir().join(format!("zendia-drm-bomb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);

        // Build a deflate-compressed ZIP entry of 4096 bytes, then spoof its central-directory uncomp_size to 16.
        let big = vec![b'A'; 4096];
        let mut zip = build_test_zip(&[("manifest.json", &big, true)]);
        // Locate central directory header PK\x01\x02 and overwrite uncomp_size at +24 with 16u32.
        let cd_pos = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        zip[cd_pos + 24..cd_pos + 28].copy_from_slice(&16u32.to_le_bytes());

        let err = extract_zip_to_dir_with_limits(&zip, &tmp, 512, 1024).unwrap_err();
        assert!(err.contains("exceeds"), "expected decompression cap error, got: {err}");

        assert!(sanitize_zip_rel_path("widevinecdm.dll:Zone.Identifier").is_err());
        assert!(sanitize_zip_rel_path("bad\x07ctrl.dll").is_err());
        assert!(sanitize_zip_rel_path("trailing.").is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
