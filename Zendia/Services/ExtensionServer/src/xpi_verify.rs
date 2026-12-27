/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Cryptographic verification for Mozilla-signed `.xpi` extension packages from addons.mozilla.org.
//!
//! Verifies the full JAR/PKCS#7 signing chain present in AMO packages:
//! 1. Every non-`META-INF/` archive entry is covered by `META-INF/manifest.mf` with matching SHA-256 / SHA-1 digests
//!    (rejecting tampered, added, or missing files).
//! 2. `META-INF/mozilla.sf` (or legacy `META-INF/zigbert.sf`) carries matching manifest digest(s) over
//!    `META-INF/manifest.mf`.
//! 3. `META-INF/mozilla.rsa` parses as a DER CMS/PKCS#7 `SignedData` structure whose cryptographic signature (RSA or
//!    ECDSA) over the `.sf` file (or its authenticated `signedAttrs` containing the `.sf` `messageDigest`) verifies
//!    against the embedded signer certificate, any bundled certificate chain verifies, and the signer certificate's
//!    Common Name matches the expected add-on ID.

use base64::Engine as _;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P384_SHA384_ASN1, RSA_PKCS1_1024_8192_SHA1_FOR_LEGACY_USE_ONLY,
    RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY,
    RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_2048_8192_SHA384, RSA_PKCS1_2048_8192_SHA512, UnparsedPublicKey,
    VerificationAlgorithm,
};
use sha1::Sha1;
use sha2::{Digest, Sha256, Sha384, Sha512};
use std::collections::{BTreeMap, BTreeSet};
use webext::package::Package;

/// Mozilla's official AMO Production Signing Root CA (`CN=root-ca-production-amo`, DER from Firefox
/// `security/manager/ssl/addons-public.pem`, shared with `Libraries/LibWebView`).
const AMO_ROOT_CA_DER: &[u8] =
    include_bytes!("../../../../Libraries/LibWebView/Rust/src/web_extensions/addons-public.der");

/// Mozilla's official long-lived AMO Production Signing Intermediate CAs (`signingca1.addons.mozilla.org` and
/// `production-signing-ca.addons.mozilla.org`), used as replacement/supplemental intermediates for older AMO packages.
const AMO_INTERMEDIATE_CA_DERS: &[&[u8]] = &[
    include_bytes!("../../../../Libraries/LibWebView/Rust/src/web_extensions/addons-public-intermediate.der"),
    include_bytes!("../../../../Libraries/LibWebView/Rust/src/web_extensions/addons-public-2018-intermediate.der"),
];

/// Result of verifying a Mozilla-signed `.xpi` package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XpiVerification {
    /// Subject Common Name of the leaf signing certificate (the add-on ID signed by AMO).
    pub signer_cn: String,
    /// Number of non-`META-INF/` files verified against `META-INF/manifest.mf`.
    pub verified_files: usize,
}

/// Verifies that `bytes` is a validly signed Mozilla `.xpi` archive chained to Mozilla's official AMO root CA.
///
/// When `expected_id` is `Some`, the leaf signing certificate's Subject Common Name must match `expected_id`
/// (or its lowercase SHA-256 hex digest when `expected_id.len() > 64`, matching Firefox's long-ID signing rule).
pub fn verify_mozilla_xpi(bytes: &[u8], expected_id: Option<&str>) -> Result<XpiVerification, String> {
    verify_mozilla_xpi_with_roots(bytes, expected_id, &[AMO_ROOT_CA_DER], AMO_INTERMEDIATE_CA_DERS)
}

/// Verifies that `bytes` is a validly signed Mozilla `.xpi` archive whose PKCS#7 certificate chain terminates at one
/// of `trusted_roots_der` (using bundled intermediates and/or `extra_intermediates_der`).
pub fn verify_mozilla_xpi_with_roots(
    bytes: &[u8],
    expected_id: Option<&str>,
    trusted_roots_der: &[&[u8]],
    extra_intermediates_der: &[&[u8]],
) -> Result<XpiVerification, String> {
    if trusted_roots_der.is_empty() {
        return Err("no trusted root CA configured for XPI verification".to_string());
    }
    let pkg = Package::open(bytes.to_vec()).map_err(|e| format!("cannot open XPI archive: {e:?}"))?;

    // Locate required META-INF signature files and ensure no non-signature payload hides inside META-INF/.
    let mut seen_entries = BTreeSet::new();
    let mut payload_files = Vec::new();
    for entry in pkg.archive().entries() {
        let name = entry.name.as_str();
        if name.ends_with('/') {
            continue;
        }
        if !seen_entries.insert(name.to_string()) {
            return Err(format!("duplicate archive entry: {name}"));
        }
        if is_meta_inf(name) {
            if !is_allowed_meta_inf_file(name) {
                return Err(format!("unexpected file in META-INF: {name}"));
            }
        } else {
            payload_files.push(name.to_string());
        }
    }

    let manifest_bytes = pkg
        .read_file("META-INF/manifest.mf")
        .map_err(|_| "package is missing META-INF/manifest.mf".to_string())?;
    let sf_bytes = pkg
        .read_file("META-INF/mozilla.sf")
        .or_else(|_| pkg.read_file("META-INF/zigbert.sf"))
        .map_err(|_| "package is missing META-INF/mozilla.sf".to_string())?;
    let rsa_bytes = pkg
        .read_file("META-INF/mozilla.rsa")
        .or_else(|_| pkg.read_file("META-INF/zigbert.rsa"))
        .map_err(|_| "package is missing META-INF/mozilla.rsa".to_string())?;

    // 1. Parse META-INF/manifest.mf and check every payload file in the archive.
    let manifest_entries = parse_manifest_mf(&manifest_bytes)?;
    for path in &payload_files {
        let digests = manifest_entries
            .get(path)
            .ok_or_else(|| format!("file is not covered by META-INF/manifest.mf: {path}"))?;
        let file_bytes = pkg
            .read_file(path)
            .map_err(|e| format!("cannot read archive entry {path}: {e:?}"))?;
        verify_entry_digests(path, &file_bytes, digests)?;
    }
    for listed in manifest_entries.keys() {
        if !seen_entries.contains(listed) {
            return Err(format!("META-INF/manifest.mf lists missing file: {listed}"));
        }
    }

    // 2. Verify META-INF/mozilla.sf header digests against META-INF/manifest.mf.
    verify_sf_manifest_digest(&sf_bytes, &manifest_bytes)?;

    // 3. Verify PKCS#7 / CMS SignedData signature in META-INF/mozilla.rsa over the .sf bytes.
    let signer_cn = verify_pkcs7_signature(&rsa_bytes, &sf_bytes, trusted_roots_der, extra_intermediates_der)?;

    if let Some(expected) = expected_id.map(str::trim).filter(|s| !s.is_empty())
        && !cn_matches_addon_id(&signer_cn, expected)
    {
        return Err(format!(
            "signing certificate CN '{signer_cn}' does not match add-on ID '{expected}'"
        ));
    }

    Ok(XpiVerification {
        signer_cn,
        verified_files: payload_files.len(),
    })
}

