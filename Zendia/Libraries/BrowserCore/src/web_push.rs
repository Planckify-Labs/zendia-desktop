/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web Push (`PushManager.subscribe()`): the keys of a subscription and the decryption of the messages a site sends
//! to it, as RFC 8291 has them (`aes128gcm`, RFC 8188). The push service (Mozilla's autopush, as Firefox uses) carries
//! the messages; this reads them.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// The keys of a subscription: the user agent's P-256 key pair and the authentication secret the site encrypts with.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubscriptionKeys {
    /// The private key's scalar, base64url.
    pub private_key: String,
    /// The public key, uncompressed (65 bytes), base64url: the subscription's `p256dh`.
    pub public_key: String,
    /// 16 random bytes, base64url: the subscription's `auth`.
    pub auth: String,
}

impl std::fmt::Debug for SubscriptionKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriptionKeys")
            .field("public_key", &self.public_key)
            .finish_non_exhaustive()
    }
}

impl SubscriptionKeys {
    /// New keys for a subscription.
    pub fn generate() -> Self {
        use p256::elliptic_curve::sec1::ToEncodedPoint as _;
        let secret = p256::SecretKey::random(&mut p256::elliptic_curve::rand_core::OsRng);
        let public = secret.public_key().to_encoded_point(false);
        let mut auth = [0u8; 16];
        use p256::elliptic_curve::rand_core::RngCore as _;
        p256::elliptic_curve::rand_core::OsRng.fill_bytes(&mut auth);
        Self {
            private_key: URL_SAFE_NO_PAD.encode(secret.to_bytes()),
            public_key: URL_SAFE_NO_PAD.encode(public.as_bytes()),
            auth: URL_SAFE_NO_PAD.encode(auth),
        }
    }
}

/// Why a message could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecryptError {
    Malformed(&'static str),
    BadKeys,
    Unauthentic,
}

fn decode(text: &str) -> Result<Vec<u8>, DecryptError> {
    URL_SAFE_NO_PAD
        .decode(text.trim_end_matches('='))
        .map_err(|_| DecryptError::BadKeys)
}

fn hkdf(salt: &[u8], ikm: &[u8], info: &[u8], length: usize) -> Vec<u8> {
    let hk = hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), ikm);
    let mut out = vec![0u8; length];
    hk.expand(info, &mut out).expect("a short HKDF output");
    out
}

/// Decrypts a push message's body, `Content-Encoding: aes128gcm` (RFC 8291, section 3.4; RFC 8188).
pub fn decrypt_aes128gcm(body: &[u8], keys: &SubscriptionKeys) -> Result<Vec<u8>, DecryptError> {
    use aes_gcm::aead::{Aead as _, KeyInit as _};

    // The header: salt (16), record size (4), key id length (1), key id (the sender's public key).
    if body.len() < 21 {
        return Err(DecryptError::Malformed("short header"));
    }
    let salt = &body[..16];
    let record_size = u32::from_be_bytes([body[16], body[17], body[18], body[19]]) as usize;
    let id_length = body[20] as usize;
    if record_size < 18 || body.len() < 21 + id_length {
        return Err(DecryptError::Malformed("bad header"));
    }
    let sender_public = &body[21..21 + id_length];
    let ciphertext = &body[21 + id_length..];

    // RFC 8291, 3.3: the shared secret, then the input keying material.
    let ua_secret = p256::SecretKey::from_slice(&decode(&keys.private_key)?).map_err(|_| DecryptError::BadKeys)?;
    let ua_public = decode(&keys.public_key)?;
    let auth = decode(&keys.auth)?;
    let sender = p256::PublicKey::from_sec1_bytes(sender_public).map_err(|_| DecryptError::Malformed("sender key"))?;
    let shared = p256::ecdh::diffie_hellman(ua_secret.to_nonzero_scalar(), sender.as_affine());
    let mut key_info = b"WebPush: info\0".to_vec();
    key_info.extend_from_slice(&ua_public);
    key_info.extend_from_slice(sender_public);
    let ikm = hkdf(&auth, shared.raw_secret_bytes().as_slice(), &key_info, 32);

    // RFC 8188, 2.2 and 2.3: the content encryption key and the nonce.
    let cek = hkdf(salt, &ikm, b"Content-Encoding: aes128gcm\0", 16);
    let base_nonce = hkdf(salt, &ikm, b"Content-Encoding: nonce\0", 12);
    let cipher = aes_gcm::Aes128Gcm::new_from_slice(&cek).map_err(|_| DecryptError::BadKeys)?;

    let mut plaintext = Vec::new();
    let records: Vec<&[u8]> = ciphertext.chunks(record_size).collect();
    for (sequence, record) in records.iter().enumerate() {
        let mut nonce = base_nonce.clone();
        let sequence_bytes = (sequence as u64).to_be_bytes();
        for (index, byte) in sequence_bytes.iter().enumerate() {
            nonce[4 + index] ^= byte;
        }
        let decrypted = cipher
            .decrypt(aes_gcm::Nonce::from_slice(&nonce), *record)
            .map_err(|_| DecryptError::Unauthentic)?;
        // The padding: the data, then a delimiter (2 in the last record, 1 in the others), then zeros.
        let delimiter_at = decrypted
            .iter()
            .rposition(|byte| *byte != 0)
            .ok_or(DecryptError::Malformed("no delimiter"))?;
        let last = sequence + 1 == records.len();
        let expected = if last { 2 } else { 1 };
        if decrypted[delimiter_at] != expected {
            return Err(DecryptError::Malformed("bad delimiter"));
        }
        plaintext.extend_from_slice(&decrypted[..delimiter_at]);
    }
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8291, appendix A.
    #[test]
    fn rfc8291_example_decrypts() {
        let keys = SubscriptionKeys {
            private_key: "q1dXpw3UpT5VOmu_cf_v6ih07Aems3njxI-JWgLcM94".to_string(),
            public_key: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4"
                .to_string(),
            auth: "BTBZMqHH6r4Tts7J_aSIgg".to_string(),
        };
        let body = URL_SAFE_NO_PAD
            .decode(
                "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8w\
EqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN",
            )
            .unwrap();
        let plaintext = decrypt_aes128gcm(&body, &keys).unwrap();
        assert_eq!(plaintext, b"When I grow up, I want to be a watermelon");
        let mut tampered = body.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert_eq!(decrypt_aes128gcm(&tampered, &keys), Err(DecryptError::Unauthentic));
    }

    #[test]
    fn generated_keys_have_the_web_push_sizes() {
        let keys = SubscriptionKeys::generate();
        assert_eq!(URL_SAFE_NO_PAD.decode(&keys.public_key).unwrap().len(), 65);
        assert_eq!(URL_SAFE_NO_PAD.decode(&keys.auth).unwrap().len(), 16);
        assert_eq!(URL_SAFE_NO_PAD.decode(&keys.private_key).unwrap().len(), 32);
    }
}
