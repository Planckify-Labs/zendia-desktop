/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Pure-Rust cryptographic primitives matching Firefox Accounts (FxA), Sync 1.5, RFC 7518 JWE (`ECDH-ES` + `A256GCM`),
//! RFC 8291/8188 Web Push (`aes128gcm`) for Send Tab / Close Tab, and Zen Spaces canonical JSON digests.

use aes::Aes256;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes128Gcm, Aes256Gcm, Nonce};
use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use cbc::cipher::{BlockDecryptMut, BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use p256::elliptic_curve::sec1::{FromEncodedPoint, ToEncodedPoint};
use p256::{EncodedPoint, PublicKey, SecretKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use url::Url;

type Aes256CbcEnc = cbc::Encryptor<Aes256>;
type Aes256CbcDec = cbc::Decryptor<Aes256>;
type HmacSha256 = Hmac<Sha256>;

/// Fills an array of `N` cryptographically random bytes from the OS CSPRNG.
pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).map_err(|e| anyhow!("CSPRNG failure: {e}"))?;
    Ok(buf)
}

/// Generates a 12-character URL-safe Sync 1.5 GUID.
pub fn random_sync_guid() -> Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(random_bytes::<9>()?))
}

/// Generates a PKCE `(code_verifier, code_challenge)` pair (S256, 32 random bytes base64url unpadded).
pub fn generate_pkce() -> Result<(String, String)> {
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes::<32>()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok((verifier, challenge))
}

/// Computes `base64(SHA-256(input))` used by Firefox for `lastSignedInUserIdHash`.
pub fn sha256_base64(input: &[u8]) -> String {
    STANDARD.encode(Sha256::digest(input))
}

/// Derives FxA Hawk credentials `(token_id_hex, req_hmac_key)` from a hex-encoded `sessionToken`.
/// Matches `FxAccountsClient.sys.mjs` (`identity.mozilla.com/picl/v1/sessionToken`).
pub fn derive_fxa_session_hawk(session_token_hex: &str) -> Result<HawkCredentials> {
    let token_bytes = hex::decode(session_token_hex.trim()).context("invalid hex sessionToken")?;
    let hk = Hkdf::<Sha256>::new(None, &token_bytes);
    let mut okm = [0u8; 64];
    hk.expand(b"identity.mozilla.com/picl/v1/sessionToken", &mut okm)
        .map_err(|e| anyhow!("HKDF expand failed: {e}"))?;
    Ok(HawkCredentials {
        id: hex::encode(&okm[..32]),
        key: okm[32..64].to_vec(),
    })
}

/// Credentials used to sign HTTP requests with Hawk (HMAC-SHA256).
#[derive(Clone, Debug)]
pub struct HawkCredentials {
    pub id: String,
    pub key: Vec<u8>,
}

impl HawkCredentials {
    pub fn from_ascii_key(id: impl Into<String>, key: impl AsRef<[u8]>) -> Self {
        Self {
            id: id.into(),
            key: key.as_ref().to_vec(),
        }
    }

    /// Generates a `Hawk id="...", ts="...", nonce="...", [hash="...", ]mac="..."` Authorization header value.
    pub fn authorization_header(
        &self,
        method: &str,
        url: &Url,
        payload: Option<(&[u8], &str)>,
        timestamp_secs: u64,
        nonce_override: Option<&str>,
    ) -> Result<String> {
        let nonce = match nonce_override {
            Some(n) => n.to_string(),
            None => URL_SAFE_NO_PAD.encode(random_bytes::<6>()?),
        };
        let method_upper = method.to_ascii_uppercase();
        let mut resource = url.path().to_string();
        if resource.is_empty() {
            resource.push('/');
        }
        if let Some(q) = url.query() {
            resource.push('?');
            resource.push_str(q);
        }
        let host = url
            .host_str()
            .ok_or_else(|| anyhow!("URL missing host: {url}"))?
            .to_ascii_lowercase();
        let port = url.port_or_known_default().unwrap_or(443);

        let payload_hash = payload.map(|(bytes, content_type)| {
            let ct = content_type
                .split(';')
                .next()
                .unwrap_or(content_type)
                .trim()
                .to_ascii_lowercase();
            let mut hasher = Sha256::new();
            hasher.update(b"hawk.1.payload\n");
            hasher.update(ct.as_bytes());
            hasher.update(b"\n");
            hasher.update(bytes);
            hasher.update(b"\n");
            STANDARD.encode(hasher.finalize())
        });

        let hash_line = payload_hash.as_deref().unwrap_or("");
        let normalized = format!(
            "hawk.1.header\n{timestamp_secs}\n{nonce}\n{method_upper}\n{resource}\n{host}\n{port}\n{hash_line}\n\n"
        );
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.key).map_err(|e| anyhow!("HMAC key error: {e}"))?;
        mac.update(normalized.as_bytes());
        let mac_b64 = STANDARD.encode(mac.finalize().into_bytes());

