// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The pinned helpers (`Base/res/helpers.toml`): versions, where each platform's file comes from, and its digest.

use serde::Deserialize;
use std::collections::BTreeMap;

/// The manifest shipped with Zendia.
pub const BUILT_IN: &str = include_str!("../../../Base/res/helpers.toml");

/// One platform's file of a helper.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Asset {
    pub file: String,
    pub sha256: String,
    /// The folder inside an archive that holds the programs.
    #[serde(default)]
    pub inner: Option<String>,
}

/// One helper.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct HelperSpec {
    pub version: String,
    /// The address, with `{version}` and `{asset}` filled in.
    pub url: String,
    /// A checksum file next to the assets, and its detached signature, checked with `key`.
    #[serde(default)]
    pub sums: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub key_fingerprint: Option<String>,
    pub executable: String,
    /// Other programs that come with it (ffprobe with ffmpeg).
    #[serde(default)]
    pub companions: Vec<String>,
    #[serde(default)]
    pub version_args: Vec<String>,
    pub assets: BTreeMap<String, Asset>,
}

impl HelperSpec {
    /// The address of `file` for this version.
    pub fn url_for(&self, file: &str) -> String {
        self.url.replace("{version}", &self.version).replace("{asset}", file)
    }

    /// This platform's asset.
    pub fn asset(&self) -> Option<&Asset> {
        self.assets.get(&platform_key()).or_else(|| {
            // macOS builds are universal or arm64-only; one key covers both.
            cfg!(target_os = "macos").then(|| self.assets.get("macos")).flatten()
        })
    }
}

/// All helpers.
pub type Manifest = BTreeMap<String, HelperSpec>;

/// Parses a manifest.
pub fn parse(text: &str) -> Result<Manifest, String> {
    toml::from_str(text).map_err(|e| format!("the helpers manifest is not valid: {e}"))
}

/// The manifest shipped with Zendia.
pub fn built_in() -> Manifest {
    parse(BUILT_IN).expect("the built-in helpers manifest parses")
}

/// This system's key in the manifest (`linux-x86_64`, `windows-x86_64`, `macos`, …).
pub fn platform_key() -> String {
    if cfg!(target_os = "macos") {
        return "macos".into();
    }
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    format!("{os}-{arch}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_manifest_pins_every_helper() {
        let m = built_in();
        for name in ["yt-dlp", "ffmpeg", "deno", "gallery-dl"] {
            let h = m.get(name).unwrap_or_else(|| panic!("{name} is missing"));
            assert!(!h.version.is_empty());
            for a in h.assets.values() {
                assert_eq!(a.sha256.len(), 64, "{name} {}", a.file);
                assert!(a.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            }
        }
        let y = &m["yt-dlp"];
        assert_eq!(
            y.url_for("yt-dlp_linux"),
            "https://github.com/yt-dlp/yt-dlp/releases/download/2026.11.23/yt-dlp_linux"
        );
        assert!(y.sums.is_some() && y.signature.is_some());
    }
}
