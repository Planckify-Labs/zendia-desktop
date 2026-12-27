/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Cross-platform browser credential decryption for Chromium (`Login Data`) and Firefox/Zen (`key4.db` + `logins.json`).
//!
//! Chromium on Linux uses AES-128-CBC with a 16-byte IV of ASCII spaces (`0x20`), key derived via 1 round of
//! PBKDF2-HMAC-SHA1 over salt `"saltysalt"` from either `"peanuts"` (`v10`) or the desktop keyring secret (`v11`,
//! Secret Service / KWallet `"Chrome Safe Storage"` and per-browser equivalents). macOS (Keychain) and Windows
//! (DPAPI + AES-256-GCM) plug into [`ChromiumPasswordDecryptor`].
//!
//! Firefox and Zen store credentials in `logins.json` encrypted with a 3DES-CBC (or AES-CBC) key stored in NSS
//! `key4.db` (`metaData` + `nssPrivate`), wrapped with PBES2/PBKDF2-HMAC-SHA256/AES-256-CBC (Firefox 75+) or legacy
//! PBE-SHA1-3DES-CBC.

use crate::import::sqlite::SqliteDb;
use aes::{Aes128, Aes256};
use base64::Engine as _;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use des::TdesEde3;
use hmac::{Hmac, Mac};
use sha1::{Digest as _, Sha1};
use sha2::Sha256;
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::Path;

const CHROME_LINUX_SALT: &[u8] = b"saltysalt";
const CHROME_LINUX_PEANUTS: &[u8] = b"peanuts";
const CHROME_LINUX_IV: [u8; 16] = [0x20; 16];

/// Cross-platform interface for decrypting Chromium `Login Data` `password_value` blobs.
pub trait ChromiumPasswordDecryptor: Send + Sync {
    /// Decrypts a `password_value` blob from Chromium's `logins` table.
    ///
    /// `strip_domain_hash` should be true for Chromium schema version >= 24 (where Chrome prepends a 32-byte
    /// SHA-256 hash of the host domain inside the encrypted payload).
    fn decrypt(&self, blob: &[u8], strip_domain_hash: bool) -> Result<String, String>;
}

/// Keyring metadata for a Chromium-derived browser on Linux (and macOS).
#[derive(Clone, Debug)]
pub struct ChromiumKeyringSpec {
    /// Service/label name in Secret Service / KWallet / Keychain (e.g. `"Chrome Safe Storage"`).
    pub service_name: String,
    /// Secret Service `application` attribute (e.g. `"chrome"`, `"chromium"`, `"brave"`, `"microsoft-edge"`).
    pub application_id: String,
    /// KWallet folder name (e.g. `"Chrome Keys"`, `"Chromium Keys"`, `"Brave Keys"`).
    pub kwallet_folder: String,
}

impl ChromiumKeyringSpec {
    pub fn for_browser(key: &str) -> Self {
        match key {
            "chrome" | "chrome-beta" | "chrome-dev" => Self {
                service_name: "Chrome Safe Storage".to_string(),
                application_id: "chrome".to_string(),
                kwallet_folder: "Chrome Keys".to_string(),
            },
            "chromium" => Self {
                service_name: "Chromium Safe Storage".to_string(),
                application_id: "chromium".to_string(),
                kwallet_folder: "Chromium Keys".to_string(),
            },
            "brave" => Self {
                service_name: "Brave Safe Storage".to_string(),
                application_id: "brave".to_string(),
                kwallet_folder: "Brave Keys".to_string(),
            },
            "chromium-edge" | "edge" => Self {
                service_name: "Microsoft Edge Safe Storage".to_string(),
                application_id: "microsoft-edge".to_string(),
                kwallet_folder: "Microsoft Edge Keys".to_string(),
            },
            "opera" => Self {
                service_name: "Opera Safe Storage".to_string(),
                application_id: "opera".to_string(),
                kwallet_folder: "Opera Keys".to_string(),
            },
            "vivaldi" => Self {
                service_name: "Vivaldi Safe Storage".to_string(),
                application_id: "vivaldi".to_string(),
                kwallet_folder: "Vivaldi Keys".to_string(),
            },
            "arc" => Self {
                service_name: "Arc Safe Storage".to_string(),
                application_id: "arc".to_string(),
                kwallet_folder: "Arc Keys".to_string(),
            },
            "dia" => Self {
                service_name: "Dia Safe Storage".to_string(),
                application_id: "dia".to_string(),
                kwallet_folder: "Dia Keys".to_string(),
            },
            // Ardia names its key only in the macOS keychain. On Linux it asks for Chromium's.
            "ardia" => Self {
                service_name: "Ardia Safe Storage".to_string(),
                application_id: "chromium".to_string(),
                kwallet_folder: "Chromium Keys".to_string(),
            },
            _ => Self {
                service_name: "Chrome Safe Storage".to_string(),
                application_id: "chrome".to_string(),
                kwallet_folder: "Chrome Keys".to_string(),
            },
        }
    }
}

/// Linux Chromium password decryptor supporting `v10` (`"peanuts"`) and `v11` (Secret Service / KWallet / test key).
pub struct LinuxChromiumCrypto {
    v10_key: [u8; 16],
    v11_key: Option<[u8; 16]>,
}

