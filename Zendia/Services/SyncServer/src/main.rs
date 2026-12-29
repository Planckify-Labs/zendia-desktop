/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Sandboxed `zendia-sync-server` process: completes the `zendia-service` handshake, enters
//! [`zendia_sandbox::SandboxProfile::SyncServer`], talks to Firefox Accounts and Sync 1.5 storage (or loopback test
//! fakes when `ZENDIA_FXA_*`/`ZENDIA_SYNC_*` env vars are set), and brokers secrets via the UI process's keyring.

#[macro_use]
extern crate zendia_print;

mod crypto;
mod engine;
mod engines;
mod fxa;
mod service;
mod storage_client;

use std::process::ExitCode;
use zendia_service::{ENV_UI_SOCKET_FD, take_inherited_stream};

fn main() -> ExitCode {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let ui_stream = match take_inherited_stream(ENV_UI_SOCKET_FD) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("zendia-sync-server: {error}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(error) = service::run(ui_stream, true) {
        eprintln!("zendia-sync-server: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
