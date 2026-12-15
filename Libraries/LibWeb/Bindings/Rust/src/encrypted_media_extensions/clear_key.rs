/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: The Clear Key key system's CDM (https://w3c.github.io/encrypted-media/#clear-key): the key ids of
//! initialization data, the license request it sends, and the keys of the license (a JSON Web Key Set) it takes.

use crate::push::{base64url_decode, base64url_encode};

pub(crate) type KeyId = [u8; 16];

// https://w3c.github.io/encrypted-media/#clear-key-key-system
// The Common SystemID, under which Clear Key data is carried.
const COMMON_SYSTEM_ID: [u8; 16] = [
    0x10, 0x77, 0xef, 0xec, 0xc0, 0xb2, 0x4d, 0x02, 0xac, 0xe3, 0x3c, 0x1e, 0x52, 0xe2, 0xfb, 0x4b,
];

fn key_id_from(bytes: &[u8]) -> Option<KeyId> {
    bytes.try_into().ok()
}

/// The key ids of the initialization data, or None if it isn't valid initialization data of the type.
pub(crate) fn key_ids_of_initialization_data(init_data_type: &str, init_data: &[u8]) -> Option<Vec<KeyId>> {
    match init_data_type {
        // https://w3c.github.io/encrypted-media/format-registry/initdata/keyids.html
        "keyids" => {
            let json: serde_json::Value = serde_json::from_slice(init_data).ok()?;
            let kids = json.get("kids")?.as_array()?;
            let mut key_ids = Vec::new();
            for kid in kids {
                key_ids.push(key_id_from(&base64url_decode(kid.as_str()?)?)?);
            }
            (!key_ids.is_empty()).then_some(key_ids)
        }
        // https://w3c.github.io/encrypted-media/format-registry/initdata/cenc.html: one or more 'pssh' boxes, whose
        // version 1 boxes list key ids; Clear Key reads those of the Common SystemID box, or any.
        "cenc" => {
            let mut key_ids = Vec::new();
            let mut common_key_ids = Vec::new();
            let mut position = 0;
            while position + 8 <= init_data.len() {
                let size = u32::from_be_bytes(init_data[position..position + 4].try_into().ok()?) as usize;
                if size < 32 || position + size > init_data.len() || &init_data[position + 4..position + 8] != b"pssh" {
                    return None;
                }
                let r#box = &init_data[position..position + size];
                let version = r#box[8];
                let system_id = &r#box[12..28];
                if version == 1 && r#box.len() >= 32 {
                    let count = u32::from_be_bytes(r#box[28..32].try_into().ok()?) as usize;
                    if 32 + count * 16 > r#box.len() {
                        return None;
                    }
                    for index in 0..count {
                        let key_id = key_id_from(&r#box[32 + index * 16..48 + index * 16])?;
                        if system_id == COMMON_SYSTEM_ID {
                            common_key_ids.push(key_id);
                        }
                        key_ids.push(key_id);
                    }
                }
                position += size;
            }
            if position != init_data.len() {
                return None;
            }
            let chosen = if common_key_ids.is_empty() {
                key_ids
            } else {
                common_key_ids
            };
            let mut unique: Vec<KeyId> = Vec::new();
            for key_id in chosen {
                if !unique.contains(&key_id) {
                    unique.push(key_id);
                }
            }
            (!unique.is_empty()).then_some(unique)
        }
        // https://w3c.github.io/encrypted-media/format-registry/initdata/webm.html: the key id itself.
        "webm" => Some(vec![key_id_from(init_data)?]),
        _ => None,
    }
}

/// The license request a Clear Key session sends for the key ids: {"kids": [...], "type": "temporary"}.
pub(crate) fn license_request(key_ids: &[KeyId]) -> Vec<u8> {
    let kids: Vec<String> = key_ids.iter().map(|key_id| base64url_encode(key_id)).collect();
    serde_json::json!({ "kids": kids, "type": "temporary" })
        .to_string()
        .into_bytes()
}

/// The keys of a Clear Key license, a JSON Web Key Set of symmetric keys, or None if it isn't one.
/// https://w3c.github.io/encrypted-media/#clear-key-license-format
pub(crate) fn keys_of_license(response: &[u8]) -> Option<Vec<(KeyId, Vec<u8>)>> {
    let json: serde_json::Value = serde_json::from_slice(response).ok()?;
    let keys = json.get("keys")?.as_array()?;
    let mut result = Vec::new();
    for key in keys {
        if key.get("kty").and_then(serde_json::Value::as_str) != Some("oct") {
            return None;
        }
        let key_id = key_id_from(&base64url_decode(key.get("kid")?.as_str()?)?)?;
        let value = base64url_decode(key.get("k")?.as_str()?)?;
        if value.len() != 16 {
            return None;
        }
        result.push((key_id, value));
    }
    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyids_and_license() {
        let init = br#"{"kids":["AAECAwQFBgcICQoLDA0ODw"]}"#;
        let key_ids = key_ids_of_initialization_data("keyids", init).unwrap();
        assert_eq!(key_ids, vec![[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]]);
        let request: serde_json::Value = serde_json::from_slice(&license_request(&key_ids)).unwrap();
        assert_eq!(request["kids"][0], "AAECAwQFBgcICQoLDA0ODw");
        let license = br#"{"keys":[{"kty":"oct","kid":"AAECAwQFBgcICQoLDA0ODw","k":"ERITFBUWFxgZGhscHR4fIA"}]}"#;
        let keys = keys_of_license(license).unwrap();
        assert_eq!(keys[0].1.len(), 16);
        assert!(keys_of_license(b"{}").is_none());
    }
}