        Ok(match payload_hash {
            Some(hash) => format!(
                "Hawk id=\"{}\", ts=\"{timestamp_secs}\", nonce=\"{nonce}\", hash=\"{hash}\", mac=\"{mac_b64}\"",
                self.id
            ),
            None => format!(
                "Hawk id=\"{}\", ts=\"{timestamp_secs}\", nonce=\"{nonce}\", mac=\"{mac_b64}\"",
                self.id
            ),
        })
    }
}

// =====================================================================================================================
// Ephemeral ECDH P-256 + RFC 7518 JWE (ECDH-ES + A256GCM) for FxA `keys_jwk` / `keys_jwe`

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct EcPublicJwk {
    pub kty: String,
    pub crv: String,
    pub x: String,
    pub y: String,
}

#[derive(Clone)]
pub struct EphemeralP256KeyPair {
    secret: SecretKey,
}

impl EphemeralP256KeyPair {
    pub fn generate() -> Result<Self> {
        for _ in 0..16 {
            let bytes = random_bytes::<32>()?;
            if let Ok(secret) = SecretKey::from_slice(&bytes) {
                return Ok(Self { secret });
            }
        }
        bail!("failed to generate P-256 secret key")
    }

    pub fn from_secret_bytes(bytes: &[u8]) -> Result<Self> {
        let secret = SecretKey::from_slice(bytes).map_err(|e| anyhow!("invalid P-256 secret key: {e}"))?;
        Ok(Self { secret })
    }

    pub fn secret_bytes(&self) -> Vec<u8> {
        self.secret.to_bytes().to_vec()
    }

    pub fn public_uncompressed_bytes(&self) -> Vec<u8> {
        self.secret.public_key().to_encoded_point(false).as_bytes().to_vec()
    }

    pub fn public_jwk(&self) -> Result<EcPublicJwk> {
        let pt = self.secret.public_key().to_encoded_point(false);
        let x = pt.x().ok_or_else(|| anyhow!("missing P-256 X coordinate"))?;
        let y = pt.y().ok_or_else(|| anyhow!("missing P-256 Y coordinate"))?;
        Ok(EcPublicJwk {
            kty: "EC".to_string(),
            crv: "P-256".to_string(),
            x: URL_SAFE_NO_PAD.encode(x.as_slice()),
            y: URL_SAFE_NO_PAD.encode(y.as_slice()),
        })
    }

    /// Encodes the public JWK for the FxA OAuth `keys_jwk` query parameter.
    pub fn keys_jwk_param(&self) -> Result<String> {
        let jwk = self.public_jwk()?;
        let json = serde_json::to_string(&jwk)?;
        Ok(URL_SAFE_NO_PAD.encode(json.as_bytes()))
    }

