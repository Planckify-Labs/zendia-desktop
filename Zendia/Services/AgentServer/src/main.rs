/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! AgentServer: Runs AI agent sessions — CLI detection, driver harnesses, loopback MCP server,
//! browser automation tools, network recorder, work-list loop, human-in-the-loop CAPTCHA handoff,
//! and JSONL run traces.
//!
//! See `Zendia/Documentation/Architecture.md`, "Processes".

mod detect;
mod handoff;
mod harness;
mod instructions;
mod log;
mod loop_ctrl;
mod mcp_server;
mod network;
mod service;
mod tools;
mod ui_tools;
mod work;

use std::process::ExitCode;
use zendia_service::{ENV_UI_SOCKET_FD, take_inherited_stream};

fn main() -> ExitCode {
    let ui_stream = match take_inherited_stream(ENV_UI_SOCKET_FD) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("zendia-agent-server: {error}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(error) = service::run(ui_stream) {
        eprintln!("zendia-agent-server: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
