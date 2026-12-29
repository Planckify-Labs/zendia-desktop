// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Sandboxed `zendia-download-server` process: completes the `zendia-service` handshake, receives its allowed
//! download/state/helper directories on `init`, locks itself into [`zendia_sandbox::SandboxProfile::DownloadServer`],
//! and drives HTTP(S) transfers on a Tokio runtime.

#[macro_use]
extern crate zendia_print;

mod archive;
mod debrid;
mod gallery;
mod grabber;
mod helpers;
mod service;
mod video;

use std::process::ExitCode;
use zendia_service::{ENV_UI_SOCKET_FD, take_inherited_stream};

fn main() -> ExitCode {
    zendia_download_engine::install_default_rustls_provider();
    let ui_stream = match take_inherited_stream(ENV_UI_SOCKET_FD) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("zendia-download-server: {error}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(error) = service::run(ui_stream) {
        eprintln!("zendia-download-server: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
