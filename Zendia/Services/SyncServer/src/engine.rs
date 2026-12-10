/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Sync 1.5 engine interface matching Mozilla's `sync15::engine::SyncEngine` contract so every engine (bookmarks,
//! history, passwords, autofill, forms, tabs, prefs, zendia-prefs, addons, zendia-extensions, extension-storage, and
//! Zen's `spaces`) plugs into one uniform orchestrator.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use zendia_sync_protocol::SyncDeviceType;

/// Millisecond server timestamp, matching `sync15::ServerTimestamp`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ServerTimestamp(pub i64);

impl ServerTimestamp {
    pub const ZERO: Self = Self(0);

    pub fn from_float_seconds(ts: f64) -> Self {
        Self((ts * 1000.0).round() as i64)
    }

    pub fn as_float_seconds(self) -> f64 {
        (self.0 as f64) / 1000.0
    }
}

/// A Sync 1.5 record GUID.
pub type Guid = String;

/// Sync ID pair for one collection (`global` from `meta/global.syncID`, `coll` from `meta/global.engines[c].syncID`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollSyncIds {
    pub global: Guid,
    pub coll: Guid,
}

/// Association between a local engine and a remote Sync storage collection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineSyncAssociation {
    #[default]
    Disconnected,
    Connected(CollSyncIds),
}

/// Decrypted incoming BSO delivered to an engine during `stage_incoming`.
#[derive(Clone, Debug, PartialEq)]
pub struct IncomingBso {
    pub id: Guid,
    pub modified: ServerTimestamp,
    pub sortindex: Option<i32>,
    pub ttl: Option<u32>,
    pub payload: serde_json::Value,
    pub deleted: bool,
}

/// Cleartext outgoing BSO produced by an engine during `apply`.
#[derive(Clone, Debug, PartialEq)]
pub struct OutgoingBso {
    pub id: Guid,
    pub sortindex: Option<i32>,
    pub ttl: Option<u32>,
    pub payload: serde_json::Value,
}

impl OutgoingBso {
    pub fn from_cleartext(id: impl Into<String>, mut payload: serde_json::Value) -> Self {
        let id = id.into();
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("id".to_string(), serde_json::Value::String(id.clone()));
        }
        Self {
            id,
            sortindex: None,
            ttl: None,
            payload,
        }
    }

    pub fn tombstone(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            id: id.clone(),
            sortindex: None,
            ttl: None,
            payload: serde_json::json!({ "id": id, "deleted": true }),
        }
    }

    pub fn with_ttl(mut self, ttl: u32) -> Self {
        self.ttl = Some(ttl);
        self
    }
}

/// Query parameters requested by an engine for fetching incoming records from Sync storage.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionRequest {
    pub collection: String,
    pub newer: Option<ServerTimestamp>,
    pub limit: Option<usize>,
    pub full: bool,
}

impl CollectionRequest {
    pub fn new(collection: impl Into<String>) -> Self {
        Self {
            collection: collection.into(),
            newer: None,
            limit: None,
            full: true,
        }
    }

    pub fn newer_than(mut self, ts: ServerTimestamp) -> Self {
        if ts > ServerTimestamp::ZERO {
            self.newer = Some(ts);
        }
        self
    }

    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }
}

/// Remote client summary supplied to engines such as `tabs`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteClient {
    pub fxa_device_id: Option<String>,
    pub device_name: String,
    pub device_type: SyncDeviceType,
}

/// Local + remote client catalog supplied to engines via `set_clients`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientData {
    pub local_client_id: String,
    pub recent_clients: HashMap<String, RemoteClient>,
}

/// Per-engine telemetry counters for one sync pass.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EngineTelemetry {
    pub incoming_applied: usize,
    pub incoming_failed: usize,
    pub outgoing_sent: usize,
}

/// Common Sync 1.5 engine trait mirroring `sync15::engine::SyncEngine`.
pub trait SyncEngine: Send {
    fn collection_name(&self) -> &'static str;

    fn engine_version(&self) -> u32 {
        1
    }

    fn sync_started(&mut self) -> Result<()> {
        Ok(())
    }

    fn set_clients(&mut self, _clients: &ClientData) -> Result<()> {
        Ok(())
    }

    fn stage_incoming(&mut self, inbound: Vec<IncomingBso>, telem: &mut EngineTelemetry) -> Result<()>;

    fn apply(&mut self, timestamp: ServerTimestamp, telem: &mut EngineTelemetry) -> Result<Vec<OutgoingBso>>;

    fn set_uploaded(&mut self, new_timestamp: ServerTimestamp, ids: Vec<Guid>) -> Result<()>;

    fn sync_finished(&mut self) -> Result<()> {
        Ok(())
    }

    fn get_collection_request(&self, server_timestamp: ServerTimestamp) -> Result<Option<CollectionRequest>>;

    fn get_sync_assoc(&self) -> Result<EngineSyncAssociation>;

    fn reset(&mut self, assoc: &EngineSyncAssociation) -> Result<()>;

    #[allow(dead_code)]
    fn wipe(&mut self) -> Result<()>;
}