impl LinuxChromiumCrypto {
    /// Creates a decryptor resolving the `v11` keyring password from `$ZENDIA_TEST_CHROME_KEY` (if set),
    /// otherwise querying Linux Secret Service or KWallet when available.
    pub fn for_browser(browser_key: &str) -> Self {
        let spec = ChromiumKeyringSpec::for_browser(browser_key);
        let v11_secret = resolve_linux_chromium_secret(&spec);
        Self::with_v11_secret(v11_secret.as_deref())
    }

    /// Creates a decryptor with an explicit optional `v11` passphrase (used by unit tests to avoid touching OS keyrings).
    pub fn with_v11_secret(v11_secret: Option<&[u8]>) -> Self {
        Self {
            v10_key: derive_chrome_linux_key(CHROME_LINUX_PEANUTS),
            v11_key: v11_secret.map(derive_chrome_linux_key),
        }
    }
}

impl ChromiumPasswordDecryptor for LinuxChromiumCrypto {
    fn decrypt(&self, blob: &[u8], strip_domain_hash: bool) -> Result<String, String> {
        if blob.is_empty() {
            return Ok(String::new());
        }
        if blob.len() > 3 && (&blob[..3] == b"v10" || &blob[..3] == b"v11") {
            let key = if &blob[..3] == b"v10" {
                self.v10_key
            } else {
                self.v11_key.ok_or_else(|| {
                    "v11 password requires the browser's Linux keyring secret (Secret Service / KWallet)".to_string()
                })?
            };
            let ciphertext = &blob[3..];
            let plain = aes128_cbc_decrypt(&key, &CHROME_LINUX_IV, ciphertext)?;
            return decode_chrome_plaintext(&plain, strip_domain_hash);
        }
        // Unencrypted plaintext fallback (very old profiles or basic storage).
        String::from_utf8(blob.to_vec()).map_err(|_| "unrecognized Chromium password blob format".to_string())
    }
}

/// Windows Chromium password decryptor supporting:
/// - `v10`/`v11` AES-256-GCM using the 32-byte key from `<User Data>/Local State` (`os_crypt.encrypted_key`, DPAPI-unwrapped)
/// - legacy pre-v80 raw DPAPI blobs (`CryptUnprotectData`)
/// - explicit diagnosis of Chrome 127+ `v20` App-Bound Encryption blobs
pub struct WindowsChromiumCrypto {
    gcm_key: Option<[u8; 32]>,
}

impl WindowsChromiumCrypto {
    /// Creates a decryptor loading the DPAPI-protected master key from `<user_data_dir>/Local State`
    /// (or `$ZENDIA_TEST_CHROME_GCM_KEY` in hex/base64 for automated tests).
    pub fn from_user_data_dir(user_data_dir: &Path) -> Self {
        let gcm_key = resolve_windows_chromium_gcm_key(user_data_dir);
        Self { gcm_key }
    }

    /// Creates a decryptor with an explicit optional 32-byte AES-256-GCM master key (useful in tests).
    pub fn with_gcm_key(gcm_key: Option<[u8; 32]>) -> Self {
        Self { gcm_key }
    }
}

impl ChromiumPasswordDecryptor for WindowsChromiumCrypto {
    fn decrypt(&self, blob: &[u8], strip_domain_hash: bool) -> Result<String, String> {
        if blob.is_empty() {
            return Ok(String::new());
        }
        if blob.len() >= 3 && &blob[..3] == b"v20" {
            return Err(
                "password uses Chrome App-Bound Encryption (v20), which Windows restricts to the originating browser"
                    .to_string(),
            );
        }
        if blob.len() > 3 && (&blob[..3] == b"v10" || &blob[..3] == b"v11") {
            let key = self
                .gcm_key
                .ok_or_else(|| "Windows Chromium Local State key could not be unwrapped via DPAPI".to_string())?;
            // Layout: 3-byte version ("v10"/"v11") + 12-byte GCM nonce + ciphertext + 16-byte GCM tag.
            if blob.len() < 3 + 12 + 16 {
                return Err("truncated Windows Chromium AES-256-GCM password blob".to_string());
            }
            let nonce = &blob[3..15];
            let ct_and_tag = &blob[15..];
            let plain = aes256_gcm_decrypt(&key, nonce, ct_and_tag)?;
            return decode_chrome_plaintext(&plain, strip_domain_hash);
        }

        // Legacy pre-v80 Windows DPAPI blobs start with the DPAPI header (01 00 00 00 D0 8C 9D DF).
        #[cfg(target_os = "windows")]
        {
            if let Ok(plain) = dpapi_unprotect(blob) {
                return decode_chrome_plaintext(&plain, strip_domain_hash);
            }
        }

        // Unencrypted plaintext fallback.
        String::from_utf8(blob.to_vec()).map_err(|_| "unrecognized Chromium password blob format".to_string())
    }
}

fn aes256_gcm_decrypt(key: &[u8; 32], nonce: &[u8], ciphertext_and_tag: &[u8]) -> Result<Vec<u8>, String> {
    use aes_gcm::aead::{Aead, KeyInit};
    use aes_gcm::{Aes256Gcm, Nonce};

    if nonce.len() != 12 {
        return Err("invalid AES-256-GCM nonce length".to_string());
    }
    let cipher = Aes256Gcm::new(key.into());
    cipher
        .decrypt(Nonce::from_slice(nonce), ciphertext_and_tag)
        .map_err(|_| "AES-256-GCM decryption or authentication tag check failed".to_string())
}