fn is_meta_inf(path: &str) -> bool {
    path.len() >= 9 && path[..9].eq_ignore_ascii_case("META-INF/")
}

fn is_allowed_meta_inf_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "meta-inf/manifest.mf"
            | "meta-inf/mozilla.sf"
            | "meta-inf/mozilla.rsa"
            | "meta-inf/zigbert.sf"
            | "meta-inf/zigbert.rsa"
            | "meta-inf/cose.manifest"
            | "meta-inf/cose.sig"
    )
}

fn cn_matches_addon_id(cn: &str, addon_id: &str) -> bool {
    if cn == addon_id {
        return true;
    }
    if addon_id.len() > 64 {
        let hash = Sha256::digest(addon_id.as_bytes());
        let mut hex = String::with_capacity(64);
        for b in hash {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02x}");
        }
        return cn.eq_ignore_ascii_case(&hex);
    }
    false
}

#[derive(Default)]
struct EntryDigests {
    sha1: Option<Vec<u8>>,
    sha256: Option<Vec<u8>>,
}

/// Unfolds JAR manifest continuation lines (`\r\n ` or `\n `) and splits into header stanzas.
fn parse_jar_stanzas(raw: &[u8]) -> Result<Vec<Vec<(String, String)>>, String> {
    let text = std::str::from_utf8(raw).map_err(|_| "manifest file is not valid UTF-8".to_string())?;
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut stanzas = Vec::new();
    let mut current: Vec<(String, String)> = Vec::new();

    for line in normalized.split('\n') {
        if line.is_empty() {
            if !current.is_empty() {
                stanzas.push(std::mem::take(&mut current));
            }
            continue;
        }
        if let Some(cont) = line.strip_prefix(' ') {
            let last = current
                .last_mut()
                .ok_or_else(|| "unexpected continuation line in manifest".to_string())?;
            last.1.push_str(cont);
            continue;
        }
        let (key, val) = line
            .split_once(':')
            .ok_or_else(|| format!("malformed manifest header line: {line}"))?;
        current.push((key.trim().to_string(), val.trim_start().to_string()));
    }
    if !current.is_empty() {
        stanzas.push(current);
    }
    Ok(stanzas)
}

fn parse_manifest_mf(raw: &[u8]) -> Result<BTreeMap<String, EntryDigests>, String> {
    let stanzas = parse_jar_stanzas(raw)?;
    if stanzas.is_empty() {
        return Err("META-INF/manifest.mf is empty".to_string());
    }
    let mut entries = BTreeMap::new();
    for stanza in stanzas.into_iter().skip(1) {
        let mut name: Option<String> = None;
        let mut digests = EntryDigests::default();
        for (k, v) in stanza {
            if k.eq_ignore_ascii_case("Name") {
                name = Some(v);
            } else if k.eq_ignore_ascii_case("SHA256-Digest") || k.eq_ignore_ascii_case("SHA-256-Digest") {
                digests.sha256 = Some(decode_b64(&v, &k)?);
            } else if k.eq_ignore_ascii_case("SHA1-Digest") || k.eq_ignore_ascii_case("SHA-1-Digest") {
                digests.sha1 = Some(decode_b64(&v, &k)?);
            }
        }
        let path = name.ok_or_else(|| "META-INF/manifest.mf stanza missing Name header".to_string())?;
        if is_meta_inf(&path) {
            continue;
        }
        if entries.insert(path.clone(), digests).is_some() {
            return Err(format!("duplicate META-INF/manifest.mf entry: {path}"));
        }
    }
    Ok(entries)
}

fn decode_b64(val: &str, field: &str) -> Result<Vec<u8>, String> {
    base64::engine::general_purpose::STANDARD
        .decode(val.trim())
        .map_err(|_| format!("invalid base64 in {field}"))
}

fn verify_entry_digests(path: &str, data: &[u8], digests: &EntryDigests) -> Result<(), String> {
    let mut checked = false;
    if let Some(expected) = &digests.sha256 {
        let actual = Sha256::digest(data);
        if actual.as_slice() != expected.as_slice() {
            return Err(format!("SHA-256 digest mismatch for {path}"));
        }
        checked = true;
    }
    if let Some(expected) = &digests.sha1 {
        let actual = Sha1::digest(data);
        if actual.as_slice() != expected.as_slice() {
            return Err(format!("SHA-1 digest mismatch for {path}"));
        }
        checked = true;
    }
    if !checked {
        return Err(format!(
            "META-INF/manifest.mf has no SHA-256 or SHA-1 digest for {path}"
        ));
    }
    Ok(())
}

fn verify_sf_manifest_digest(sf_bytes: &[u8], manifest_bytes: &[u8]) -> Result<(), String> {
    let stanzas = parse_jar_stanzas(sf_bytes)?;
    let header = stanzas
        .first()
        .ok_or_else(|| "META-INF/mozilla.sf is empty".to_string())?;

    let mut checked = false;
    for (k, v) in header {
        if k.eq_ignore_ascii_case("SHA256-Digest-Manifest")
            || k.eq_ignore_ascii_case("SHA-256-Digest-Manifest")
            || k.eq_ignore_ascii_case("SHA256-Digest")
        {
            let expected = decode_b64(v, k)?;
            let actual = Sha256::digest(manifest_bytes);
            if actual.as_slice() != expected.as_slice() {
                return Err("SHA-256 digest of META-INF/manifest.mf does not match .sf file".to_string());
            }
            checked = true;
        } else if k.eq_ignore_ascii_case("SHA1-Digest-Manifest")
            || k.eq_ignore_ascii_case("SHA-1-Digest-Manifest")
            || k.eq_ignore_ascii_case("SHA1-Digest")
        {
            let expected = decode_b64(v, k)?;
            let actual = Sha1::digest(manifest_bytes);
            if actual.as_slice() != expected.as_slice() {
                return Err("SHA-1 digest of META-INF/manifest.mf does not match .sf file".to_string());
            }
            checked = true;
        }
    }
    if !checked {
        return Err("META-INF/mozilla.sf does not contain a SHA-256 or SHA-1 manifest digest".to_string());
    }
    Ok(())
}

// Minimal strict DER reader for PKCS#7 / CMS SignedData & X.509 certificates.

const TAG_INTEGER: u8 = 0x02;
const TAG_BIT_STRING: u8 = 0x03;
const TAG_OCTET_STRING: u8 = 0x04;
const TAG_OID: u8 = 0x06;
const TAG_SEQUENCE: u8 = 0x30;
const TAG_SET: u8 = 0x31;

// DER-encoded OID value bytes (without tag+length).
const OID_SIGNED_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02]; // 1.2.840.113549.1.7.2
const OID_MESSAGE_DIGEST: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04]; // 1.2.840.113549.1.9.4
const OID_COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03]; // 2.5.4.3
const OID_SUBJECT_KEY_ID: &[u8] = &[0x55, 0x1D, 0x0E]; // 2.5.29.14
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13]; // 2.5.29.19

