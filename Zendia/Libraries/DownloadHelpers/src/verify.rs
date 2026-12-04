// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Checking what was downloaded: SHA-256 digests, and the OpenPGP signature of a checksum file.

use pgp::composed::{Deserializable, DetachedSignature, SignedPublicKey};
use pgp::types::KeyDetails;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// The key yt-dlp signs its releases with.
pub const YT_DLP_KEY: &str = include_str!("../../../Base/res/keys/yt-dlp.asc");

/// The SHA-256 of a file, lowercase hex.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex::encode(h.finalize()))
}

/// Reads a `sha256sum`-style file: digest, spaces (and `*` for binary mode), file name.
pub fn parse_sums(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (digest, rest) = line.trim().split_once(char::is_whitespace)?;
            let name = rest.trim_start().trim_start_matches('*');
            (digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()) && !name.is_empty())
                .then(|| (name.to_string(), digest.to_ascii_lowercase()))
        })
        .collect()
}

/// Checks the detached `signature` of `data` with the armored public `key`, whose fingerprint must be
/// `fingerprint` (hex, spaces ignored).
pub fn verify_signature(data: &[u8], signature: &[u8], key: &str, fingerprint: &str) -> Result<(), String> {
    let (pk, _) = SignedPublicKey::from_string(key).map_err(|e| format!("the signing key cannot be read: {e}"))?;
    let want: String = fingerprint
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_ascii_lowercase();
    let have = hex::encode(pk.fingerprint().as_bytes());
    if have != want {
        return Err(format!("the signing key is {have}, not the expected {want}"));
    }
    let sig = DetachedSignature::from_bytes(signature)
        .or_else(|_| DetachedSignature::from_string(&String::from_utf8_lossy(signature)).map(|(s, _)| s))
        .map_err(|e| format!("the signature cannot be read: {e}"))?;
    sig.verify(&pk, data)
        .map_err(|_| "the signature does not match: the file was changed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_files_are_read() {
        let sums = parse_sums(
            "249ddb058234276bc449b9cd9492aad9f133bda5923c61a9e39983ae114ef17d  yt-dlp_linux\n\
             622ed48023cac1daa52a3bf3a6ac38f03514de214b5f0fa069389fd0f6d17e5c *yt-dlp.exe\nnot a line\n",
        );
        assert_eq!(sums.len(), 2);
        assert!(sums["yt-dlp.exe"].starts_with("622ed4"));
    }

    #[test]
    fn a_wrong_key_or_garbage_signature_is_refused() {
        assert!(
            verify_signature(
                b"x",
                b"not a signature",
                YT_DLP_KEY,
                "AC0C BBE6 848D 6A87 3464 AF4E 57CF 6593 3B5A 7581"
            )
            .is_err()
        );
        let err = verify_signature(b"x", b"", YT_DLP_KEY, "0000").unwrap_err();
        assert!(err.contains("not the expected"), "{err}");
    }
}
