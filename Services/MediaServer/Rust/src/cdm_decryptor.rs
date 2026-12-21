/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use crate::ipc_types::cdm_client::{self, messages as client_messages};
use crate::ipc_types::cdm_server::{self, messages as server_messages};
use libcore_rust::event_loop_handle::EventLoopHandle;
use libipc_rust::transport::Transport;
use libipc_rust::wire::Misbehavior;
use libipc_rust::{Connection, DispatcherSlot};
use libmedia_rust::cenc::{ContentDecryptor, DecryptorResult, DecryptorStatus, EncryptionScheme, SampleEncryption};
use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, Weak};

type CdmConnection = Connection<cdm_client::Endpoint, cdm_server::Endpoint>;
type CdmDispatcherSlot = DispatcherSlot<cdm_client::Endpoint, cdm_server::Endpoint>;

struct PendingDecrypt {
    result: Mutex<Option<DecryptorResult>>,
    condvar: Condvar,
}

struct SharedState {
    dead: bool,
    next_request_id: u64,
    pending: HashMap<u64, Arc<PendingDecrypt>>,
}

struct CdmHandler {
    state: Arc<Mutex<SharedState>>,
}

impl cdm_client::Handler for CdmHandler {
    fn instance_initialized(&mut self, _: client_messages::InstanceInitialized) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn promise_resolved(&mut self, _: client_messages::PromiseResolved) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn promise_resolved_new_session(
        &mut self,
        _: client_messages::PromiseResolvedNewSession,
    ) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn promise_rejected(&mut self, _: client_messages::PromiseRejected) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn session_message(&mut self, _: client_messages::SessionMessage) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn session_keys_change(&mut self, _: client_messages::SessionKeysChange) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn expiration_change(&mut self, _: client_messages::ExpirationChange) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn session_closed(&mut self, _: client_messages::SessionClosed) -> Result<(), Misbehavior> {
        Ok(())
    }

    fn decrypted(&mut self, message: client_messages::Decrypted) -> Result<(), Misbehavior> {
        let pending = self.state.lock().unwrap().pending.remove(&message.request_id);
        if let Some(pending) = pending {
            let status = match message.status {
                0 => DecryptorStatus::Success,
                2 => DecryptorStatus::NoKey,
                _ => DecryptorStatus::Error,
            };
            *pending.result.lock().unwrap() = Some(DecryptorResult {
                status,
                data: message.decrypted_data,
            });
            pending.condvar.notify_all();
        }
        Ok(())
    }

    fn peer_disconnected(&mut self) {
        let pending_map = {
            let mut state = self.state.lock().unwrap();
            state.dead = true;
            std::mem::take(&mut state.pending)
        };
        for (_, pending) in pending_map {
            *pending.result.lock().unwrap() = Some(DecryptorResult {
                status: DecryptorStatus::Error,
                data: Vec::new(),
            });
            pending.condvar.notify_all();
        }
    }
}

/// Bridges decoding threads' synchronous decrypt() calls over IPC to the sandboxed CdmServer process.
pub struct CdmContentDecryptor {
    connection: Arc<CdmConnection>,
    cdm_instance_id: u64,
    state: Arc<Mutex<SharedState>>,
    // Keeps the dispatcher alive until the decryptor is dropped.
    _dispatcher: Arc<MainThreadDispatcher>,
}

struct MainThreadDispatcher {
    dispatcher: CdmDispatcherSlot,
    handler: Mutex<CdmHandler>,
}

// SAFETY: MainThreadDispatcher is only accessed on the main event loop thread via EventLoopHandle::post.
unsafe impl Send for MainThreadDispatcher {}
unsafe impl Sync for MainThreadDispatcher {}

impl CdmContentDecryptor {
    pub fn create(event_loop: EventLoopHandle, transport: Transport, cdm_instance_id: u64) -> Arc<Self> {
        let state = Arc::new(Mutex::new(SharedState {
            dead: false,
            next_request_id: 1,
            pending: HashMap::new(),
        }));
        let holder: Arc<Mutex<Option<Weak<MainThreadDispatcher>>>> = Arc::new(Mutex::new(None));
        let holder_for_wake = holder.clone();
        let wake_loop = event_loop.clone();
        let (connection, dispatcher) = CdmDispatcherSlot::connect(transport, move || {
            let weak = holder_for_wake.lock().unwrap().clone();
            if let Some(weak) = weak {
                wake_loop.post(Box::new(move || {
                    if let Some(mt) = weak.upgrade() {
                        let mut handler = mt.handler.lock().unwrap();
                        mt.dispatcher.dispatch_arrived(&mut *handler);
                    }
                }));
            }
        });

        let mt = Arc::new(MainThreadDispatcher {
            dispatcher,
            handler: Mutex::new(CdmHandler { state: state.clone() }),
        });
        *holder.lock().unwrap() = Some(Arc::downgrade(&mt));

        // Kick once on the event loop in case bytes arrived before we installed the weak reference.
        let mt_kick = Arc::downgrade(&mt);
        event_loop.post(Box::new(move || {
            if let Some(mt) = mt_kick.upgrade() {
                let mut handler = mt.handler.lock().unwrap();
                mt.dispatcher.dispatch_arrived(&mut *handler);
            }
        }));

        Arc::new(Self {
            connection,
            cdm_instance_id,
            state,
            _dispatcher: mt,
        })
    }
}

impl ContentDecryptor for CdmContentDecryptor {
    fn decrypt(&self, encryption: &SampleEncryption, encrypted_data: &[u8], timestamp_us: i64) -> DecryptorResult {
        let pending = Arc::new(PendingDecrypt {
            result: Mutex::new(None),
            condvar: Condvar::new(),
        });
        let request_id = {
            let mut state = self.state.lock().unwrap();
            if state.dead {
                return DecryptorResult {
                    status: DecryptorStatus::Error,
                    data: Vec::new(),
                };
            }
            let id = state.next_request_id;
            state.next_request_id = id.wrapping_add(1);
            state.pending.insert(id, pending.clone());
            id
        };

        let scheme = match encryption.scheme {
            EncryptionScheme::Cenc => 1u8,
            EncryptionScheme::Cbcs => 2u8,
        };
        let clear_bytes: Vec<u32> = encryption.subsamples.iter().map(|s| s.clear_bytes).collect();
        let protected_bytes: Vec<u32> = encryption.subsamples.iter().map(|s| s.protected_bytes).collect();

        if self
            .connection
            .post(server_messages::Decrypt {
                request_id,
                instance_id: self.cdm_instance_id,
                scheme,
                key_id: encryption.key_id.to_vec(),
                iv: encryption.iv.clone(),
                clear_bytes,
                protected_bytes,
                crypt_byte_block: encryption.crypt_byte_block,
                skip_byte_block: encryption.skip_byte_block,
                timestamp_us,
                encrypted_data: encrypted_data.to_vec(),
            })
            .is_err()
        {
            self.state.lock().unwrap().pending.remove(&request_id);
            return DecryptorResult {
                status: DecryptorStatus::Error,
                data: Vec::new(),
            };
        }

        let mut guard = pending.result.lock().unwrap();
        while guard.is_none() {
            guard = pending.condvar.wait(guard).unwrap();
        }
        guard.take().unwrap()
    }
}