const OID_SHA1: &[u8] = &[0x2B, 0x0E, 0x03, 0x02, 0x1A]; // 1.3.14.3.2.26
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01]; // 2.16.840.1.101.3.4.2.1
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02]; // 2.16.840.1.101.3.4.2.2
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03]; // 2.16.840.1.101.3.4.2.3

const OID_RSA_ENCRYPTION: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01]; // 1.2.840.113549.1.1.1
const OID_SHA1_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x05]; // 1.2.840.113549.1.1.5
const OID_SHA256_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B]; // 1.2.840.113549.1.1.11
const OID_SHA384_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0C]; // 1.2.840.113549.1.1.12
const OID_SHA512_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0D]; // 1.2.840.113549.1.1.13

const OID_EC_PUBLIC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]; // 1.2.840.10045.2.1
const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02]; // 1.2.840.10045.4.3.2
const OID_ECDSA_WITH_SHA384: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x03]; // 1.2.840.10045.4.3.3
const OID_CURVE_P256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07]; // 1.2.840.10045.3.1.7
const OID_CURVE_P384: &[u8] = &[0x2B, 0x81, 0x04, 0x00, 0x22]; // 1.3.132.0.34

#[derive(Clone, Copy)]
struct DerTlv<'a> {
    tag: u8,
    full: &'a [u8],
    value: &'a [u8],
}

struct DerReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> DerReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn peek_tag(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn next_tlv(&mut self) -> Result<DerTlv<'a>, String> {
        let start = self.pos;
        if self.pos >= self.data.len() {
            return Err("unexpected end of DER structure".to_string());
        }
        let tag = self.data[self.pos];
        self.pos += 1;
        if self.pos >= self.data.len() {
            return Err("truncated DER length".to_string());
        }
        let first_len = self.data[self.pos];
        self.pos += 1;
        let len = if first_len < 0x80 {
            first_len as usize
        } else {
            let count = (first_len & 0x7F) as usize;
            if count == 0 || count > 4 || self.pos + count > self.data.len() {
                return Err("unsupported or truncated DER length".to_string());
            }
            let mut v = 0usize;
            for &b in &self.data[self.pos..self.pos + count] {
                v = (v << 8) | (b as usize);
            }
            self.pos += count;
            v
        };
        let end = self
            .pos
            .checked_add(len)
            .filter(|&e| e <= self.data.len())
            .ok_or_else(|| "DER length exceeds buffer".to_string())?;
        let value = &self.data[self.pos..end];
        self.pos = end;
        Ok(DerTlv {
            tag,
            full: &self.data[start..end],
            value,
        })
    }

    fn expect(&mut self, tag: u8) -> Result<DerTlv<'a>, String> {
        let tlv = self.next_tlv()?;
        if tlv.tag != tag {
            return Err(format!("expected DER tag 0x{tag:02x}, got 0x{:02x}", tlv.tag));
        }
        Ok(tlv)
    }

    fn read_alg_oid(&mut self) -> Result<(&'a [u8], Option<&'a [u8]>), String> {
        let seq = self.expect(TAG_SEQUENCE)?;
        let mut r = DerReader::new(seq.value);
        let oid = r.expect(TAG_OID)?.value;
        let param_oid = if !r.is_empty() && r.peek_tag() == Some(TAG_OID) {
            Some(r.expect(TAG_OID)?.value)
        } else {
            None
        };
        Ok((oid, param_oid))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DigestAlg {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl DigestAlg {
    fn from_oid(oid: &[u8]) -> Result<Self, String> {
        match oid {
            OID_SHA1 => Ok(Self::Sha1),
            OID_SHA256 => Ok(Self::Sha256),
            OID_SHA384 => Ok(Self::Sha384),
            OID_SHA512 => Ok(Self::Sha512),
            _ => Err("unsupported digest algorithm in PKCS#7 signature".to_string()),
        }
    }

    fn hash(self, data: &[u8]) -> Vec<u8> {
        match self {
            Self::Sha1 => Sha1::digest(data).to_vec(),
            Self::Sha256 => Sha256::digest(data).to_vec(),
            Self::Sha384 => Sha384::digest(data).to_vec(),
            Self::Sha512 => Sha512::digest(data).to_vec(),
        }
    }
}

struct ParsedCert<'a> {
    tbs_full: &'a [u8],
    serial_value: &'a [u8],
    issuer_full: &'a [u8],
    subject_full: &'a [u8],
    subject_cns: Vec<String>,
    subject_key_id: Option<&'a [u8]>,
    is_ca: bool,
    path_len_constraint: Option<usize>,
    pub_key_alg_oid: &'a [u8],
    pub_key_param_oid: Option<&'a [u8]>,
    pub_key_bits: &'a [u8],
    sig_alg_oid: &'a [u8],
    sig_bits: &'a [u8],
}

fn strip_bit_string_padding(raw: &[u8]) -> Result<&[u8], String> {
    if raw.is_empty() || raw[0] != 0 {
        return Err("invalid BIT STRING padding in certificate".to_string());
    }
    Ok(&raw[1..])
}

fn parse_certificate(der: &[u8]) -> Result<ParsedCert<'_>, String> {
    let mut outer = DerReader::new(der);
    let cert_seq = outer.expect(TAG_SEQUENCE)?;
    let mut r = DerReader::new(cert_seq.value);

    let tbs_tlv = r.expect(TAG_SEQUENCE)?;
    let (sig_alg_oid, _) = r.read_alg_oid()?;
    let sig_bits = strip_bit_string_padding(r.expect(TAG_BIT_STRING)?.value)?;

    let mut tbs = DerReader::new(tbs_tlv.value);
    if tbs.peek_tag() == Some(0xA0) {
        let _version = tbs.next_tlv()?;
    }
    let serial = tbs.expect(TAG_INTEGER)?;
    let (tbs_sig_alg_oid, _) = tbs.read_alg_oid()?;
    if tbs_sig_alg_oid != sig_alg_oid {
        return Err("X.509 tbsCertificate.signature does not match outer signatureAlgorithm".to_string());
    }
    let issuer = tbs.expect(TAG_SEQUENCE)?;
    let _validity = tbs.expect(TAG_SEQUENCE)?;
    let subject = tbs.expect(TAG_SEQUENCE)?;
    let spki = tbs.expect(TAG_SEQUENCE)?;

    let mut spki_r = DerReader::new(spki.value);
    let (pub_key_alg_oid, pub_key_param_oid) = spki_r.read_alg_oid()?;
    let pub_key_bits = strip_bit_string_padding(spki_r.expect(TAG_BIT_STRING)?.value)?;

    let mut subject_key_id = None;
    let mut is_ca = false;
    let mut path_len_constraint = None;
    while !tbs.is_empty() {
        let field = tbs.next_tlv()?;
        if field.tag == 0xA3 {
            let mut exts_outer = DerReader::new(field.value);
            if let Ok(exts_seq) = exts_outer.expect(TAG_SEQUENCE) {
                let mut exts = DerReader::new(exts_seq.value);
                while !exts.is_empty() {
                    if let Ok(ext_seq) = exts.expect(TAG_SEQUENCE) {
                        let mut ext = DerReader::new(ext_seq.value);
                        let Ok(oid) = ext.expect(TAG_OID) else {
                            continue;
                        };
                        // Skip optional critical BOOLEAN
                        if ext.peek_tag() == Some(0x01) {
                            let _ = ext.next_tlv();
                        }
                        let Ok(oct) = ext.expect(TAG_OCTET_STRING) else {
                            continue;
                        };
                        if oid.value == OID_SUBJECT_KEY_ID {
                            let mut inner = DerReader::new(oct.value);
                            if let Ok(ski) = inner.expect(TAG_OCTET_STRING) {
                                subject_key_id = Some(ski.value);
                            }
                        } else if oid.value == OID_BASIC_CONSTRAINTS {
                            let mut inner = DerReader::new(oct.value);
                            if let Ok(bc_seq) = inner.expect(TAG_SEQUENCE) {
                                let mut bc = DerReader::new(bc_seq.value);
                                if bc.peek_tag() == Some(0x01)
                                    && let Ok(ca_bool) = bc.next_tlv()
                                {
                                    is_ca = ca_bool.value.first().is_some_and(|&b| b != 0);
                                }
                                if bc.peek_tag() == Some(TAG_INTEGER)
                                    && let Ok(plen) = bc.next_tlv()
                                    && !plen.value.is_empty()
                                    && (plen.value[0] & 0x80) == 0
                                {
                                    let mut n = 0usize;
                                    for &b in plen.value {
                                        n = n.saturating_mul(256).saturating_add(b as usize);
                                    }
                                    path_len_constraint = Some(n);
                                }
                            }
                        }
                    } else {
                        break;
                    }
                }
            }
        }
    }

    let subject_cns = extract_common_names(subject.value);

    Ok(ParsedCert {
        tbs_full: tbs_tlv.full,
        serial_value: serial.value,
        issuer_full: issuer.full,
        subject_full: subject.full,
        subject_cns,
        subject_key_id,
        is_ca,
        path_len_constraint,
        pub_key_alg_oid,
        pub_key_param_oid,
        pub_key_bits,
        sig_alg_oid,
        sig_bits,
    })
}