fn parse_test_gcm_key(raw: &str) -> Option<[u8; 32]> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = [0u8; 32];
        for i in 0..32 {
            out[i] = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16).ok()?;
        }
        return Some(out);
    }
    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(trimmed)
        && bytes.len() == 32
    {
        return bytes.try_into().ok();
    }
    None
}

fn resolve_windows_chromium_gcm_key(user_data_dir: &Path) -> Option<[u8; 32]> {
    if let Ok(override_key) = std::env::var("ZENDIA_TEST_CHROME_GCM_KEY")
        && let Some(key) = parse_test_gcm_key(&override_key)
    {
        return Some(key);
    }
    if std::env::var_os("ZENDIA_NO_OS_KEYRING").is_some() {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        let local_state_path = user_data_dir.join("Local State");
        let raw = std::fs::read_to_string(&local_state_path).ok()?;
        let json: serde_json::Value = serde_json::from_str(&raw).ok()?;
        let enc_b64 = json
            .get("os_crypt")
            .and_then(|c| c.get("encrypted_key"))
            .and_then(serde_json::Value::as_str)?;
        let decoded = base64::engine::general_purpose::STANDARD.decode(enc_b64.trim()).ok()?;
        let dpapi_blob = decoded.strip_prefix(b"DPAPI")?;
        let key_bytes = dpapi_unprotect(dpapi_blob).ok()?;
        key_bytes.try_into().ok()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = user_data_dir;
        None
    }
}

#[cfg(target_os = "windows")]
fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CryptUnprotectData};

    if ciphertext.is_empty() {
        return Err("empty DPAPI blob".to_string());
    }
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: ciphertext.len() as u32,
        pbData: ciphertext.as_ptr() as *mut u8,
    };
    let mut out_blob = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &in_blob,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut out_blob,
        )
    };
    if ok == 0 || out_blob.pbData.is_null() {
        return Err("DPAPI CryptUnprotectData failed".to_string());
    }
    let plain = unsafe { std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize) }.to_vec();
    unsafe {
        LocalFree(out_blob.pbData.cast());
    }
    Ok(plain)
}

/// Returns the platform [`ChromiumPasswordDecryptor`] for `browser_key` and `user_data_dir`.
pub fn platform_chromium_decryptor_for_dir(
    browser_key: &str,
    user_data_dir: &Path,
) -> Box<dyn ChromiumPasswordDecryptor> {
    #[cfg(target_os = "linux")]
    {
        let _ = user_data_dir;
        Box::new(LinuxChromiumCrypto::for_browser(browser_key))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = browser_key;
        Box::new(WindowsChromiumCrypto::from_user_data_dir(user_data_dir))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (browser_key, user_data_dir);
        Box::new(LinuxChromiumCrypto::with_v11_secret(None))
    }
}

/// Returns the platform [`ChromiumPasswordDecryptor`] for `browser_key`.
pub fn platform_chromium_decryptor(browser_key: &str) -> Box<dyn ChromiumPasswordDecryptor> {
    platform_chromium_decryptor_for_dir(browser_key, Path::new(""))
}

fn derive_chrome_linux_key(secret: &[u8]) -> [u8; 16] {
    let mut key = [0u8; 16];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA1,
        NonZeroU32::new(1).expect("1"),
        CHROME_LINUX_SALT,
        secret,
        &mut key,
    );
    key
}

fn aes128_cbc_decrypt(key: &[u8; 16], iv: &[u8; 16], ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    if ciphertext.is_empty() || !ciphertext.len().is_multiple_of(16) {
        return Err("invalid AES-128-CBC ciphertext length".to_string());
    }
    let mut buf = ciphertext.to_vec();
    let plain = cbc::Decryptor::<Aes128>::new(key.into(), iv.into())
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|_| "AES-128-CBC decryption or padding check failed".to_string())?;
    Ok(plain.to_vec())
}

fn decode_chrome_plaintext(plain: &[u8], strip_domain_hash: bool) -> Result<String, String> {
    if strip_domain_hash
        && plain.len() >= 32
        && let Ok(s) = std::str::from_utf8(&plain[32..])
    {
        return Ok(s.to_string());
    }
    if let Ok(s) = std::str::from_utf8(plain) {
        return Ok(s.to_string());
    }
    // Chromium v130+ sometimes prefixes a 32-byte SHA-256 domain hash even when meta version wasn't checked.
    if plain.len() >= 32
        && let Ok(s) = std::str::from_utf8(&plain[32..])
    {
        return Ok(s.to_string());
    }
    Err("decrypted Chromium password is not valid UTF-8".to_string())
}

fn resolve_linux_chromium_secret(spec: &ChromiumKeyringSpec) -> Option<Vec<u8>> {
    // Test override: keeps automated QA isolated from the user's real desktop keyring.
    if let Ok(override_key) = std::env::var("ZENDIA_TEST_CHROME_KEY")
        && !override_key.is_empty()
    {
        return Some(override_key.into_bytes());
    }
    if std::env::var_os("ZENDIA_NO_OS_KEYRING").is_some() {
        return None;
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(secret) = query_secret_service_chrome_key(spec) {
            return Some(secret);
        }
        if let Some(secret) = query_kwallet_chrome_key(spec) {
            return Some(secret);
        }
    }
    let _ = spec;
    None
}

