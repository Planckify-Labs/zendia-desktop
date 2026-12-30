// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Sandboxed `zendia-torrent-server`: completes the `zendia-service` handshake, receives its download and state
//! folders on `init`, locks itself into [`zendia_sandbox::SandboxProfile::TorrentServer`], and runs one `librqbit`
//! session.

#[macro_use]
extern crate zendia_print;

use std::process::ExitCode;
use zendia_service::{ENV_UI_SOCKET_FD, take_inherited_stream};
use zendia_torrent_server::service;

fn main() -> ExitCode {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let ui_stream = match take_inherited_stream(ENV_UI_SOCKET_FD) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("zendia-torrent-server: {error}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(error) = service::run(ui_stream) {
        eprintln!("zendia-torrent-server: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