fn decode_asn1_string(tlv: DerTlv<'_>) -> Option<String> {
    if tlv.tag == 0x1E {
        // BMPString: big-endian UTF-16 code units.
        if tlv.value.len() % 2 != 0 {
            return None;
        }
        let units = tlv
            .value
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]));
        char::decode_utf16(units).collect::<Result<String, _>>().ok()
    } else {
        std::str::from_utf8(tlv.value).ok().map(str::to_string)
    }
}

fn extract_common_names(name_seq_value: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut rdns = DerReader::new(name_seq_value);
    while !rdns.is_empty() {
        let Ok(rdn_set) = rdns.expect(TAG_SET) else {
            break;
        };
        let mut atvs = DerReader::new(rdn_set.value);
        while !atvs.is_empty() {
            let Ok(atv) = atvs.expect(TAG_SEQUENCE) else {
                break;
            };
            let mut inner = DerReader::new(atv.value);
            if let Ok(oid) = inner.expect(TAG_OID)
                && oid.value == OID_COMMON_NAME
                && let Ok(val) = inner.next_tlv()
                && let Some(text) = decode_asn1_string(val)
            {
                out.push(text);
            }
        }
    }
    out
}

fn select_verify_algorithms(
    cert: &ParsedCert<'_>,
    sig_alg_oid: &[u8],
    digest_alg: Option<DigestAlg>,
) -> Result<Vec<&'static dyn VerificationAlgorithm>, String> {
    match cert.pub_key_alg_oid {
        OID_RSA_ENCRYPTION => {
            let effective_digest = match sig_alg_oid {
                OID_SHA1_WITH_RSA => DigestAlg::Sha1,
                OID_SHA256_WITH_RSA => DigestAlg::Sha256,
                OID_SHA384_WITH_RSA => DigestAlg::Sha384,
                OID_SHA512_WITH_RSA => DigestAlg::Sha512,
                OID_RSA_ENCRYPTION => {
                    digest_alg.ok_or_else(|| "missing digest algorithm for RSA signature".to_string())?
                }
                _ => return Err("unsupported RSA signature algorithm in PKCS#7".to_string()),
            };
            let algs: Vec<&'static dyn VerificationAlgorithm> = match effective_digest {
                DigestAlg::Sha256 => vec![
                    &RSA_PKCS1_2048_8192_SHA256,
                    &RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY,
                ],
                DigestAlg::Sha384 => vec![&RSA_PKCS1_2048_8192_SHA384],
                DigestAlg::Sha512 => vec![&RSA_PKCS1_2048_8192_SHA512],
                DigestAlg::Sha1 => vec![
                    &RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY,
                    &RSA_PKCS1_1024_8192_SHA1_FOR_LEGACY_USE_ONLY,
                ],
            };
            Ok(algs)
        }
        OID_EC_PUBLIC_KEY => {
            let alg: &'static dyn VerificationAlgorithm = match (cert.pub_key_param_oid, sig_alg_oid, digest_alg) {
                (Some(OID_CURVE_P256), OID_ECDSA_WITH_SHA256, _)
                | (Some(OID_CURVE_P256), OID_EC_PUBLIC_KEY, Some(DigestAlg::Sha256)) => &ECDSA_P256_SHA256_ASN1,
                (Some(OID_CURVE_P384), OID_ECDSA_WITH_SHA384, _)
                | (Some(OID_CURVE_P384), OID_EC_PUBLIC_KEY, Some(DigestAlg::Sha384)) => &ECDSA_P384_SHA384_ASN1,
                _ => return Err("unsupported ECDSA curve or signature algorithm in PKCS#7".to_string()),
            };
            Ok(vec![alg])
        }
        _ => Err("unsupported signer public key algorithm in PKCS#7".to_string()),
    }
}

fn verify_with_cert(
    cert: &ParsedCert<'_>,
    sig_alg_oid: &[u8],
    digest_alg: Option<DigestAlg>,
    message: &[u8],
    signature: &[u8],
) -> Result<(), String> {
    let algs = select_verify_algorithms(cert, sig_alg_oid, digest_alg)?;
    for alg in algs {
        if UnparsedPublicKey::new(alg, cert.pub_key_bits)
            .verify(message, signature)
            .is_ok()
        {
            return Ok(());
        }
    }
    Err("cryptographic signature verification failed".to_string())
}