#[cfg(target_os = "linux")]
fn query_secret_service_chrome_key(spec: &ChromiumKeyringSpec) -> Option<Vec<u8>> {
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    const BUS: &str = "org.freedesktop.secrets";
    const SERVICE: &str = "/org/freedesktop/secrets";
    type SecretTuple = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

    let conn = Connection::session().ok()?;
    let dbus = Proxy::new(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .ok()?;
    let has_owner: bool = dbus.call("NameHasOwner", &(BUS,)).ok()?;
    if !has_owner {
        return None;
    }
    let service = Proxy::new(&conn, BUS, SERVICE, "org.freedesktop.Secret.Service").ok()?;
    let (_, session): (OwnedValue, OwnedObjectPath) = service.call("OpenSession", &("plain", Value::from(""))).ok()?;

    // Try Chromium's exact libsecret v2 schema first, then fall back to application-only search.
    let searches = [
        HashMap::from([
            ("xdg:schema", "chrome_libsecret_os_crypt_password_v2"),
            ("application", spec.application_id.as_str()),
        ]),
        HashMap::from([("application", spec.application_id.as_str())]),
    ];
    for attrs in searches {
        let Ok((unlocked, _locked)): Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>), _> =
            service.call("SearchItems", &(attrs,))
        else {
            continue;
        };
        if let Some(item) = unlocked.into_iter().next() {
            let proxy = Proxy::new(&conn, BUS, item.as_str(), "org.freedesktop.Secret.Item").ok()?;
            if let Ok((_, _, value, _)) = proxy.call::<_, _, SecretTuple>("GetSecret", &(&session,))
                && !value.is_empty()
            {
                return Some(value);
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn query_kwallet_chrome_key(spec: &ChromiumKeyringSpec) -> Option<Vec<u8>> {
    use zbus::blocking::{Connection, Proxy};

    let conn = Connection::session().ok()?;
    let dbus = Proxy::new(
        &conn,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )
    .ok()?;

    for (bus, path, iface) in [
        ("org.kde.kwalletd6", "/modules/kwalletd6", "org.kde.KWallet"),
        ("org.kde.kwalletd5", "/modules/kwalletd5", "org.kde.KWallet"),
    ] {
        let has_owner: bool = dbus.call("NameHasOwner", &(bus,)).unwrap_or(false);
        if !has_owner {
            continue;
        }
        let proxy = Proxy::new(&conn, bus, path, iface).ok()?;
        let wallet: String = proxy.call("networkWallet", &()).ok()?;
        let handle: i32 = proxy.call("open", &(&wallet, 0_i64, "Zendia")).ok()?;
        if handle < 0 {
            continue;
        }
        let password: Result<String, _> = proxy.call(
            "readPassword",
            &(
                handle,
                spec.kwallet_folder.as_str(),
                spec.service_name.as_str(),
                "Zendia",
            ),
        );
        let _ = proxy.call::<_, _, i32>("close", &(handle, false, "Zendia"));
        if let Ok(pw) = password
            && !pw.is_empty()
        {
            return Some(pw.into_bytes());
        }
    }
    None
}

/// Helper used by tests to encrypt a Chromium Linux `v10` or `v11` password blob.
#[cfg(test)]
pub fn encrypt_chromium_linux_blob(prefix: &[u8; 3], secret: &[u8], plaintext: &[u8]) -> Vec<u8> {
    use cbc::cipher::BlockEncryptMut;
    let key = derive_chrome_linux_key(secret);
    let mut buf = vec![0u8; plaintext.len() + 16];
    buf[..plaintext.len()].copy_from_slice(plaintext);
    let ct = cbc::Encryptor::<Aes128>::new((&key).into(), (&CHROME_LINUX_IV).into())
        .encrypt_padded_mut::<Pkcs7>(&mut buf, plaintext.len())
        .expect("encrypt");
    let mut out = Vec::with_capacity(3 + ct.len());
    out.extend_from_slice(prefix);
    out.extend_from_slice(ct);
    out
}

// =====================================================================================================================
// Minimal ASN.1 DER reader + Firefox/Zen NSS key4.db + logins.json decryptor

/// Parsed ASN.1 DER TLV node.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DerNode<'a> {
    Sequence(Vec<DerNode<'a>>),
    OctetString(&'a [u8]),
    Oid(Vec<u32>),
    Integer(&'a [u8]),
    Other(u8, &'a [u8]),
}

fn parse_der(input: &[u8]) -> Result<(DerNode<'_>, &[u8]), String> {
    if input.len() < 2 {
        return Err("truncated DER input".to_string());
    }
    let tag = input[0];
    let (len, rest) = if input[1] & 0x80 == 0 {
        (input[1] as usize, &input[2..])
    } else {
        let count = (input[1] & 0x7f) as usize;
        if count == 0 || count > 4 || input.len() < 2 + count {
            return Err("invalid DER length".to_string());
        }
        let mut len = 0usize;
        for &b in &input[2..2 + count] {
            len = (len << 8) | (b as usize);
        }
        (len, &input[2 + count..])
    };
    if rest.len() < len {
        return Err("DER value exceeds buffer".to_string());
    }
    let (body, tail) = rest.split_at(len);
    let node = match tag {
        0x30 => {
            let mut items = Vec::new();
            let mut cur = body;
            while !cur.is_empty() {
                let (child, next) = parse_der(cur)?;
                items.push(child);
                cur = next;
            }
            DerNode::Sequence(items)
        }
        0x04 => DerNode::OctetString(body),
        0x06 => DerNode::Oid(decode_oid(body)?),
        0x02 => DerNode::Integer(body),
        other => DerNode::Other(other, body),
    };
    Ok((node, tail))
}

fn decode_oid(bytes: &[u8]) -> Result<Vec<u32>, String> {
    if bytes.is_empty() {
        return Err("empty OID".to_string());
    }
    let mut arcs = vec![(bytes[0] / 40) as u32, (bytes[0] % 40) as u32];
    let mut value = 0u32;
    for &b in &bytes[1..] {
        value = value.checked_shl(7).ok_or_else(|| "OID arc overflow".to_string())? | u32::from(b & 0x7f);
        if b & 0x80 == 0 {
            arcs.push(value);
            value = 0;
        }
    }
    Ok(arcs)
}

fn der_int_to_u32(bytes: &[u8]) -> Option<u32> {
    let trimmed = bytes.iter().skip_while(|&&b| b == 0).copied().collect::<Vec<_>>();
    if trimmed.len() > 4 {
        return None;
    }
    let mut out = 0u32;
    for b in trimmed {
        out = (out << 8) | u32::from(b);
    }
    Some(out)
}

const OID_PBES2: &[u32] = &[1, 2, 840, 113549, 1, 5, 13];
const OID_PBKDF2: &[u32] = &[1, 2, 840, 113549, 1, 5, 12];
const OID_HMAC_SHA256: &[u32] = &[1, 2, 840, 113549, 2, 9];
const OID_HMAC_SHA1: &[u32] = &[1, 2, 840, 113549, 2, 7];
const OID_AES256_CBC: &[u32] = &[2, 16, 840, 1, 101, 3, 4, 1, 42];
const OID_DES_EDE3_CBC: &[u32] = &[1, 2, 840, 113549, 3, 7];
const OID_NSS_PBE_SHA1_3DES: &[u32] = &[1, 2, 840, 113549, 1, 12, 5, 1, 3];

/// Decrypts an NSS `key4.db` PBE-wrapped DER blob (used for both `metaData.item2` and `nssPrivate.a11`).
fn decrypt_nss_pbe(global_salt: &[u8], master_password: &[u8], der_blob: &[u8]) -> Result<Vec<u8>, String> {
    let (root, _) = parse_der(der_blob)?;
    let DerNode::Sequence(top) = root else {
        return Err("NSS PBE envelope is not a SEQUENCE".to_string());
    };
    if top.len() < 2 {
        return Err("NSS PBE envelope missing elements".to_string());
    }
    let DerNode::Sequence(alg_seq) = &top[0] else {
        return Err("NSS PBE algorithm is not a SEQUENCE".to_string());
    };
    let DerNode::OctetString(ciphertext) = &top[1] else {
        return Err("NSS PBE ciphertext is not an OCTET STRING".to_string());
    };
    let Some(DerNode::Oid(oid)) = alg_seq.first() else {
        return Err("NSS PBE algorithm OID missing".to_string());
    };

    if oid.as_slice() == OID_PBES2 {
        // SEQUENCE { OID pbes2, SEQUENCE { SEQUENCE { OID pbkdf2, SEQUENCE { salt, iters, keyLen?, prf? } }, SEQUENCE { OID aes256-cbc, OCTET STRING iv } } }
        let Some(DerNode::Sequence(pbes2_params)) = alg_seq.get(1) else {
            return Err("PBES2 params missing".to_string());
        };
        if pbes2_params.len() < 2 {
            return Err("PBES2 params incomplete".to_string());
        }
        let DerNode::Sequence(kdf_seq) = &pbes2_params[0] else {
            return Err("PBES2 KDF not a SEQUENCE".to_string());
        };
        let DerNode::Sequence(enc_seq) = &pbes2_params[1] else {
            return Err("PBES2 cipher not a SEQUENCE".to_string());
        };
        let Some(DerNode::Oid(kdf_oid)) = kdf_seq.first() else {
            return Err("PBKDF2 OID missing".to_string());
        };
        if kdf_oid.as_slice() != OID_PBKDF2 {
            return Err(format!("unsupported PBES2 KDF OID {kdf_oid:?}"));
        }
        let Some(DerNode::Sequence(pbkdf2_params)) = kdf_seq.get(1) else {
            return Err("PBKDF2 params missing".to_string());
        };
        let Some(DerNode::OctetString(entry_salt)) = pbkdf2_params.first() else {
            return Err("PBKDF2 salt missing".to_string());
        };
        const MAX_NSS_PBKDF2_ITERATIONS: u32 = 10_000_000;
        const MAX_NSS_PBKDF2_KEY_LEN: usize = 64;

        let Some(DerNode::Integer(iter_bytes)) = pbkdf2_params.get(1) else {
            return Err("PBKDF2 iterations missing".to_string());
        };
        let iterations = der_int_to_u32(iter_bytes)
            .filter(|&n| (1..=MAX_NSS_PBKDF2_ITERATIONS).contains(&n))
            .ok_or_else(|| "invalid or excessive NSS PBKDF2 iteration count".to_string())?;

        let mut key_len = 32usize;
        let mut use_sha1 = false;
        for node in pbkdf2_params.iter().skip(2) {
            match node {
                DerNode::Integer(len_bytes) => {
                    let n = der_int_to_u32(len_bytes)
                        .map(|n| n as usize)
                        .filter(|&n| (1..=MAX_NSS_PBKDF2_KEY_LEN).contains(&n))
                        .ok_or_else(|| "invalid or excessive NSS PBKDF2 key length".to_string())?;
                    key_len = n;
                }
                DerNode::Sequence(prf_seq) => {
                    if let Some(DerNode::Oid(prf_oid)) = prf_seq.first() {
                        if prf_oid.as_slice() == OID_HMAC_SHA1 {
                            use_sha1 = true;
                        } else if prf_oid.as_slice() != OID_HMAC_SHA256 {
                            return Err(format!("unsupported PBKDF2 PRF OID {prf_oid:?}"));
                        }
                    }
                }
                _ => {}
            }
        }

        // NSS hashes global_salt || master_password with SHA-1 before feeding into PBKDF2.
        let mut hp = Sha1::new();
        hp.update(global_salt);
        hp.update(master_password);
        let hp_digest = hp.finalize();

        let mut derived = vec![0u8; key_len];
        let prf = if use_sha1 {
            ring::pbkdf2::PBKDF2_HMAC_SHA1
        } else {
            ring::pbkdf2::PBKDF2_HMAC_SHA256
        };
        ring::pbkdf2::derive(
            prf,
            NonZeroU32::new(iterations).expect("iterations > 0"),
            entry_salt,
            &hp_digest,
            &mut derived,
        );

        let Some(DerNode::Oid(enc_oid)) = enc_seq.first() else {
            return Err("PBES2 cipher OID missing".to_string());
        };
        let Some(DerNode::OctetString(iv_raw)) = enc_seq.get(1) else {
            return Err("PBES2 cipher IV missing".to_string());
        };

        if enc_oid.as_slice() == OID_AES256_CBC && derived.len() == 32 {
            // Firefox NSS stores a 14-byte IV prefixed with DER octet-string header `0x04, 0x0e` (or a direct 16-byte IV).
            let iv: [u8; 16] = if iv_raw.len() == 16 {
                (*iv_raw).try_into().expect("16")
            } else if iv_raw.len() == 14 {
                let mut v = [0u8; 16];
                v[0] = 0x04;
                v[1] = 0x0e;
                v[2..].copy_from_slice(iv_raw);
                v
            } else {
                return Err(format!("unexpected AES-256-CBC IV length {}", iv_raw.len()));
            };
            let key: [u8; 32] = derived.try_into().expect("32");
            let mut buf = ciphertext.to_vec();
            let plain = cbc::Decryptor::<Aes256>::new((&key).into(), (&iv).into())
                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                .map_err(|_| "NSS PBES2 AES-256-CBC decryption failed".to_string())?;
            return Ok(plain.to_vec());
        }
        return Err(format!("unsupported PBES2 cipher OID {enc_oid:?}"));
    }

    if oid.as_slice() == OID_NSS_PBE_SHA1_3DES {
        // Legacy NSS PBE-SHA1-3DES-CBC.
        let Some(DerNode::Sequence(params)) = alg_seq.get(1) else {
            return Err("legacy NSS PBE params missing".to_string());
        };
        let Some(DerNode::OctetString(entry_salt)) = params.first() else {
            return Err("legacy NSS PBE salt missing".to_string());
        };
        let mut hp = Sha1::new();
        hp.update(global_salt);
        hp.update(master_password);
        let hp_digest = hp.finalize();

        let mut chp = Sha1::new();
        chp.update(hp_digest);
        chp.update(entry_salt);
        let chp_digest = chp.finalize();

        let mut pes = entry_salt.to_vec();
        if pes.len() < 20 {
            pes.resize(20, 0);
        }
        let mut k1_mac = <Hmac<Sha1>>::new_from_slice(&chp_digest).map_err(|_| "hmac key")?;
        k1_mac.update(&pes);
        k1_mac.update(entry_salt);
        let k1 = k1_mac.finalize().into_bytes();

        let mut tk_mac = <Hmac<Sha1>>::new_from_slice(&chp_digest).map_err(|_| "hmac key")?;
        tk_mac.update(&pes);
        let tk = tk_mac.finalize().into_bytes();

        let mut k2_mac = <Hmac<Sha1>>::new_from_slice(&chp_digest).map_err(|_| "hmac key")?;
        k2_mac.update(&tk);
        k2_mac.update(entry_salt);
        let k2 = k2_mac.finalize().into_bytes();

        let mut k = Vec::with_capacity(40);
        k.extend_from_slice(&k1);
        k.extend_from_slice(&k2);
        let key: [u8; 24] = k[0..24].try_into().expect("24");
        let iv: [u8; 8] = k[32..40].try_into().expect("8");
        let mut buf = ciphertext.to_vec();
        let plain = cbc::Decryptor::<TdesEde3>::new((&key).into(), (&iv).into())
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .map_err(|_| "legacy NSS 3DES-CBC decryption failed".to_string())?;
        return Ok(plain.to_vec());
    }

    Err(format!("unsupported NSS PBE OID {oid:?}"))
}

/// Decrypted NSS `key4.db` key ring ready to open `logins.json` fields.
pub struct FirefoxKey4Decryptor {
    keys_by_id: HashMap<Vec<u8>, Vec<u8>>,
    default_key: Option<Vec<u8>>,
}

impl FirefoxKey4Decryptor {
    /// Opens `<profile>/key4.db` with an optional primary password (empty string `""` for standard Firefox profiles).
    pub fn open(key4_path: &Path, master_password: &str) -> Result<Self, String> {
        let db = SqliteDb::open_snapshot(key4_path)?;
        let meta_rows = db.query("SELECT item1, item2 FROM metaData WHERE id = 'password' LIMIT 1")?;
        let Some(meta_row) = meta_rows.first() else {
            return Err("key4.db has no password metadata row".to_string());
        };
        let global_salt = meta_row
            .first()
            .and_then(|v| v.as_bytes())
            .ok_or_else(|| "key4.db item1 missing".to_string())?;
        let item2 = meta_row
            .get(1)
            .and_then(|v| v.as_bytes())
            .ok_or_else(|| "key4.db item2 missing".to_string())?;

        let check = decrypt_nss_pbe(global_salt, master_password.as_bytes(), item2)
            .map_err(|_| "Firefox/Zen profile appears to be locked by a Primary Password".to_string())?;
        if !check.starts_with(b"password-check") {
            return Err("Firefox/Zen profile is locked by a Primary Password".to_string());
        }

        let private_rows = db.query("SELECT a11, a102 FROM nssPrivate WHERE a11 IS NOT NULL")?;
        let mut keys_by_id = HashMap::new();
        let mut default_key = None;
        for row in private_rows {
            let Some(a11) = row.first().and_then(|v| v.as_bytes()) else {
                continue;
            };
            let key_id = row.get(1).and_then(|v| v.as_bytes()).map(|b| b.to_vec());
            if let Ok(raw_key) = decrypt_nss_pbe(global_salt, master_password.as_bytes(), a11) {
                if default_key.is_none() {
                    default_key = Some(raw_key.clone());
                }
                if let Some(id) = key_id {
                    keys_by_id.insert(id, raw_key);
                }
            }
        }
        if default_key.is_none() {
            return Err("key4.db contained no decryptable private key".to_string());
        }
        Ok(Self {
            keys_by_id,
            default_key,
        })
    }

    /// Decrypts one base64-encoded `encryptedUsername` or `encryptedPassword` field from Firefox's `logins.json`.
    pub fn decrypt_login_field(&self, b64_der: &str) -> Result<String, String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64_der.trim())
            .map_err(|_| "login field is not valid base64".to_string())?;
        let (root, _) = parse_der(&bytes)?;
        let DerNode::Sequence(parts) = root else {
            return Err("login field DER is not a SEQUENCE".to_string());
        };
        if parts.len() < 3 {
            return Err("login field DER incomplete".to_string());
        }
        let DerNode::OctetString(key_id) = &parts[0] else {
            return Err("login field key_id missing".to_string());
        };
        let DerNode::Sequence(alg) = &parts[1] else {
            return Err("login field algorithm missing".to_string());
        };
        let DerNode::OctetString(ciphertext) = &parts[2] else {
            return Err("login field ciphertext missing".to_string());
        };

        let key = self
            .keys_by_id
            .get(*key_id)
            .or(self.default_key.as_ref())
            .ok_or_else(|| "matching NSS key not found in key4.db".to_string())?;

        let Some(DerNode::Oid(alg_oid)) = alg.first() else {
            return Err("login field cipher OID missing".to_string());
        };
        let Some(DerNode::OctetString(iv)) = alg.get(1) else {
            return Err("login field IV missing".to_string());
        };

        let plain = if alg_oid.as_slice() == OID_DES_EDE3_CBC && key.len() >= 24 && iv.len() == 8 {
            let k: [u8; 24] = key[..24].try_into().expect("24");
            let iv8: [u8; 8] = (*iv).try_into().expect("8");
            let mut buf = ciphertext.to_vec();
            cbc::Decryptor::<TdesEde3>::new((&k).into(), (&iv8).into())
                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                .map_err(|_| "Firefox 3DES-CBC login decryption failed".to_string())?
                .to_vec()
        } else if alg_oid.as_slice() == OID_AES256_CBC && key.len() >= 32 && iv.len() == 16 {
            let k: [u8; 32] = key[..32].try_into().expect("32");
            let iv16: [u8; 16] = (*iv).try_into().expect("16");
            let mut buf = ciphertext.to_vec();
            cbc::Decryptor::<Aes256>::new((&k).into(), (&iv16).into())
                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                .map_err(|_| "Firefox AES-256-CBC login decryption failed".to_string())?
                .to_vec()
        } else {
            return Err(format!("unsupported Firefox login cipher OID {alg_oid:?}"));
        };

        String::from_utf8(plain).map_err(|_| "decrypted Firefox login field is not UTF-8".to_string())
    }
}

/// Checks if `sha2` crate is linked cleanly (used by callers/tests that verify domain hashes).
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_linux_v10_and_v11_round_trip_with_and_without_domain_hash() {
        let v10_blob = encrypt_chromium_linux_blob(b"v10", CHROME_LINUX_PEANUTS, b"hunter2!");
        let v11_blob = encrypt_chromium_linux_blob(b"v11", b"test-secret-key", b"s3cr3t-v11");

        // Chromium v130+ format: 32-byte SHA-256 host hash prepended inside the encrypted payload.
        let mut prefixed = sha256_bytes(b"example.com").to_vec();
        prefixed.extend_from_slice(b"modern-pw");
        let v11_modern = encrypt_chromium_linux_blob(b"v11", b"test-secret-key", &prefixed);

        let dec = LinuxChromiumCrypto::with_v11_secret(Some(b"test-secret-key"));
        assert_eq!(dec.decrypt(&v10_blob, false).unwrap(), "hunter2!");
        assert_eq!(dec.decrypt(&v11_blob, false).unwrap(), "s3cr3t-v11");
        assert_eq!(dec.decrypt(&v11_modern, true).unwrap(), "modern-pw");

        // Without v11 key, v10 still works while v11 fails cleanly.
        let v10_only = LinuxChromiumCrypto::with_v11_secret(None);
        assert_eq!(v10_only.decrypt(&v10_blob, false).unwrap(), "hunter2!");
        assert!(v10_only.decrypt(&v11_blob, false).is_err());
    }

    #[test]
    fn chromium_windows_v10_aes_gcm_and_v20_detection() {
        use aes_gcm::aead::{Aead, KeyInit};
        use aes_gcm::{Aes256Gcm, Nonce};

        let key = [0x42u8; 32];
        let nonce = [0x11u8; 12];
        let cipher = Aes256Gcm::new((&key).into());

        let ct = cipher
            .encrypt(Nonce::from_slice(&nonce), b"win-secret!".as_ref())
            .unwrap();
        let mut v10_blob = Vec::new();
        v10_blob.extend_from_slice(b"v10");
        v10_blob.extend_from_slice(&nonce);
        v10_blob.extend_from_slice(&ct);

        let mut prefixed = sha256_bytes(b"login.example.com").to_vec();
        prefixed.extend_from_slice(b"win-v130-pw");
        let ct_prefixed = cipher.encrypt(Nonce::from_slice(&nonce), prefixed.as_slice()).unwrap();
        let mut v10_prefixed = Vec::new();
        v10_prefixed.extend_from_slice(b"v10");
        v10_prefixed.extend_from_slice(&nonce);
        v10_prefixed.extend_from_slice(&ct_prefixed);

        let dec = WindowsChromiumCrypto::with_gcm_key(Some(key));
        assert_eq!(dec.decrypt(&v10_blob, false).unwrap(), "win-secret!");
        assert_eq!(dec.decrypt(&v10_prefixed, true).unwrap(), "win-v130-pw");

        let mut v20_blob = b"v20".to_vec();
        v20_blob.extend_from_slice(&[0u8; 32]);
        let err = dec.decrypt(&v20_blob, false).unwrap_err();
        assert!(err.contains("App-Bound Encryption"), "unexpected error: {err}");
    }

    #[test]
    fn nss_pbes2_rejects_excessive_pbkdf2_iterations_and_key_len() {
        fn tlv(tag: u8, val: &[u8]) -> Vec<u8> {
            let mut out = vec![tag, val.len() as u8];
            out.extend_from_slice(val);
            out
        }
        fn oid_tlv(arcs: &[u32]) -> Vec<u8> {
            let mut body = vec![(arcs[0] * 40 + arcs[1]) as u8];
            for &arc in &arcs[2..] {
                let mut chunks = vec![(arc & 0x7f) as u8];
                let mut rest = arc >> 7;
                while rest > 0 {
                    chunks.push(((rest & 0x7f) as u8) | 0x80);
                    rest >>= 7;
                }
                chunks.reverse();
                body.extend_from_slice(&chunks);
            }
            tlv(0x06, &body)
        }
        // Build ASN.1 PBES2 item with 0x7FFF_FFFF PBKDF2 iterations -> must reject immediately without hanging.
        let pbkdf2_params = tlv(
            0x30,
            &[
                tlv(0x04, b"salt1234"),
                tlv(0x02, &[0x7F, 0xFF, 0xFF, 0xFF]),
                tlv(0x02, &[32]),
            ]
            .concat(),
        );
        let kdf_alg = tlv(0x30, &[oid_tlv(OID_PBKDF2), pbkdf2_params].concat());
        let enc_alg = tlv(0x30, &[oid_tlv(OID_AES256_CBC), tlv(0x04, &[0u8; 16])].concat());
        let pbes2_alg = tlv(
            0x30,
            &[oid_tlv(OID_PBES2), tlv(0x30, &[kdf_alg, enc_alg].concat())].concat(),
        );
        let outer = tlv(0x30, &[pbes2_alg, tlv(0x04, &[0u8; 16])].concat());
        let err = decrypt_nss_pbe(b"globalsalt", b"", &outer).unwrap_err();
        assert!(err.contains("iteration"), "unexpected error: {err}");

        // Build ASN.1 PBES2 item with 1024-byte keyLength -> must reject immediately without allocating.
        let bad_keylen_params = tlv(
            0x30,
            &[tlv(0x04, b"salt1234"), tlv(0x02, &[1]), tlv(0x02, &[0x04, 0x00])].concat(),
        );
        let kdf_alg2 = tlv(0x30, &[oid_tlv(OID_PBKDF2), bad_keylen_params].concat());
        let enc_alg2 = tlv(0x30, &[oid_tlv(OID_AES256_CBC), tlv(0x04, &[0u8; 16])].concat());
        let pbes2_alg2 = tlv(
            0x30,
            &[oid_tlv(OID_PBES2), tlv(0x30, &[kdf_alg2, enc_alg2].concat())].concat(),
        );
        let outer2 = tlv(0x30, &[pbes2_alg2, tlv(0x04, &[0u8; 16])].concat());
        let err2 = decrypt_nss_pbe(b"globalsalt", b"", &outer2).unwrap_err();
        assert!(err2.contains("key length"), "unexpected error: {err2}");
    }
}