    /// Decrypts a compact JWE (`alg: "ECDH-ES"`, `enc: "A256GCM"`) sent by FxA in `keys_jwe`.
    pub fn decrypt_jwe(&self, compact_jwe: &str) -> Result<Vec<u8>> {
        let parts: Vec<&str> = compact_jwe.split('.').collect();
        if parts.len() != 5 {
            bail!("expected 5-part compact JWE, got {} parts", parts.len());
        }
        let (protected_b64, encrypted_key_b64, iv_b64, ciphertext_b64, tag_b64) =
            (parts[0], parts[1], parts[2], parts[3], parts[4]);
        if !encrypted_key_b64.is_empty() {
            bail!("ECDH-ES JWE must have empty encrypted key");
        }
        let header_bytes = URL_SAFE_NO_PAD
            .decode(protected_b64)
            .context("invalid JWE protected header base64url")?;
        let header: JweProtectedHeader =
            serde_json::from_slice(&header_bytes).context("invalid JWE protected header JSON")?;
        if header.alg != "ECDH-ES" || header.enc != "A256GCM" {
            bail!(
                "unsupported JWE alg/enc: {}/{} (expected ECDH-ES/A256GCM)",
                header.alg,
                header.enc
            );
        }
        let peer_pub = public_key_from_jwk(&header.epk)?;
        let shared = p256::ecdh::diffie_hellman(self.secret.to_nonzero_scalar(), peer_pub.as_affine());
        let apu = header
            .apu
            .as_deref()
            .map(|s| URL_SAFE_NO_PAD.decode(s))
            .transpose()
            .context("invalid JWE apu")?
            .unwrap_or_default();
        let apv = header
            .apv
            .as_deref()
            .map(|s| URL_SAFE_NO_PAD.decode(s))
            .transpose()
            .context("invalid JWE apv")?
            .unwrap_or_default();
        let cek = concat_kdf_sha256(shared.raw_secret_bytes().as_slice(), header.enc.as_bytes(), &apu, &apv);

        let iv = URL_SAFE_NO_PAD.decode(iv_b64).context("invalid JWE IV")?;
        if iv.len() != 12 {
            bail!("JWE A256GCM IV must be 12 bytes, got {}", iv.len());
        }
        let mut ct_and_tag = URL_SAFE_NO_PAD
            .decode(ciphertext_b64)
            .context("invalid JWE ciphertext")?;
        let tag = URL_SAFE_NO_PAD.decode(tag_b64).context("invalid JWE tag")?;
        if tag.len() != 16 {
            bail!("JWE A256GCM tag must be 16 bytes, got {}", tag.len());
        }
        ct_and_tag.extend_from_slice(&tag);

        let cipher = Aes256Gcm::new_from_slice(&cek).map_err(|e| anyhow!("AES-256-GCM init: {e}"))?;
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&iv),
                Payload {
                    msg: &ct_and_tag,
                    aad: protected_b64.as_bytes(),
                },
            )
            .map_err(|_| anyhow!("JWE authentication/decryption failed"))?;
        Ok(plaintext)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct JweProtectedHeader {
    alg: String,
    enc: String,
    epk: EcPublicJwk,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    apu: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    apv: Option<String>,
}

fn public_key_from_jwk(jwk: &EcPublicJwk) -> Result<PublicKey> {
    if jwk.kty != "EC" || jwk.crv != "P-256" {
        bail!("unsupported JWK kty/crv: {}/{}", jwk.kty, jwk.crv);
    }
    let x = URL_SAFE_NO_PAD.decode(&jwk.x).context("invalid JWK x")?;
    let y = URL_SAFE_NO_PAD.decode(&jwk.y).context("invalid JWK y")?;
    if x.len() != 32 || y.len() != 32 {
        bail!("P-256 JWK coordinates must be 32 bytes");
    }
    let mut sec1 = Vec::with_capacity(65);
    sec1.push(0x04);
    sec1.extend_from_slice(&x);
    sec1.extend_from_slice(&y);
    public_key_from_uncompressed(&sec1)
}

fn public_key_from_uncompressed(sec1: &[u8]) -> Result<PublicKey> {
    let point = EncodedPoint::from_bytes(sec1).map_err(|e| anyhow!("invalid SEC1 point: {e}"))?;
    Option::<PublicKey>::from(PublicKey::from_encoded_point(&point))
        .ok_or_else(|| anyhow!("point is not on P-256 curve"))
}

/// RFC 7518 §4.6.2 Concat KDF (single round, 256-bit CEK for `A256GCM`).
fn concat_kdf_sha256(z: &[u8], alg_id: &[u8], apu: &[u8], apv: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(1u32.to_be_bytes());
    hasher.update(z);
    hasher.update((alg_id.len() as u32).to_be_bytes());
    hasher.update(alg_id);
    hasher.update((apu.len() as u32).to_be_bytes());
    hasher.update(apu);
    hasher.update((apv.len() as u32).to_be_bytes());
    hasher.update(apv);
    hasher.update(256u32.to_be_bytes());
    hasher.finalize().into()
}