fn verify_pkcs7_signature(
    pkcs7_der: &[u8],
    sf_bytes: &[u8],
    trusted_roots_der: &[&[u8]],
    extra_intermediates_der: &[&[u8]],
) -> Result<String, String> {
    let mut trusted_roots = Vec::with_capacity(trusted_roots_der.len());
    for &root_der in trusted_roots_der {
        trusted_roots.push(parse_certificate(root_der)?);
    }
    let mut extra_intermediates = Vec::with_capacity(extra_intermediates_der.len());
    for &im_der in extra_intermediates_der {
        extra_intermediates.push(parse_certificate(im_der)?);
    }

    let mut top = DerReader::new(pkcs7_der);
    let content_info = top.expect(TAG_SEQUENCE)?;
    let mut ci = DerReader::new(content_info.value);
    let content_type = ci.expect(TAG_OID)?;
    if content_type.value != OID_SIGNED_DATA {
        return Err("META-INF/mozilla.rsa is not PKCS#7 SignedData".to_string());
    }
    let content_wrap = ci.expect(0xA0)?;
    let mut cw = DerReader::new(content_wrap.value);
    let signed_data = cw.expect(TAG_SEQUENCE)?;
    let mut sd = DerReader::new(signed_data.value);

    let _version = sd.expect(TAG_INTEGER)?;
    let _digest_algs = sd.expect(TAG_SET)?;
    let _encap_content = sd.expect(TAG_SEQUENCE)?;

    // Optional [0] IMPLICIT certificates and [1] IMPLICIT crls.
    let mut certs = Vec::new();
    if sd.peek_tag() == Some(0xA0) {
        let certs_tlv = sd.next_tlv()?;
        let mut cr = DerReader::new(certs_tlv.value);
        while !cr.is_empty() {
            let cert_tlv = cr.expect(TAG_SEQUENCE)?;
            certs.push(parse_certificate(cert_tlv.full)?);
        }
    }
    if sd.peek_tag() == Some(0xA1) {
        let _crls = sd.next_tlv()?;
    }
    if certs.is_empty() {
        return Err("PKCS#7 SignedData contains no certificates".to_string());
    }

    let signer_infos_set = sd.expect(TAG_SET)?;
    let mut sis = DerReader::new(signer_infos_set.value);
    if sis.is_empty() {
        return Err("PKCS#7 SignedData contains no SignerInfo".to_string());
    }

    let mut verified_signer_cn: Option<String> = None;
    while !sis.is_empty() {
        let si_tlv = sis.expect(TAG_SEQUENCE)?;
        let mut si = DerReader::new(si_tlv.value);
        let _si_ver = si.expect(TAG_INTEGER)?;
        let sid_tlv = si.next_tlv()?;

        let signer_cert_idx = match sid_tlv.tag {
            TAG_SEQUENCE => {
                let mut ias = DerReader::new(sid_tlv.value);
                let issuer = ias.expect(TAG_SEQUENCE)?;
                let serial = ias.expect(TAG_INTEGER)?;
                certs
                    .iter()
                    .position(|c| c.issuer_full == issuer.full && c.serial_value == serial.value)
                    .ok_or_else(|| "signer certificate not found in PKCS#7 bundle".to_string())?
            }
            0x80 => certs
                .iter()
                .position(|c| c.subject_key_id == Some(sid_tlv.value))
                .ok_or_else(|| "signer certificate (by SKI) not found in PKCS#7 bundle".to_string())?,
            _ => return Err("unsupported SignerIdentifier in PKCS#7".to_string()),
        };

        let (digest_oid, _) = si.read_alg_oid()?;
        let digest_alg = DigestAlg::from_oid(digest_oid)?;

        // Optional [0] IMPLICIT signedAttrs
        let signed_payload_buf: Vec<u8>;
        let message_to_verify: &[u8] = if si.peek_tag() == Some(0xA0) {
            let attrs_tlv = si.next_tlv()?;
            verify_signed_attrs_message_digest(attrs_tlv.value, digest_alg, sf_bytes)?;
            // RFC 5652 §5.4: replace implicit [0] tag (0xA0) with EXPLICIT SET OF tag (0x31).
            signed_payload_buf = {
                let mut buf = attrs_tlv.full.to_vec();
                buf[0] = TAG_SET;
                buf
            };
            &signed_payload_buf
        } else {
            sf_bytes
        };

        let (sig_alg_oid, _) = si.read_alg_oid()?;
        let signature = si.expect(TAG_OCTET_STRING)?.value;

        let signer_cert = &certs[signer_cert_idx];
        verify_with_cert(signer_cert, sig_alg_oid, Some(digest_alg), message_to_verify, signature)?;

        // Verify certificate chain from leaf signer_cert up to a trusted root CA anchor.
        verify_chain_to_trusted_root(signer_cert, &certs, &extra_intermediates, &trusted_roots)?;

        let cn = signer_cert
            .subject_cns
            .iter()
            .find(|s| !s.trim().is_empty())
            .cloned()
            .ok_or_else(|| "signer certificate has no Subject Common Name".to_string())?;
        verified_signer_cn = Some(cn);
    }

    verified_signer_cn.ok_or_else(|| "no valid signer verified in PKCS#7".to_string())
}

fn verify_signed_attrs_message_digest(
    attrs_value: &[u8],
    digest_alg: DigestAlg,
    sf_bytes: &[u8],
) -> Result<(), String> {
    let expected_digest = digest_alg.hash(sf_bytes);
    let mut r = DerReader::new(attrs_value);
    let mut found_md = false;
    while !r.is_empty() {
        let attr = r.expect(TAG_SEQUENCE)?;
        let mut ar = DerReader::new(attr.value);
        let oid = ar.expect(TAG_OID)?.value;
        let vals = ar.expect(TAG_SET)?;
        if oid == OID_MESSAGE_DIGEST {
            let mut vr = DerReader::new(vals.value);
            let md = vr.expect(TAG_OCTET_STRING)?.value;
            if md != expected_digest.as_slice() {
                return Err("PKCS#7 messageDigest does not match META-INF/mozilla.sf".to_string());
            }
            found_md = true;
        }
    }
    if !found_md {
        return Err("PKCS#7 signedAttrs missing messageDigest attribute".to_string());
    }
    Ok(())
}

