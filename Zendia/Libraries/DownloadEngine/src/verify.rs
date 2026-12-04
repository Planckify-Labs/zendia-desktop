// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Checksum computation and verification (`MD5`, `SHA-1`, `SHA-256`, `SHA-512`, `CRC32`), plus opportunistic
//! `Content-MD5` and RFC 3230 / RFC 9530 `Digest` / `Repr-Digest` header extraction.

use crate::error::EngineError;
use base64::Engine as _;
use md5::Md5;
use sha1::Sha1;
use sha2::{Digest as Sha2DigestTrait, Sha256, Sha512};
use std::path::Path;
use tokio::io::AsyncReadExt;
use zendia_download_protocol::{ChecksumAlgorithm, DownloadErrorKind, ExpectedChecksum};

/// Incremental streaming hasher used during single-connection sequential downloads or full-file verification.
pub enum StreamingHasher {
    Md5(Md5),
    Sha1(Sha1),
    Sha256(Sha256),
    Sha512(Sha512),
    Crc32(crc32fast::Hasher),
}

impl StreamingHasher {
    pub fn new(algorithm: ChecksumAlgorithm) -> Self {
        match algorithm {
            ChecksumAlgorithm::Md5 => Self::Md5(Md5::new()),
            ChecksumAlgorithm::Sha1 => Self::Sha1(Sha1::new()),
            ChecksumAlgorithm::Sha256 => Self::Sha256(Sha256::new()),
            ChecksumAlgorithm::Sha512 => Self::Sha512(Sha512::new()),
            ChecksumAlgorithm::Crc32 => Self::Crc32(crc32fast::Hasher::new()),
        }
    }

    pub fn algorithm(&self) -> ChecksumAlgorithm {
        match self {
            Self::Md5(_) => ChecksumAlgorithm::Md5,
            Self::Sha1(_) => ChecksumAlgorithm::Sha1,
            Self::Sha256(_) => ChecksumAlgorithm::Sha256,
            Self::Sha512(_) => ChecksumAlgorithm::Sha512,
            Self::Crc32(_) => ChecksumAlgorithm::Crc32,
        }
    }

    pub fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Md5(h) => h.update(bytes),
            Self::Sha1(h) => h.update(bytes),
            Self::Sha256(h) => h.update(bytes),
            Self::Sha512(h) => h.update(bytes),
            Self::Crc32(h) => h.update(bytes),
        }
    }

    pub fn finalize_hex(self) -> String {
        match self {
            Self::Md5(h) => hex_encode(&h.finalize()),
            Self::Sha1(h) => hex_encode(&h.finalize()),
            Self::Sha256(h) => hex_encode(&h.finalize()),
            Self::Sha512(h) => hex_encode(&h.finalize()),
            Self::Crc32(h) => format!("{:08x}", h.finalize()),
        }
    }
}

/// Computes a lowercase hex-encoded digest for `bytes` in memory.
pub fn compute_bytes_checksum(bytes: &[u8], algorithm: ChecksumAlgorithm) -> String {
    let mut hasher = StreamingHasher::new(algorithm);
    hasher.update(bytes);
    hasher.finalize_hex()
}