/// Encrypts `plaintext` to `recipient_jwk` as a compact JWE (`ECDH-ES` + `A256GCM`). Used in tests and verification.
#[cfg(test)]
pub fn encrypt_jwe_ecdh_es_a256gcm(recipient_jwk: &EcPublicJwk, plaintext: &[u8]) -> Result<String> {
    let ephemeral = EphemeralP256KeyPair::generate()?;
    let peer_pub = public_key_from_jwk(recipient_jwk)?;
    let shared = p256::ecdh::diffie_hellman(ephemeral.secret.to_nonzero_scalar(), peer_pub.as_affine());
    let cek = concat_kdf_sha256(shared.raw_secret_bytes().as_slice(), b"A256GCM", &[], &[]);

    let header = JweProtectedHeader {
        alg: "ECDH-ES".to_string(),
        enc: "A256GCM".to_string(),
        epk: ephemeral.public_jwk()?,
        apu: None,
        apv: None,
    };
    let protected_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header)?);
    let iv = random_bytes::<12>()?;
    let cipher = Aes256Gcm::new_from_slice(&cek).map_err(|e| anyhow!("AES-256-GCM init: {e}"))?;
    let ct_and_tag = cipher
        .encrypt(
            Nonce::from_slice(&iv),
            Payload {
                msg: plaintext,
                aad: protected_b64.as_bytes(),
            },
        )
        .map_err(|_| anyhow!("JWE encryption failed"))?;
    let split = ct_and_tag.len() - 16;
    let (ct, tag) = ct_and_tag.split_at(split);
    Ok(format!(
        "{protected_b64}..{}.{}.{}",
        URL_SAFE_NO_PAD.encode(iv),
        URL_SAFE_NO_PAD.encode(ct),
        URL_SAFE_NO_PAD.encode(tag)
    ))
}

// =====================================================================================================================
// Sync 1.5 KeyBundle & BSO CryptoWrapper (AES-256-CBC + HMAC-SHA256)

/// 64-byte Sync 1.5 key bundle (`enc_key[0..32]` + `hmac_key[32..64]`), matching `sync15::KeyBundle`.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyBundle {
    enc_key: [u8; 32],
    hmac_key: [u8; 32],
}

impl std::fmt::Debug for KeyBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyBundle").finish_non_exhaustive()
    }
}

/// Wire payload stored inside a Sync 1.5 BSO's `payload` JSON string (`CryptoWrapper`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedBsoPayload {
    pub ciphertext: String,
    #[serde(rename = "IV")]
    pub iv: String,
    pub hmac: String,
}

impl KeyBundle {
    pub fn new_random() -> Result<Self> {
        Ok(Self {
            enc_key: random_bytes::<32>()?,
            hmac_key: random_bytes::<32>()?,
        })
    }

    /// Parses the 64-byte base64url `k` field of the FxA `oldsync` scoped key (`sync15::KeyBundle::from_ksync_base64`).
    pub fn from_ksync_base64url(ksync_b64url: &str) -> Result<Self> {
        let bytes = URL_SAFE_NO_PAD
            .decode(ksync_b64url)
            .context("invalid base64url kSync")?;
        if bytes.len() != 64 {
            bail!("expected 64-byte kSync key, got {} bytes", bytes.len());
        }
        let mut enc_key = [0u8; 32];
        let mut hmac_key = [0u8; 32];
        enc_key.copy_from_slice(&bytes[0..32]);
        hmac_key.copy_from_slice(&bytes[32..64]);
        Ok(Self { enc_key, hmac_key })
    }

    pub fn from_base64_pair(enc_b64: &str, hmac_b64: &str) -> Result<Self> {
        let enc = STANDARD.decode(enc_b64).context("invalid enc_key base64")?;
        let hmac = STANDARD.decode(hmac_b64).context("invalid hmac_key base64")?;
        if enc.len() != 32 || hmac.len() != 32 {
            bail!("Sync KeyBundle keys must be 32 bytes each");
        }
        let mut enc_key = [0u8; 32];
        let mut hmac_key = [0u8; 32];
        enc_key.copy_from_slice(&enc);
        hmac_key.copy_from_slice(&hmac);
        Ok(Self { enc_key, hmac_key })
    }

    pub fn to_base64_pair(&self) -> [String; 2] {
        [STANDARD.encode(self.enc_key), STANDARD.encode(self.hmac_key)]
    }

