/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web Push subscriptions (`PushManager`): one per service worker registration, kept in the profile's `push.json` with
//! the push service's user agent id. The push service (`autopush.rs`) carries the messages; each arrives for a channel,
//! is decrypted with its subscription's keys (`web_push.rs`) and goes to the registration's service worker as a `push`
//! event.

use crate::web_push::SubscriptionKeys;
use std::path::Path;

/// A registration's subscription.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PushSubscriptionRecord {
    /// The service worker registration's scope URL.
    pub scope: String,
    /// The origin that subscribed (the scope's).
    pub origin: String,
    /// The push service's channel.
    pub channel_id: String,
    /// The URL the site's server posts messages to.
    pub endpoint: String,
    pub keys: SubscriptionKeys,
    /// The site's VAPID public key (`applicationServerKey`), base64url, when it gave one.
    #[serde(default)]
    pub application_server_key: Option<String>,
    #[serde(default)]
    pub user_visible_only: bool,
    /// Kept apart for private windows, never saved.
    #[serde(skip)]
    pub private: bool,
}

impl PushSubscriptionRecord {
    /// What the engine makes a `PushSubscription` of.
    pub fn engine_json(&self) -> serde_json::Value {
        serde_json::json!({
            "endpoint": self.endpoint,
            "p256dh": self.keys.public_key,
            "auth": self.keys.auth,
            "applicationServerKey": self.application_server_key,
            "userVisibleOnly": self.user_visible_only,
            "expirationTime": serde_json::Value::Null,
        })
    }
}

/// The user agent's subscriptions and its id at the push service.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PushStore {
    #[serde(default)]
    pub uaid: String,
    #[serde(default)]
    pub subscriptions: Vec<PushSubscriptionRecord>,
}

impl PushStore {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut saved = self.clone();
        saved.subscriptions.retain(|subscription| !subscription.private);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(&saved).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, path)
    }

    pub fn for_scope(&self, scope: &str) -> Option<&PushSubscriptionRecord> {
        self.subscriptions
            .iter()
            .find(|subscription| subscription.scope == scope)
    }

    pub fn for_channel(&self, channel_id: &str) -> Option<&PushSubscriptionRecord> {
        self.subscriptions
            .iter()
            .find(|subscription| subscription.channel_id == channel_id)
    }

    /// Keeps a subscription, replacing the scope's earlier one.
    pub fn add(&mut self, record: PushSubscriptionRecord) {
        self.subscriptions
            .retain(|subscription| subscription.scope != record.scope);
        self.subscriptions.push(record);
    }

    pub fn remove_scope(&mut self, scope: &str) -> Option<PushSubscriptionRecord> {
        let index = self
            .subscriptions
            .iter()
            .position(|subscription| subscription.scope == scope)?;
        Some(self.subscriptions.remove(index))
    }

    /// Forgets the subscriptions of an origin (the user cleared the site's data or blocked its notifications).
    pub fn remove_origin(&mut self, origin: &str) -> Vec<PushSubscriptionRecord> {
        let (removed, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.subscriptions)
            .into_iter()
            .partition(|subscription| subscription.origin == origin);
        self.subscriptions = kept;
        removed
    }

    pub fn channel_ids(&self) -> Vec<String> {
        self.subscriptions
            .iter()
            .map(|subscription| subscription.channel_id.clone())
            .collect()
    }
}

/// Whether a subscription's key matches what a page asks again with: an existing subscription with another
/// application server key makes `subscribe()` fail (Push API, step "If the subscription's key differs").
pub fn same_application_server_key(existing: Option<&str>, requested: Option<&str>) -> bool {
    existing.map(|k| k.trim_end_matches('=')) == requested.map(|k| k.trim_end_matches('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(scope: &str, channel: &str) -> PushSubscriptionRecord {
        PushSubscriptionRecord {
            scope: scope.to_string(),
            origin: "https://chat.example".to_string(),
            channel_id: channel.to_string(),
            endpoint: format!("https://push.example/{channel}"),
            keys: SubscriptionKeys::generate(),
            application_server_key: Some("BKey".to_string()),
            user_visible_only: true,
            private: false,
        }
    }

    #[test]
    fn one_subscription_per_scope_kept_without_private_ones() {
        let mut store = PushStore::default();
        store.add(record("https://chat.example/", "c1"));
        store.add(record("https://chat.example/", "c2"));
        assert_eq!(store.subscriptions.len(), 1);
        assert_eq!(store.for_scope("https://chat.example/").unwrap().channel_id, "c2");
        let mut private = record("https://other.example/", "c3");
        private.private = true;
        store.add(private);
        let dir = std::env::temp_dir().join(format!("zendia-push-{}", std::process::id()));
        let path = dir.join("push.json");
        store.uaid = "u".to_string();
        store.save(&path).unwrap();
        let loaded = PushStore::load(&path);
        assert_eq!(loaded.subscriptions.len(), 1);
        assert_eq!(loaded.uaid, "u");
        let _ = std::fs::remove_dir_all(dir);
        assert_eq!(store.remove_origin("https://chat.example").len(), 2);
        assert!(same_application_server_key(Some("abc="), Some("abc")));
        assert!(!same_application_server_key(Some("abc"), Some("abd")));
    }
}
