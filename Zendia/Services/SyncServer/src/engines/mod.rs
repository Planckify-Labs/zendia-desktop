/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Sync 1.5 engine implementations and uniform sync-cycle runner built on the [`crate::engine::SyncEngine`] trait.

pub mod spaces;
pub mod standard;

use crate::engine::{ClientData, CollSyncIds, EngineSyncAssociation, EngineTelemetry, ServerTimestamp, SyncEngine};
use crate::storage_client::{CollectionKeys, MetaGlobalEngine, MetaGlobalRecord, StorageError, SyncStorageClient};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Persisted per-engine sync association and high-water timestamp (`sync-state.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct EngineSyncState {
    #[serde(default)]
    pub assoc: EngineSyncAssociation,
    #[serde(default)]
    pub last_sync: ServerTimestamp,
}

/// Persisted sync metadata across all collections (`<state_dir>/sync-state.json`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedSyncState {
    pub version: u32,
    #[serde(default)]
    pub local_client_id: String,
    #[serde(default)]
    pub engines: HashMap<String, EngineSyncState>,
}

/// Runs one `SyncEngine` against `storage` following the exact `sync15` engine lifecycle:
/// check `meta/global` sync IDs -> `reset` if needed -> `sync_started` -> `set_clients` -> fetch incoming ->
/// `stage_incoming` -> `apply` -> batch upload -> `set_uploaded` -> `sync_finished`.
pub async fn sync_one_engine(
    engine: &mut (dyn SyncEngine + Send),
    storage: &mut SyncStorageClient<'_>,
    meta_global: &mut MetaGlobalRecord,
    meta_dirty: &mut bool,
    info_collections: &HashMap<String, ServerTimestamp>,
    keys: &CollectionKeys,
    clients: &ClientData,
) -> Result<EngineTelemetry, StorageError> {
    let collection = engine.collection_name();
    let expected_version = engine.engine_version();

    // Ensure meta/global advertises this collection with a valid syncID.
    let coll_sync_id = match meta_global.engines.get(collection) {
        Some(existing) if existing.version == expected_version && !existing.sync_id.is_empty() => {
            existing.sync_id.clone()
        }
        _ => {
            let fresh = crate::crypto::random_sync_guid().map_err(StorageError::Other)?;
            meta_global.engines.insert(
                collection.to_string(),
                MetaGlobalEngine {
                    version: expected_version,
                    sync_id: fresh.clone(),
                },
            );
            *meta_dirty = true;
            fresh
        }
    };

    let target_assoc = EngineSyncAssociation::Connected(CollSyncIds {
        global: meta_global.sync_id.clone(),
        coll: coll_sync_id,
    });
    let current_assoc = engine.get_sync_assoc().map_err(StorageError::Other)?;
    if current_assoc != target_assoc {
        engine.reset(&target_assoc).map_err(StorageError::Other)?;
    }

    engine.sync_started().map_err(StorageError::Other)?;
    engine.set_clients(clients).map_err(StorageError::Other)?;

    let server_ts = info_collections
        .get(collection)
        .copied()
        .unwrap_or(ServerTimestamp::ZERO);
    let coll_key = keys.key_for(collection);

    let mut telem = EngineTelemetry::default();
    let mut coll_ts = server_ts;

    if let Some(req) = engine.get_collection_request(server_ts).map_err(StorageError::Other)? {
        let (incoming, fetched_ts) = storage.fetch_collection(&req, coll_key).await?;
        coll_ts = fetched_ts.max(server_ts);
        if !incoming.is_empty() {
            engine
                .stage_incoming(incoming, &mut telem)
                .map_err(StorageError::Other)?;
        }
    }

    let outgoing = engine.apply(coll_ts, &mut telem).map_err(StorageError::Other)?;
    if !outgoing.is_empty() {
        // Only send `X-If-Unmodified-Since` when updating an existing server collection (`server_ts > 0`),
        // never using a local-clock fallback on a brand-new collection.
        let last_mod = (server_ts > ServerTimestamp::ZERO).then_some(coll_ts.max(server_ts));
        let (uploaded_ids, new_ts) = storage
            .upload_collection(collection, &outgoing, coll_key, last_mod)
            .await?;
        telem.outgoing_sent = uploaded_ids.len();
        engine.set_uploaded(new_ts, uploaded_ids).map_err(StorageError::Other)?;
    }

    engine.sync_finished().map_err(StorageError::Other)?;
    Ok(telem)
}
