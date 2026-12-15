/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia: Push API, https://w3c.github.io/push-api/

pub(crate) mod push_event;
pub(crate) mod push_manager;
pub(crate) mod push_message_data;
pub(crate) mod push_subscription;
pub(crate) mod push_subscription_change_event;
pub(crate) mod push_subscription_options;

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// The base64url encoding of the bytes, without padding, as the Push API serializes keys.
pub(crate) fn base64url_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let value = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        let symbols = chunk.len() + 1;
        for index in 0..symbols {
            out.push(char::from(BASE64URL[((value >> (18 - 6 * index)) & 0x3f) as usize]));
        }
    }
    out
}

/// The bytes of a base64url string, with or without padding, or None if it isn't one.
pub(crate) fn base64url_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut value = 0u32;
    let mut bits = 0;
    for byte in text.bytes() {
        let symbol = BASE64URL.iter().position(|candidate| *candidate == byte)? as u32;
        value = (value << 6) | symbol;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((value >> bits) & 0xff) as u8);
        }
    }
    if text.len() % 4 == 1 {
        return None;
    }
    Some(out)
}
