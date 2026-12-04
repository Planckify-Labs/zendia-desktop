// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! yt-dlp 2026.11.23's real `SHA2-256SUMS` and its signature, checked with the bundled key; a changed byte fails.

use zendia_download_helpers::manifest::built_in;
use zendia_download_helpers::verify::{YT_DLP_KEY, parse_sums, verify_signature};

const SUMS: &[u8] = include_bytes!("data/yt-dlp-2026.11.23.SHA2-256SUMS");
const SIG: &[u8] = include_bytes!("data/yt-dlp-2026.11.23.SHA2-256SUMS.sig");

#[test]
fn the_real_release_checksums_verify_and_match_the_manifest() {
    let spec = &built_in()["yt-dlp"];
    let fp = spec.key_fingerprint.as_deref().unwrap();
    verify_signature(SUMS, SIG, YT_DLP_KEY, fp).unwrap();
    let sums = parse_sums(std::str::from_utf8(SUMS).unwrap());
    for asset in spec.assets.values() {
        assert_eq!(sums.get(&asset.file), Some(&asset.sha256), "{}", asset.file);
    }
    let mut changed = SUMS.to_vec();
    changed[0] ^= 1;
    assert!(verify_signature(&changed, SIG, YT_DLP_KEY, fp).is_err());
}