    /// Encrypts UTF-8 JSON cleartext using Sync 1.5 `CryptoWrapper` (AES-256-CBC PKCS#7 + HMAC-SHA256 over ASCII base64
    /// ciphertext).
    pub fn encrypt_cleartext(&self, cleartext: &str) -> Result<EncryptedBsoPayload> {
        let iv = random_bytes::<16>()?;
        let ct =
            Aes256CbcEnc::new(&self.enc_key.into(), &iv.into()).encrypt_padded_vec_mut::<Pkcs7>(cleartext.as_bytes());
        let ciphertext = STANDARD.encode(ct);
        let hmac_hex = self.compute_hmac_hex(ciphertext.as_bytes())?;
        Ok(EncryptedBsoPayload {
            ciphertext,
            iv: STANDARD.encode(iv),
            hmac: hmac_hex,
        })
    }

    /// Verifies the HMAC in constant time and decrypts a Sync 1.5 `CryptoWrapper` payload to UTF-8 JSON cleartext.
    pub fn decrypt_cleartext(&self, payload: &EncryptedBsoPayload) -> Result<String> {
        let expected = hex::decode(payload.hmac.trim()).context("invalid BSO hmac hex")?;
        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.hmac_key).map_err(|e| anyhow!("HMAC init failed: {e}"))?;
        mac.update(payload.ciphertext.as_bytes());
        mac.verify_slice(&expected)
            .map_err(|_| anyhow!("BSO HMAC verification failed"))?;

        let iv = STANDARD.decode(payload.iv.trim()).context("invalid BSO IV base64")?;
        if iv.len() != 16 {
            bail!("BSO IV must be 16 bytes, got {}", iv.len());
        }
        let ct = STANDARD
            .decode(payload.ciphertext.trim())
            .context("invalid BSO ciphertext base64")?;
        let mut iv_arr = [0u8; 16];
        iv_arr.copy_from_slice(&iv);
        let plain = Aes256CbcDec::new(&self.enc_key.into(), &iv_arr.into())
            .decrypt_padded_vec_mut::<Pkcs7>(&ct)
            .map_err(|_| anyhow!("BSO AES-256-CBC decryption/unpadding failed"))?;
        String::from_utf8(plain).context("decrypted BSO cleartext is not valid UTF-8")
    }

    fn compute_hmac_hex(&self, ciphertext_b64_ascii: &[u8]) -> Result<String> {
        let mut mac =
            <HmacSha256 as Mac>::new_from_slice(&self.hmac_key).map_err(|e| anyhow!("HMAC init failed: {e}"))?;
        mac.update(ciphertext_b64_ascii);
        Ok(hex::encode(mac.finalize().into_bytes()))
    }
}

/// Converts an FxA `oldsync` scoped key `kid` (`"<timestamp>-<b64url_fingerprint>"`) into the lowercase hex
/// fingerprint used inside `availableCommands` encrypted bundles (`FxAccountsCommands.sys.mjs` `kidAsHex`).
pub fn oldsync_kid_as_hex(kid: &str) -> Result<String> {
    let (_, fp_b64url) = kid
        .split_once('-')
        .ok_or_else(|| anyhow!("invalid oldsync kid format: {kid}"))?;
    let bytes = URL_SAFE_NO_PAD
        .decode(fp_b64url)
        .context("invalid base64url fingerprint in oldsync kid")?;
    Ok(hex::encode(bytes))
}

// =====================================================================================================================
// RFC 8291 + RFC 8188 Web Push `aes128gcm` for FxA Send Tab (`open-uri`) & Close Tab (`close-uri/v1`)

