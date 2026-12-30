/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! AgentServer: Runs AI agent sessions — CLI detection, driver harnesses, loopback MCP server,
//! browser automation tools, network recorder, work-list loop, challenge handoff,
//! and JSONL run traces.
//!
//! See `Zendia/Documentation/Architecture.md`, "Processes".

#[macro_use]
extern crate zendia_print;

mod captcha_agent;
mod captcha_model;
mod detect;
mod handoff;
mod harness;
mod instructions;
mod log;
mod loop_ctrl;
mod mcp_server;
mod mentions;
mod network;
mod service;
mod tools;
mod ui_tools;
mod work;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::ExitCode;
use std::time::Duration;
use zendia_service::{ENV_UI_SOCKET_FD, take_inherited_stream};

/// Cross-platform stdio-to-HTTP MCP proxy (`zendia-agent-server --mcp-stdio-proxy`).
///
/// Reads newline-delimited JSON-RPC messages from stdin, POSTs each to `ZENDIA_MCP_URL` with
/// `Authorization: Bearer $ZENDIA_MCP_TOKEN`, and writes non-empty JSON responses to stdout.
fn run_mcp_stdio_proxy() -> ExitCode {
    let Ok(raw_url) = std::env::var(harness::URL_ENV) else {
        return ExitCode::SUCCESS;
    };
    let Ok(token) = std::env::var(harness::TOKEN_ENV) else {
        return ExitCode::SUCCESS;
    };
    if raw_url.trim().is_empty() || token.trim().is_empty() {
        return ExitCode::SUCCESS;
    }
    let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
        return ExitCode::FAILURE;
    };
    if parsed.scheme() != "http" {
        return ExitCode::FAILURE;
    }
    let Some(host) = parsed.host_str() else {
        return ExitCode::FAILURE;
    };
    let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]");
    if !is_loopback {
        return ExitCode::FAILURE;
    }
    let Some(port) = parsed.port() else {
        return ExitCode::FAILURE;
    };
    let path = if let Some(q) = parsed.query() {
        format!("{}?{q}", parsed.path())
    } else {
        parsed.path().to_string()
    };
    if token.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
        || path.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
    {
        return ExitCode::FAILURE;
    }
    let addr = format!("{host}:{port}");
    let host_header = format!("{host}:{port}");

    const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line_res in stdin.lock().lines() {
        let Ok(line) = line_res else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(mut stream) = TcpStream::connect(&addr) else {
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(900)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
        let req = format!(
            "POST {path} HTTP/1.1\r\nHost: {host_header}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            trimmed.len()
        );
        if stream.write_all(req.as_bytes()).is_err()
            || stream.write_all(trimmed.as_bytes()).is_err()
            || stream.flush().is_err()
        {
            continue;
        }
        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        if reader.read_line(&mut status_line).unwrap_or(0) == 0 {
            continue;
        }
        let mut content_length: Option<usize> = None;
        loop {
            let mut h = String::new();
            if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" || h == "\n" {
                break;
            }
            if let Some((k, v)) = h.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_length = v.trim().parse().ok();
            }
        }
        let mut body = Vec::new();
        if let Some(len) = content_length {
            if len > MAX_RESPONSE_BYTES {
                continue;
            }
            if len > 0 {
                body.resize(len, 0);
                if reader.read_exact(&mut body).is_err() {
                    continue;
                }
            }
        } else {
            let _ = (&mut reader).take(MAX_RESPONSE_BYTES as u64).read_to_end(&mut body);
        }
        if !body.is_empty() {
            let text = String::from_utf8_lossy(&body);
            let clean = text.trim();
            if !clean.is_empty() {
                let _ = writeln!(out, "{clean}");
                let _ = out.flush();
            }
        }
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    if std::env::args().any(|a| a == "--mcp-stdio-proxy") {
        return run_mcp_stdio_proxy();
    }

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
