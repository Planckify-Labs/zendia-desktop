/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The push service's protocol: Mozilla's autopush, which Firefox (and so the old Zendia) uses for Web Push, over a
//! WebSocket (`PushServiceWebSocket.sys.mjs`). The browser says hello with its user agent id, registers a channel per
//! subscription (with the site's application server key) to get the endpoint the site posts to, and acknowledges the
//! notifications that arrive. No account or registration with Mozilla is needed.

use serde_json::{Value, json};

/// Firefox's push service.
pub const MOZILLA_PUSH_SERVICE: &str = "wss://push.services.mozilla.com/";

/// A notification for a channel, as the service sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PushNotification {
    pub channel_id: String,
    pub version: String,
    /// The encrypted body, when the site sent one.
    pub data: Option<Vec<u8>>,
    /// `Content-Encoding` of the body (`aes128gcm`).
    pub encoding: Option<String>,
}

/// What the service said.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerMessage {
    Hello { uaid: String },
    Registered { channel_id: String, endpoint: String },
    RegisterFailed { channel_id: String, status: u64 },
    Unregistered { channel_id: String },
    Notification(PushNotification),
    Ping,
    Other,
}

pub fn hello(uaid: &str, channel_ids: &[String]) -> String {
    json!({
        "messageType": "hello",
        "uaid": uaid,
        "use_webpush": true,
        "channelIDs": channel_ids,
        "broadcasts": {},
    })
    .to_string()
}

pub fn register(channel_id: &str, application_server_key: Option<&str>) -> String {
    let mut message = json!({ "messageType": "register", "channelID": channel_id });
    if let Some(key) = application_server_key {
        message["key"] = Value::from(key);
    }
    message.to_string()
}

pub fn unregister(channel_id: &str) -> String {
    json!({ "messageType": "unregister", "channelID": channel_id, "code": 200 }).to_string()
}

pub fn ack(channel_id: &str, version: &str) -> String {
    json!({ "messageType": "ack", "updates": [{ "channelID": channel_id, "version": version, "code": 100 }] })
        .to_string()
}

pub fn ping() -> String {
    "{}".to_string()
}

pub fn parse(text: &str) -> ServerMessage {
    use base64::Engine as _;
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return ServerMessage::Other;
    };
    let text_of = |key: &str| value.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    match value.get("messageType").and_then(Value::as_str) {
        None if value.as_object().is_some_and(|object| object.is_empty()) => ServerMessage::Ping,
        Some("hello") => ServerMessage::Hello { uaid: text_of("uaid") },
        Some("register") => {
            let status = value.get("status").and_then(Value::as_u64).unwrap_or(0);
            if status == 200 {
                ServerMessage::Registered {
                    channel_id: text_of("channelID"),
                    endpoint: text_of("pushEndpoint"),
                }
            } else {
                ServerMessage::RegisterFailed {
                    channel_id: text_of("channelID"),
                    status,
                }
            }
        }
        Some("unregister") => ServerMessage::Unregistered {
            channel_id: text_of("channelID"),
        },
        Some("notification") => ServerMessage::Notification(PushNotification {
            channel_id: text_of("channelID"),
            version: text_of("version"),
            data: value.get("data").and_then(Value::as_str).and_then(|data| {
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(data.trim_end_matches('='))
                    .ok()
            }),
            encoding: value
                .get("headers")
                .and_then(|headers| headers.get("encoding"))
                .and_then(Value::as_str)
                .map(str::to_string),
        }),
        Some("ping") => ServerMessage::Ping,
        _ => ServerMessage::Other,
    }
}

/// A new channel id (a UUID, as the service expects).
pub fn new_channel_id() -> String {
    use p256::elliptic_curve::rand_core::RngCore as _;
    let mut bytes = [0u8; 16];
    p256::elliptic_curve::rand_core::OsRng.fill_bytes(&mut bytes);
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_follow_firefoxs_push_service() {
        let hello_message: Value = serde_json::from_str(&hello("u1", &["c1".to_string()])).unwrap();
        assert_eq!(hello_message["messageType"], "hello");
        assert_eq!(hello_message["use_webpush"], true);
        assert_eq!(
            parse(r#"{"messageType":"hello","uaid":"abc","status":200}"#),
            ServerMessage::Hello {
                uaid: "abc".to_string()
            }
        );
        assert_eq!(
            parse(r#"{"messageType":"register","channelID":"c1","status":200,"pushEndpoint":"https://e/1"}"#),
            ServerMessage::Registered {
                channel_id: "c1".to_string(),
                endpoint: "https://e/1".to_string()
            }
        );
        assert_eq!(
            parse(
                r#"{"messageType":"notification","channelID":"c1","version":"v","data":"aGk","headers":{"encoding":"aes128gcm"}}"#
            ),
            ServerMessage::Notification(PushNotification {
                channel_id: "c1".to_string(),
                version: "v".to_string(),
                data: Some(b"hi".to_vec()),
                encoding: Some("aes128gcm".to_string()),
            })
        );
        assert_eq!(parse("{}"), ServerMessage::Ping);
        let id = new_channel_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
    }
}