/// Persisted key material for one FxA E2E device command (`open-uri` or `close-uri/v1`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCommandKeyPair {
    /// Private P-256 scalar (32 bytes, base64url unpadded).
    pub private_key: String,
    /// Public P-256 uncompressed SEC1 point (65 bytes, base64url unpadded).
    pub public_key: String,
    /// 16-byte Web Push auth secret (base64url unpadded).
    pub auth_secret: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCommandPublicBundle {
    #[serde(rename = "publicKey")]
    pub public_key: String,
    #[serde(rename = "authSecret")]
    pub auth_secret: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptedCommandPublicBundle {
    pub kid: String,
    #[serde(rename = "IV")]
    pub iv: String,
    pub hmac: String,
    pub ciphertext: String,
}

impl DeviceCommandKeyPair {
    pub fn generate() -> Result<Self> {
        let kp = EphemeralP256KeyPair::generate()?;
        let auth_secret = random_bytes::<16>()?;
        Ok(Self {
            private_key: URL_SAFE_NO_PAD.encode(kp.secret_bytes()),
            public_key: URL_SAFE_NO_PAD.encode(kp.public_uncompressed_bytes()),
            auth_secret: URL_SAFE_NO_PAD.encode(auth_secret),
        })
    }

    pub fn public_bundle(&self) -> DeviceCommandPublicBundle {
        DeviceCommandPublicBundle {
            public_key: self.public_key.clone(),
            auth_secret: self.auth_secret.clone(),
        }
    }

    /// Encrypts the public bundle with the account's `oldsync` `KeyBundle` for `POST /account/device`
    /// `availableCommands`.
    pub fn encrypt_public_bundle_for_fxa(&self, oldsync_key: &KeyBundle, oldsync_kid: &str) -> Result<String> {
        let cleartext = serde_json::to_string(&self.public_bundle())?;
        let wrapped = oldsync_key.encrypt_cleartext(&cleartext)?;
        let out = EncryptedCommandPublicBundle {
            kid: oldsync_kid_as_hex(oldsync_kid)?,
            iv: wrapped.iv,
            hmac: wrapped.hmac,
            ciphertext: wrapped.ciphertext,
        };
        Ok(serde_json::to_string(&out)?)
    }

    /// Decrypts a remote device's `availableCommands[cmd]` JSON string using `oldsync`.
    pub fn decrypt_remote_public_bundle(
        encrypted_json: &str,
        oldsync_key: &KeyBundle,
        expected_oldsync_kid: &str,
    ) -> Result<DeviceCommandPublicBundle> {
        let env: EncryptedCommandPublicBundle =
            serde_json::from_str(encrypted_json).context("invalid availableCommands bundle JSON")?;
        let expected_kid_hex = oldsync_kid_as_hex(expected_oldsync_kid)?;
        if env.kid != expected_kid_hex {
            bail!(
                "device command key kid mismatch (got {}, expected {})",
                env.kid,
                expected_kid_hex
            );
        }
        let cleartext = oldsync_key.decrypt_cleartext(&EncryptedBsoPayload {
            ciphertext: env.ciphertext,
            iv: env.iv,
            hmac: env.hmac,
        })?;
        serde_json::from_str(&cleartext).context("invalid decrypted device command public bundle")
    }

    /// Encrypts a device command plaintext using RFC 8291 / RFC 8188 `aes128gcm`, returning base64url unpadded bytes.
    pub fn encrypt_command_payload(recipient: &DeviceCommandPublicBundle, plaintext: &[u8]) -> Result<String> {
        let ua_pub_bytes = URL_SAFE_NO_PAD
            .decode(&recipient.public_key)
            .context("invalid recipient publicKey")?;
        let auth_secret = URL_SAFE_NO_PAD
            .decode(&recipient.auth_secret)
            .context("invalid recipient authSecret")?;
        if ua_pub_bytes.len() != 65 || auth_secret.len() != 16 {
            bail!("invalid Web Push recipient key lengths");
        }
        let ua_pub = public_key_from_uncompressed(&ua_pub_bytes)?;
        let as_kp = EphemeralP256KeyPair::generate()?;
        let as_pub_bytes = as_kp.public_uncompressed_bytes();
        let salt = random_bytes::<16>()?;

        let shared = p256::ecdh::diffie_hellman(as_kp.secret.to_nonzero_scalar(), ua_pub.as_affine());
        let (cek, nonce) = derive_webpush_aes128gcm_keys(
            shared.raw_secret_bytes().as_slice(),
            &auth_secret,
            &ua_pub_bytes,
            &as_pub_bytes,
            &salt,
        )?;

        let mut padded = Vec::with_capacity(plaintext.len() + 1);
        padded.extend_from_slice(plaintext);
        padded.push(0x02); // Final record delimiter per RFC 8188.

        let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|e| anyhow!("AES-128-GCM init: {e}"))?;
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), padded.as_slice())
            .map_err(|_| anyhow!("Web Push aes128gcm encryption failed"))?;

        let mut out = Vec::with_capacity(16 + 4 + 1 + 65 + ciphertext.len());
        out.extend_from_slice(&salt);
        out.extend_from_slice(&4096u32.to_be_bytes());
        out.push(as_pub_bytes.len() as u8);
        out.extend_from_slice(&as_pub_bytes);
        out.extend_from_slice(&ciphertext);
        Ok(URL_SAFE_NO_PAD.encode(out))
    }

    /// Decrypts a base64url unpadded RFC 8291 `aes128gcm` device command payload addressed to this device.
    pub fn decrypt_command_payload(&self, encrypted_b64url: &str) -> Result<Vec<u8>> {
        let raw = URL_SAFE_NO_PAD
            .decode(encrypted_b64url.trim())
            .context("invalid base64url command payload")?;
        if raw.len() < 16 + 4 + 1 + 65 + 17 {
            bail!("aes128gcm payload too short");
        }
        let salt = &raw[0..16];
        let _rs = u32::from_be_bytes(raw[16..20].try_into().unwrap());
        let id_len = raw[20] as usize;
        if id_len != 65 || raw.len() < 21 + id_len + 17 {
            bail!("invalid aes128gcm sender key length: {id_len}");
        }
        let as_pub_bytes = &raw[21..21 + id_len];
        let ciphertext = &raw[21 + id_len..];

        let priv_bytes = URL_SAFE_NO_PAD
            .decode(&self.private_key)
            .context("invalid local private_key")?;
        let ua_pub_bytes = URL_SAFE_NO_PAD
            .decode(&self.public_key)
            .context("invalid local public_key")?;
        let auth_secret = URL_SAFE_NO_PAD
            .decode(&self.auth_secret)
            .context("invalid local auth_secret")?;

        let ua_kp = EphemeralP256KeyPair::from_secret_bytes(&priv_bytes)?;
        let as_pub = public_key_from_uncompressed(as_pub_bytes)?;
        let shared = p256::ecdh::diffie_hellman(ua_kp.secret.to_nonzero_scalar(), as_pub.as_affine());
        let (cek, nonce) = derive_webpush_aes128gcm_keys(
            shared.raw_secret_bytes().as_slice(),
            &auth_secret,
            &ua_pub_bytes,
            as_pub_bytes,
            salt,
        )?;

        let cipher = Aes128Gcm::new_from_slice(&cek).map_err(|e| anyhow!("AES-128-GCM init: {e}"))?;
        let mut plain = cipher
            .decrypt(Nonce::from_slice(&nonce), ciphertext)
            .map_err(|_| anyhow!("Web Push aes128gcm decryption failed"))?;
        while plain.last() == Some(&0x00) {
            plain.pop();
        }
        if plain.pop() != Some(0x02) {
            bail!("missing RFC 8188 final record delimiter (0x02)");
        }
        Ok(plain)
    }
}