/// Computes a lowercase hex-encoded file digest on disk for any supported [`ChecksumAlgorithm`].
pub async fn compute_file_checksum(path: &Path, algorithm: ChecksumAlgorithm) -> Result<String, EngineError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| EngineError::io("opening file for checksum verification", &e))?;
    let mut buf = vec![0u8; 128 * 1024];
    let mut hasher = StreamingHasher::new(algorithm);
    loop {
        let n = file
            .read(&mut buf)
            .await
            .map_err(|e| EngineError::io("reading file for checksum verification", &e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

/// Verifies `computed_hex` against `expected`, returning `Err(DownloadErrorKind::Damaged)` on mismatch.
pub fn check_digest_match(expected: &ExpectedChecksum, computed_hex: &str) -> Result<(), EngineError> {
    let want = normalize_hex(&expected.hex);
    let got = normalize_hex(computed_hex);
    if !want.is_empty() && want != got {
        return Err(EngineError::new(
            DownloadErrorKind::Damaged,
            format!(
                "{} checksum mismatch: expected {want}, got {got}",
                expected.algorithm.display_name()
            ),
            false,
        ));
    }
    Ok(())
}

/// Verifies an already-completed file on disk against `expected`.
pub async fn verify_completed_file(path: &Path, expected: &ExpectedChecksum) -> Result<String, EngineError> {
    let computed = compute_file_checksum(path, expected.algorithm).await?;
    check_digest_match(expected, &computed)?;
    Ok(computed)
}

/// Extracts an opportunistic whole-file checksum from `Digest`, `Repr-Digest`, or `Content-MD5` response headers
/// (only valid on `200 OK` full representations or when no byte-range subset changed the representation).
pub fn parse_opportunistic_server_checksum(status: u16, headers: &[(String, String)]) -> Option<ExpectedChecksum> {
    // `Content-MD5` and `Digest` describe the representation in that message; on a `206 Partial Content` response
    // they may hash only the partial range rather than the whole file, whereas `Repr-Digest` on 200/206 or `Digest` on 200
    // hashes the complete representation.
    for (k, v) in headers {
        if (k.eq_ignore_ascii_case("repr-digest") || (status == 200 && k.eq_ignore_ascii_case("digest")))
            && let Some(parsed) = parse_digest_header_value(v)
        {
            return Some(parsed);
        }
    }
    if status == 200 {
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("content-md5")
                && let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(v.trim())
                && raw.len() == 16
            {
                return Some(ExpectedChecksum {
                    algorithm: ChecksumAlgorithm::Md5,
                    hex: hex_encode(&raw),
                });
            }
        }
    }
    None
}

fn parse_digest_header_value(raw: &str) -> Option<ExpectedChecksum> {
    // Prefer strongest digest if multiple comma-separated entries are present (e.g. `sha-256=..., md5=...`).
    let mut best: Option<(u8, ExpectedChecksum)> = None;
    for part in raw.split(',') {
        let Some((algo_raw, val_raw)) = part.trim().split_once('=') else {
            continue;
        };
        let (rank, algorithm, expected_len) = match algo_raw.trim().to_ascii_lowercase().as_str() {
            "sha-512" => (4, ChecksumAlgorithm::Sha512, 64),
            "sha-256" => (3, ChecksumAlgorithm::Sha256, 32),
            "sha" | "sha-1" => (2, ChecksumAlgorithm::Sha1, 20),
            "md5" => (1, ChecksumAlgorithm::Md5, 16),
            _ => continue,
        };
        // RFC 9530 wraps base64 in `:...:` while RFC 3230 writes bare base64.
        let b64 = val_raw.trim().trim_matches(':').trim_matches('"');
        if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(b64)
            && decoded.len() == expected_len
        {
            let candidate = ExpectedChecksum {
                algorithm,
                hex: hex_encode(&decoded),
            };
            if best.as_ref().is_none_or(|(r, _)| rank > *r) {
                best = Some((rank, candidate));
            }
        }
    }
    best.map(|(_, c)| c)
}

fn normalize_hex(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_five_hash_algorithms_match_standard_vectors() {
        let input = b"abc";
        assert_eq!(
            compute_bytes_checksum(input, ChecksumAlgorithm::Md5),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            compute_bytes_checksum(input, ChecksumAlgorithm::Sha1),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            compute_bytes_checksum(input, ChecksumAlgorithm::Sha256),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            compute_bytes_checksum(input, ChecksumAlgorithm::Sha512),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(compute_bytes_checksum(input, ChecksumAlgorithm::Crc32), "352441c2");
    }

    #[test]
    fn parses_content_md5_and_digest_headers() {
        let md5_b64 = base64::engine::general_purpose::STANDARD.encode([
            0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d, 0x28, 0xe1, 0x7f, 0x72,
        ]);
        let hdrs = vec![("Content-MD5".to_string(), md5_b64)];
        let parsed = parse_opportunistic_server_checksum(200, &hdrs).unwrap();
        assert_eq!(parsed.algorithm, ChecksumAlgorithm::Md5);
        assert_eq!(parsed.hex, "900150983cd24fb0d6963f7d28e17f72");

        // Ignored on 206 Partial Content for Content-MD5.
        assert!(parse_opportunistic_server_checksum(206, &hdrs).is_none());

        // RFC 9530 Repr-Digest works on both 200 and 206!
        let sha_bytes = Sha256::digest(b"abc");
        let sha_b64 = base64::engine::general_purpose::STANDARD.encode(sha_bytes);
        let repr_hdrs = vec![("Repr-Digest".to_string(), format!("sha-256=:{sha_b64}:"))];
        let parsed_repr = parse_opportunistic_server_checksum(206, &repr_hdrs).unwrap();
        assert_eq!(parsed_repr.algorithm, ChecksumAlgorithm::Sha256);
        assert_eq!(
            parsed_repr.hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