fn verify_chain_to_trusted_root<'a>(
    leaf: &'a ParsedCert<'a>,
    bundled_certs: &'a [ParsedCert<'a>],
    extra_intermediates: &'a [ParsedCert<'a>],
    trusted_roots: &'a [ParsedCert<'a>],
) -> Result<(), String> {
    const MAX_CHAIN_DEPTH: usize = 8;

    fn walk<'a>(
        current: &'a ParsedCert<'a>,
        intermediates_so_far: usize,
        bundled_certs: &'a [ParsedCert<'a>],
        extra_intermediates: &'a [ParsedCert<'a>],
        trusted_roots: &'a [ParsedCert<'a>],
        visited: &mut Vec<(&'a [u8], &'a [u8], &'a [u8])>,
    ) -> Result<(), String> {
        if intermediates_so_far > MAX_CHAIN_DEPTH {
            return Err("certificate chain exceeds maximum depth".to_string());
        }

        // 1. Check if `current` is directly signed by any trusted root CA anchor.
        for root in trusted_roots {
            if root.subject_full == current.issuer_full
                && root.path_len_constraint.is_none_or(|max| intermediates_so_far <= max)
                && verify_with_cert(root, current.sig_alg_oid, None, current.tbs_full, current.sig_bits).is_ok()
            {
                return Ok(());
            }
        }

        if current.issuer_full == current.subject_full {
            return Err("self-signed certificate is not a trusted Mozilla AMO root CA".to_string());
        }

        // 2. Try supplemental/replacement intermediates first, then PKCS#7-bundled intermediates.
        for candidate in extra_intermediates.iter().chain(bundled_certs.iter()) {
            if candidate.subject_full != current.issuer_full {
                continue;
            }
            if !candidate.is_ca {
                continue;
            }
            if candidate
                .path_len_constraint
                .is_some_and(|max| intermediates_so_far > max)
            {
                continue;
            }
            let id = (candidate.subject_full, candidate.pub_key_bits, candidate.serial_value);
            if visited.contains(&id) {
                continue;
            }
            if verify_with_cert(candidate, current.sig_alg_oid, None, current.tbs_full, current.sig_bits).is_ok() {
                visited.push(id);
                if walk(
                    candidate,
                    intermediates_so_far + 1,
                    bundled_certs,
                    extra_intermediates,
                    trusted_roots,
                    visited,
                )
                .is_ok()
                {
                    return Ok(());
                }
                visited.pop();
            }
        }

        Err("certificate chain does not terminate at a trusted Mozilla AMO root CA".to_string())
    }

    let mut visited = vec![(leaf.subject_full, leaf.pub_key_bits, leaf.serial_value)];
    walk(leaf, 0, bundled_certs, extra_intermediates, trusted_roots, &mut visited)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

    fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let len = value.len();
        if len < 0x80 {
            out.push(len as u8);
        } else if len <= 0xFF {
            out.push(0x81);
            out.push(len as u8);
        } else if len <= 0xFFFF {
            out.push(0x82);
            out.push((len >> 8) as u8);
            out.push(len as u8);
        } else {
            out.push(0x83);
            out.push((len >> 16) as u8);
            out.push((len >> 8) as u8);
            out.push(len as u8);
        }
        out.extend_from_slice(value);
        out
    }

    fn der_seq(parts: &[Vec<u8>]) -> Vec<u8> {
        let mut buf = Vec::new();
        for p in parts {
            buf.extend_from_slice(p);
        }
        der_tlv(TAG_SEQUENCE, &buf)
    }

    fn der_set(parts: &[Vec<u8>]) -> Vec<u8> {
        let mut buf = Vec::new();
        for p in parts {
            buf.extend_from_slice(p);
        }
        der_tlv(TAG_SET, &buf)
    }

    fn der_oid(oid: &[u8]) -> Vec<u8> {
        der_tlv(TAG_OID, oid)
    }

    fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(bytes.len() + 1);
        v.push(0);
        v.extend_from_slice(bytes);
        der_tlv(TAG_BIT_STRING, &v)
    }

    fn der_name(cn: &str) -> Vec<u8> {
        let atv = der_seq(&[der_oid(OID_COMMON_NAME), der_tlv(0x0C, cn.as_bytes())]);
        der_seq(&[der_set(&[atv])])
    }

    fn make_ec_cert_with_ca(
        subject_cn: &str,
        issuer_cn: &str,
        serial: u8,
        subject_key: &EcdsaKeyPair,
        issuer_key: &EcdsaKeyPair,
        is_ca: bool,
        rng: &SystemRandom,
    ) -> Vec<u8> {
        let alg = der_seq(&[der_oid(OID_ECDSA_WITH_SHA256)]);
        let spki = der_seq(&[
            der_seq(&[der_oid(OID_EC_PUBLIC_KEY), der_oid(OID_CURVE_P256)]),
            der_bit_string(subject_key.public_key().as_ref()),
        ]);
        let validity = der_seq(&[der_tlv(0x17, b"250101000000Z"), der_tlv(0x17, b"350101000000Z")]);
        let mut tbs_parts = vec![
            der_tlv(0xA0, &der_tlv(TAG_INTEGER, &[2])),
            der_tlv(TAG_INTEGER, &[serial]),
            alg.clone(),
            der_name(issuer_cn),
            validity,
            der_name(subject_cn),
            spki,
        ];
        if is_ca {
            let bc_val = der_seq(&[der_tlv(0x01, &[0xFF])]);
            let bc_ext = der_seq(&[
                der_oid(OID_BASIC_CONSTRAINTS),
                der_tlv(0x01, &[0xFF]),
                der_tlv(TAG_OCTET_STRING, &bc_val),
            ]);
            tbs_parts.push(der_tlv(0xA3, &der_seq(&[bc_ext])));
        }
        let tbs = der_seq(&tbs_parts);
        let sig = issuer_key.sign(rng, &tbs).unwrap();
        der_seq(&[tbs, alg, der_bit_string(sig.as_ref())])
    }

    fn make_pkcs7_signed_data(
        sf_bytes: &[u8],
        leaf_key: &EcdsaKeyPair,
        issuer_cn: &str,
        serial: u8,
        certs_der: &[Vec<u8>],
        with_signed_attrs: bool,
        rng: &SystemRandom,
    ) -> Vec<u8> {
        let digest_alg = der_seq(&[der_oid(OID_SHA256)]);
        let sid = der_seq(&[der_name(issuer_cn), der_tlv(TAG_INTEGER, &[serial])]);
        let sig_alg = der_seq(&[der_oid(OID_ECDSA_WITH_SHA256)]);

        let (signed_attrs_opt, sig_bytes) = if with_signed_attrs {
            let md = Sha256::digest(sf_bytes);
            let md_attr = der_seq(&[der_oid(OID_MESSAGE_DIGEST), der_set(&[der_tlv(TAG_OCTET_STRING, &md)])]);
            let set_for_signing = der_set(std::slice::from_ref(&md_attr));
            let sig = leaf_key.sign(rng, &set_for_signing).unwrap();
            let mut implicit_attrs = set_for_signing;
            implicit_attrs[0] = 0xA0;
            (Some(implicit_attrs), sig.as_ref().to_vec())
        } else {
            let sig = leaf_key.sign(rng, sf_bytes).unwrap();
            (None, sig.as_ref().to_vec())
        };

        let mut si_parts = vec![der_tlv(TAG_INTEGER, &[1]), sid, digest_alg.clone()];
        if let Some(attrs) = signed_attrs_opt {
            si_parts.push(attrs);
        }
        si_parts.push(sig_alg);
        si_parts.push(der_tlv(TAG_OCTET_STRING, &sig_bytes));
        let signer_info = der_seq(&si_parts);

        let mut certs_concat = Vec::new();
        for c in certs_der {
            certs_concat.extend_from_slice(c);
        }

        let encap = der_seq(&[der_oid(&[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01])]);
        let signed_data = der_seq(&[
            der_tlv(TAG_INTEGER, &[1]),
            der_set(&[digest_alg]),
            encap,
            der_tlv(0xA0, &certs_concat),
            der_set(&[signer_info]),
        ]);
        der_seq(&[der_oid(OID_SIGNED_DATA), der_tlv(0xA0, &signed_data)])
    }

    fn build_stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Vec::new();
        let mut central = Vec::new();
        for &(name, data) in files {
            let offset = buf.len() as u32;
            let crc = crc32(data);
            let len = data.len() as u32;
            let name_bytes = name.as_bytes();
            // Local file header
            buf.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes()); // stored
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&crc.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&len.to_le_bytes());
            buf.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(name_bytes);
            buf.extend_from_slice(data);

            // Central directory header
            central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&20u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&crc.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&len.to_le_bytes());
            central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes());
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&offset.to_le_bytes());
            central.extend_from_slice(name_bytes);
        }
        let cd_offset = buf.len() as u32;
        let cd_size = central.len() as u32;
        buf.extend_from_slice(&central);
        // End of central directory
        buf.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(files.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(files.len() as u16).to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn build_signed_xpi(
        cn: &str,
        payloads: &[(&str, &[u8])],
        with_signed_attrs: bool,
        use_chain: bool,
    ) -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
        let rng = SystemRandom::new();
        let root_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let root_key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, root_pkcs8.as_ref(), &rng).unwrap();
        let root_cert = make_ec_cert_with_ca(
            "Synthetic AMO Root",
            "Synthetic AMO Root",
            1,
            &root_key,
            &root_key,
            true,
            &rng,
        );

        let leaf_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let leaf_key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, leaf_pkcs8.as_ref(), &rng).unwrap();

        let (issuer_cn, leaf_serial, certs) = if use_chain {
            let im_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
            let im_key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, im_pkcs8.as_ref(), &rng).unwrap();
            let im_cert = make_ec_cert_with_ca(
                "Mozilla AMO Intermediate",
                "Synthetic AMO Root",
                2,
                &im_key,
                &root_key,
                true,
                &rng,
            );
            let leaf_cert = make_ec_cert_with_ca(cn, "Mozilla AMO Intermediate", 3, &leaf_key, &im_key, false, &rng);
            ("Mozilla AMO Intermediate", 3, vec![leaf_cert, im_cert])
        } else {
            let leaf_cert = make_ec_cert_with_ca(cn, "Synthetic AMO Root", 2, &leaf_key, &root_key, false, &rng);
            ("Synthetic AMO Root", 2, vec![leaf_cert])
        };

        let mut mf = String::from("Manifest-Version: 1.0\r\n\r\n");
        for &(path, bytes) in payloads {
            let sha256_b64 = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bytes));
            let sha1_b64 = base64::engine::general_purpose::STANDARD.encode(Sha1::digest(bytes));
            mf.push_str(&format!(
                "Name: {path}\r\nDigest-Algorithms: SHA1 SHA256\r\nSHA1-Digest: {sha1_b64}\r\nSHA256-Digest: {sha256_b64}\r\n\r\n"
            ));
        }
        let mf_bytes = mf.into_bytes();
        let mf_sha256 = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&mf_bytes));
        let sf_bytes = format!("Signature-Version: 1.0\r\nSHA256-Digest-Manifest: {mf_sha256}\r\n\r\n").into_bytes();
        let rsa_bytes = make_pkcs7_signed_data(
            &sf_bytes,
            &leaf_key,
            issuer_cn,
            leaf_serial,
            &certs,
            with_signed_attrs,
            &rng,
        );

        let mut entries: Vec<(&str, &[u8])> = payloads.to_vec();
        entries.push(("META-INF/manifest.mf", &mf_bytes));
        entries.push(("META-INF/mozilla.sf", &sf_bytes));
        entries.push(("META-INF/mozilla.rsa", &rsa_bytes));
        let zip = build_stored_zip(&entries);
        (zip, mf_bytes, sf_bytes, rsa_bytes, root_cert)
    }

    #[test]
    fn valid_signed_xpi_passes_with_and_without_signed_attrs_and_chain() {
        let payloads: &[(&str, &[u8])] = &[
            (
                "manifest.json",
                br#"{"manifest_version":2,"name":"Test","version":"1.0"}"#,
            ),
            ("background.js", b"console.log('ok');"),
        ];
        for (with_attrs, with_chain) in [(true, true), (true, false), (false, true)] {
            let (zip, _, _, _, root_der) = build_signed_xpi("addon@example.com", payloads, with_attrs, with_chain);
            let res = verify_mozilla_xpi_with_roots(&zip, Some("addon@example.com"), &[&root_der], &[])
                .expect("valid XPI chained to trusted root must pass");
            assert_eq!(res.signer_cn, "addon@example.com");
            assert_eq!(res.verified_files, 2);

            // Production verifier must reject packages signed by a non-AMO synthetic root CA.
            let untrusted_err = verify_mozilla_xpi(&zip, Some("addon@example.com")).unwrap_err();
            assert!(
                untrusted_err.contains("trusted Mozilla AMO root CA"),
                "unexpected error: {untrusted_err}"
            );
        }
    }

    #[test]
    fn self_signed_and_non_ca_intermediate_chains_are_rejected() {
        let rng = SystemRandom::new();
        let payloads: &[(&str, &[u8])] = &[("manifest.json", b"{}")];
        let sha256_b64 = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(b"{}"));
        let mf_bytes =
            format!("Manifest-Version: 1.0\r\n\r\nName: manifest.json\r\nSHA256-Digest: {sha256_b64}\r\n\r\n")
                .into_bytes();
        let mf_sha256 = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(&mf_bytes));
        let sf_bytes = format!("Signature-Version: 1.0\r\nSHA256-Digest-Manifest: {mf_sha256}\r\n\r\n").into_bytes();

        // 1. Self-signed leaf certificate must be rejected by production verify_mozilla_xpi.
        let self_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let self_key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, self_pkcs8.as_ref(), &rng).unwrap();
        let self_cert = make_ec_cert_with_ca(
            "evil@example.com",
            "evil@example.com",
            1,
            &self_key,
            &self_key,
            true,
            &rng,
        );
        let self_rsa = make_pkcs7_signed_data(&sf_bytes, &self_key, "evil@example.com", 1, &[self_cert], true, &rng);
        let self_xpi = build_stored_zip(&[
            payloads[0],
            ("META-INF/manifest.mf", &mf_bytes),
            ("META-INF/mozilla.sf", &sf_bytes),
            ("META-INF/mozilla.rsa", &self_rsa),
        ]);
        assert!(verify_mozilla_xpi(&self_xpi, Some("evil@example.com")).is_err());

        // 2. Intermediate lacking BasicConstraints CA:TRUE must be rejected even under a trusted root.
        let root_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let root_key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, root_pkcs8.as_ref(), &rng).unwrap();
        let root_cert = make_ec_cert_with_ca("Root", "Root", 1, &root_key, &root_key, true, &rng);

        let fake_im_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let fake_im_key =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, fake_im_pkcs8.as_ref(), &rng).unwrap();
        // End-entity cert (is_ca = false) attempting to issue another leaf cert!
        let fake_im_cert = make_ec_cert_with_ca("Leaf-Not-CA", "Root", 2, &fake_im_key, &root_key, false, &rng);

        let leaf_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let leaf_key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, leaf_pkcs8.as_ref(), &rng).unwrap();
        let leaf_cert = make_ec_cert_with_ca(
            "forged@example.com",
            "Leaf-Not-CA",
            3,
            &leaf_key,
            &fake_im_key,
            false,
            &rng,
        );

        let forged_rsa = make_pkcs7_signed_data(
            &sf_bytes,
            &leaf_key,
            "Leaf-Not-CA",
            3,
            &[leaf_cert, fake_im_cert],
            true,
            &rng,
        );
        let forged_xpi = build_stored_zip(&[
            payloads[0],
            ("META-INF/manifest.mf", &mf_bytes),
            ("META-INF/mozilla.sf", &sf_bytes),
            ("META-INF/mozilla.rsa", &forged_rsa),
        ]);
        assert!(
            verify_mozilla_xpi_with_roots(&forged_xpi, Some("forged@example.com"), &[&root_cert], &[]).is_err(),
            "non-CA intermediate certificate must not be permitted to sign add-on leaf certificates"
        );
    }

    #[test]
    fn upstream_signed_xpi_fixture_verifies_with_its_root_and_bmpstring_cn() {
        const FIXTURE_ROOT: &[u8] =
            include_bytes!("../../../../Libraries/LibWebView/Rust/src/web_extensions/testdata/root.der");
        const FIXTURE_XPI: &[u8] =
            include_bytes!("../../../../Libraries/LibWebView/Rust/src/web_extensions/testdata/signed.xpi");

        // Rejected against Mozilla's production AMO root CA.
        assert!(verify_mozilla_xpi(FIXTURE_XPI, Some("test@example.com")).is_err());

        // Accepted when anchored to the fixture's test root CA, decoding BMPString CN "test@example.com".
        let verified = verify_mozilla_xpi_with_roots(FIXTURE_XPI, Some("test@example.com"), &[FIXTURE_ROOT], &[])
            .expect("fixture XPI must verify against fixture root CA");
        assert_eq!(verified.signer_cn, "test@example.com");

        // Bundled AMO production root and intermediates must all parse cleanly as CA:TRUE X.509 certificates.
        let amo_root = parse_certificate(AMO_ROOT_CA_DER).expect("parse AMO root CA");
        assert!(amo_root.is_ca);
        for &im_der in AMO_INTERMEDIATE_CA_DERS {
            let im = parse_certificate(im_der).expect("parse AMO intermediate CA");
            assert!(im.is_ca);
            assert!(
                verify_with_cert(&amo_root, im.sig_alg_oid, None, im.tbs_full, im.sig_bits).is_ok(),
                "AMO intermediate CA must verify under AMO root CA"
            );
        }
    }

    #[test]
    fn tampered_payload_file_is_rejected() {
        let payloads: &[(&str, &[u8])] = &[("manifest.json", b"{}"), ("bg.js", b"good();")];
        let (_, mf, sf, rsa, root_der) = build_signed_xpi("addon@example.com", payloads, true, false);
        let tampered_zip = build_stored_zip(&[
            ("manifest.json", b"{}"),
            ("bg.js", b"evil();"),
            ("META-INF/manifest.mf", &mf),
            ("META-INF/mozilla.sf", &sf),
            ("META-INF/mozilla.rsa", &rsa),
        ]);
        let err =
            verify_mozilla_xpi_with_roots(&tampered_zip, Some("addon@example.com"), &[&root_der], &[]).unwrap_err();
        assert!(err.contains("mismatch"), "unexpected error: {err}");
    }

    #[test]
    fn extra_unlisted_file_is_rejected() {
        let payloads: &[(&str, &[u8])] = &[("manifest.json", b"{}")];
        let (_, mf, sf, rsa, root_der) = build_signed_xpi("addon@example.com", payloads, true, false);
        let extra_zip = build_stored_zip(&[
            ("manifest.json", b"{}"),
            ("injected.js", b"alert(1)"),
            ("META-INF/manifest.mf", &mf),
            ("META-INF/mozilla.sf", &sf),
            ("META-INF/mozilla.rsa", &rsa),
        ]);
        let err = verify_mozilla_xpi_with_roots(&extra_zip, Some("addon@example.com"), &[&root_der], &[]).unwrap_err();
        assert!(err.contains("not covered"), "unexpected error: {err}");
    }

    #[test]
    fn tampered_sf_or_bad_signature_or_missing_rsa_is_rejected() {
        let payloads: &[(&str, &[u8])] = &[("manifest.json", b"{}")];
        let (_, mf, mut sf, mut rsa, root_der) = build_signed_xpi("addon@example.com", payloads, true, false);

        // Missing mozilla.rsa
        let missing_rsa = build_stored_zip(&[
            ("manifest.json", b"{}"),
            ("META-INF/manifest.mf", &mf),
            ("META-INF/mozilla.sf", &sf),
        ]);
        assert!(verify_mozilla_xpi_with_roots(&missing_rsa, None, &[&root_der], &[]).is_err());

        // Corrupted signature byte at end of PKCS#7 blob
        let last = rsa.len() - 1;
        rsa[last] ^= 0xFF;
        let bad_sig = build_stored_zip(&[
            ("manifest.json", b"{}"),
            ("META-INF/manifest.mf", &mf),
            ("META-INF/mozilla.sf", &sf),
            ("META-INF/mozilla.rsa", &rsa),
        ]);
        assert!(verify_mozilla_xpi_with_roots(&bad_sig, None, &[&root_der], &[]).is_err());

        // Tampered .sf bytes
        rsa[last] ^= 0xFF;
        sf.extend_from_slice(b"X-Extra: 1\r\n");
        let bad_sf = build_stored_zip(&[
            ("manifest.json", b"{}"),
            ("META-INF/manifest.mf", &mf),
            ("META-INF/mozilla.sf", &sf),
            ("META-INF/mozilla.rsa", &rsa),
        ]);
        assert!(verify_mozilla_xpi_with_roots(&bad_sf, None, &[&root_der], &[]).is_err());
    }

    #[test]
    fn mismatched_addon_id_is_rejected_and_long_id_sha256_cn_accepted() {
        let payloads: &[(&str, &[u8])] = &[("manifest.json", b"{}")];
        let (zip, _, _, _, root_der) = build_signed_xpi("real@example.com", payloads, true, false);
        assert!(verify_mozilla_xpi_with_roots(&zip, Some("other@example.com"), &[&root_der], &[]).is_err());

        let long_id = "very-long-addon-identifier-exceeding-sixty-four-characters-for-sha256@example.com";
        let hash = Sha256::digest(long_id.as_bytes());
        let cn_hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        let (long_zip, _, _, _, long_root_der) = build_signed_xpi(&cn_hex, payloads, true, false);
        assert!(verify_mozilla_xpi_with_roots(&long_zip, Some(long_id), &[&long_root_der], &[]).is_ok());
    }
}