fn derive_webpush_aes128gcm_keys(
    ecdh_secret: &[u8],
    auth_secret: &[u8],
    ua_pub: &[u8],
    as_pub: &[u8],
    salt: &[u8],
) -> Result<([u8; 16], [u8; 12])> {
    let hk1 = Hkdf::<Sha256>::new(Some(auth_secret), ecdh_secret);
    let mut key_info = Vec::with_capacity(14 + ua_pub.len() + as_pub.len());
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(ua_pub);
    key_info.extend_from_slice(as_pub);
    let mut ikm = [0u8; 32];
    hk1.expand(&key_info, &mut ikm)
        .map_err(|e| anyhow!("WebPush HKDF ikm: {e}"))?;

    let hk2 = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut cek = [0u8; 16];
    hk2.expand(b"Content-Encoding: aes128gcm\0", &mut cek)
        .map_err(|e| anyhow!("WebPush HKDF cek: {e}"))?;
    let mut nonce = [0u8; 12];
    hk2.expand(b"Content-Encoding: nonce\0", &mut nonce)
        .map_err(|e| anyhow!("WebPush HKDF nonce: {e}"))?;
    Ok((cek, nonce))
}

// =====================================================================================================================
// Zen Spaces Sync canonical JSON and SHA-256 base64 digest (`ZenSpacesSyncModel.sys.mjs`)

/// Recursively sorts all object keys lexicographically so JSON serialization is deterministic across JS and Rust.
pub fn sorted_json_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut sorted: BTreeMap<&str, serde_json::Value> = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k.as_str(), sorted_json_value(v));
            }
            let mut out = serde_json::Map::new();
            for (k, v) in sorted {
                out.insert(k.to_string(), v);
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(items.iter().map(sorted_json_value).collect()),
        other => other.clone(),
    }
}

/// Canonical compact JSON with lexicographically sorted object keys, matching `ZenSpacesSyncModel.canonicalJSON`.
pub fn canonical_json(value: &serde_json::Value) -> String {
    serde_json::to_string(&sorted_json_value(value)).unwrap_or_else(|_| "null".to_string())
}

/// SHA-256 standard-base64 digest over `canonical_json({ "kind": kind, "data": data })`, matching
/// `ZenSpacesSyncModel.recordDigest`.
pub fn zen_record_digest(kind: &str, data: &serde_json::Value) -> String {
    let wrapped = serde_json::json!({
        "data": data,
        "kind": kind,
    });
    let canonical = canonical_json(&wrapped);
    STANDARD.encode(Sha256::digest(canonical.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bso_encrypt_decrypt_roundtrip_and_tamper_rejected() {
        let key = KeyBundle::new_random().unwrap();
        let cleartext = r#"{"id":"abc123456789","title":"Zendia"}"#;
        let enc = key.encrypt_cleartext(cleartext).unwrap();
        assert_eq!(key.decrypt_cleartext(&enc).unwrap(), cleartext);

        let mut tampered = enc.clone();
        tampered.ciphertext.push('A');
        assert!(key.decrypt_cleartext(&tampered).is_err());
    }

    #[test]
    fn jwe_ecdh_es_a256gcm_roundtrip() {
        let recipient = EphemeralP256KeyPair::generate().unwrap();
        let jwk = recipient.public_jwk().unwrap();
        let scoped_json = br#"{"https://identity.mozilla.com/apps/oldsync":{"kid":"123-abc","k":"test","kty":"oct"}}"#;
        let compact = encrypt_jwe_ecdh_es_a256gcm(&jwk, scoped_json).unwrap();
        let decrypted = recipient.decrypt_jwe(&compact).unwrap();
        assert_eq!(decrypted, scoped_json);
    }

    #[test]
    fn webpush_aes128gcm_command_roundtrip() {
        let receiver = DeviceCommandKeyPair::generate().unwrap();
        let oldsync = KeyBundle::new_random().unwrap();
        let kid = format!("1700000000000-{}", URL_SAFE_NO_PAD.encode([7u8; 16]));
        let enc_bundle = receiver.encrypt_public_bundle_for_fxa(&oldsync, &kid).unwrap();
        let dec_bundle = DeviceCommandKeyPair::decrypt_remote_public_bundle(&enc_bundle, &oldsync, &kid).unwrap();
        assert_eq!(dec_bundle, receiver.public_bundle());

        let msg = br#"{"flowID":"1","streamID":"2","entries":[{"title":"Example","url":"https://example.com"}]}"#;
        let wire = DeviceCommandKeyPair::encrypt_command_payload(&dec_bundle, msg).unwrap();
        let plain = receiver.decrypt_command_payload(&wire).unwrap();
        assert_eq!(plain, msg);
    }

    #[test]
    fn hawk_header_contains_expected_fields() {
        let creds = derive_fxa_session_hawk(&"ab".repeat(32)).unwrap();
        assert_eq!(creds.id.len(), 64);
        let url = Url::parse("https://api.accounts.firefox.com/v1/account/devices?filterIdle=1").unwrap();
        let h = creds
            .authorization_header(
                "POST",
                &url,
                Some((b"{}", "application/json")),
                1_700_000_000,
                Some("n1"),
            )
            .unwrap();
        assert!(h.starts_with("Hawk id=\""));
        assert!(h.contains("ts=\"1700000000\""));
        assert!(h.contains("nonce=\"n1\""));
        assert!(h.contains("hash=\""));
        assert!(h.contains("mac=\""));
    }

    #[test]
    fn zen_canonical_json_sorts_nested_keys_deterministically() {
        let a = serde_json::json!({"b": 1, "a": {"z": true, "m": [2, 1]}});
        let b = serde_json::json!({"a": {"m": [2, 1], "z": true}, "b": 1});
        assert_eq!(canonical_json(&a), canonical_json(&b));
        assert_eq!(zen_record_digest("space", &a), zen_record_digest("space", &b));
    }
}
