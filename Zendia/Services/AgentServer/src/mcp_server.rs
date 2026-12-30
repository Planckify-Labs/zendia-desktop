/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Loopback streamable-HTTP MCP server (`POST /mcp`).
//!
//! Ported from `ZendiaAgentServer.sys.mjs`:
//! - Binds `127.0.0.1:0` (loopback only).
//! - Rejects any request carrying an `Origin` header (`403 Forbidden`) to block cross-origin web pages.
//! - Rejects missing/unknown Bearer tokens (`401 Unauthorized`).
//! - Rejects non-POST methods (`405 Method Not Allowed`, `Allow: POST`).
//! - Enforces a `1 MiB` request body limit and supports single and batched JSON-RPC 2.0 payloads.

use rand::RngCore;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

pub const MCP_PATH: &str = "/mcp";
pub const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const MAX_BODY: usize = 1024 * 1024;

pub const DEFAULT_SERVER_INSTRUCTIONS: &str = "Tools for the browser tab the user asked from. Observe the page before acting on it. Show comparisons and lists in the user's panel with ui_table, and charts, diagrams and tools with ui_show (read ui_guide first), rather than writing them out.";

/// Optional image block attached to an MCP tool response.
#[derive(Clone, Debug)]
pub struct McpImage {
    pub data: String,
    pub mime_type: String,
}

/// Result returned by a single MCP tool invocation.
#[derive(Clone, Debug)]
pub struct McpToolResult {
    pub text: String,
    pub image: Option<McpImage>,
    pub is_error: bool,
}

impl McpToolResult {
    pub fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            image: None,
            is_error: false,
        }
    }

    pub fn err(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            image: None,
            is_error: true,
        }
    }
}

/// JSON-RPC protocol error raised by a session handler.
#[derive(Clone, Debug)]
pub struct McpError {
    pub code: i64,
    pub message: String,
}

/// Session callbacks backing one live Bearer token.
pub trait McpSession: Send + Sync {
    fn instructions(&self) -> Option<&str> {
        None
    }
    fn list_tools(&self) -> Vec<Value>;
    fn call_tool(&self, name: &str, args: Value) -> Result<McpToolResult, McpError>;
    fn log_mcp(&self, _method: &str, _error: Option<&str>, _client: Option<&Value>) {}
}

fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

/// Answers one JSON-RPC 2.0 message for `session` (`None` for notifications).
pub fn handle_mcp_message(session: &dyn McpSession, message: &Value) -> Option<Value> {
    let obj = message.as_object();
    let id = obj.and_then(|m| m.get("id")).filter(|v| !v.is_null()).cloned();
    let reply = |result: Value| -> Option<Value> {
        id.as_ref().map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": result,
            })
        })
    };
    let fail = |code: i64, text: &str| -> Option<Value> {
        id.as_ref().map(|id| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": code, "message": text },
            })
        })
    };

    let jsonrpc = obj.and_then(|m| m.get("jsonrpc")).and_then(Value::as_str);
    let method = obj.and_then(|m| m.get("method")).and_then(Value::as_str);
    let params = obj.and_then(|m| m.get("params")).cloned().unwrap_or_else(|| json!({}));

    if jsonrpc != Some("2.0") {
        return fail(-32600, "Invalid request");
    }
    let Some(method) = method else {
        return fail(-32600, "Invalid request");
    };

    match method {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
            let version = if PROTOCOL_VERSIONS.contains(&requested) {
                requested
            } else {
                PROTOCOL_VERSIONS[0]
            };
            reply(json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": {
                    "name": "zendia",
                    "version": env!("CARGO_PKG_VERSION"),
                },
                "instructions": session.instructions().unwrap_or(DEFAULT_SERVER_INSTRUCTIONS),
            }))
        }
        "ping" => reply(json!({})),
        "tools/list" => reply(json!({ "tools": session.list_tools() })),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return fail(-32602, "tools/call needs a name");
            };
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match session.call_tool(name, args) {
                Ok(res) => {
                    let mut content = vec![json!({ "type": "text", "text": res.text })];
                    if let Some(img) = res.image {
                        content.push(json!({
                            "type": "image",
                            "data": img.data,
                            "mimeType": img.mime_type,
                        }));
                    }
                    reply(json!({
                        "content": content,
                        "isError": res.is_error,
                    }))
                }
                Err(err) => fail(err.code, &err.message),
            }
        }
        other if other.starts_with("notifications/") => None,
        other => fail(-32601, &format!("Unknown method {other}")),
    }
}

/// Loopback HTTP server multiplexing Bearer-authenticated MCP sessions.
pub struct McpServer {
    port: u16,
    sessions: Arc<Mutex<HashMap<String, Arc<dyn McpSession>>>>,
}

impl McpServer {
    /// Starts the loopback MCP server on an ephemeral port.
    pub fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let sessions: Arc<Mutex<HashMap<String, Arc<dyn McpSession>>>> = Arc::new(Mutex::new(HashMap::new()));
        let sessions_bg = Arc::clone(&sessions);
        let active_conns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        thread::Builder::new()
            .name("zendia-mcp-http".to_string())
            .spawn(move || {
                const MAX_CONCURRENT_CONNS: usize = 32;
                for incoming in listener.incoming() {
                    let Ok(mut stream) = incoming else {
                        continue;
                    };
                    let prev = active_conns.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    if prev >= MAX_CONCURRENT_CONNS {
                        active_conns.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                        write_http_response(&mut stream, 503, "Service Unavailable", &[], None);
                        continue;
                    }
                    let sessions_req = Arc::clone(&sessions_bg);
                    let active_req = Arc::clone(&active_conns);
                    let spawned = thread::Builder::new()
                        .name("zendia-mcp-conn".to_string())
                        .spawn(move || {
                            struct ConnGuard(Arc<std::sync::atomic::AtomicUsize>);
                            impl Drop for ConnGuard {
                                fn drop(&mut self) {
                                    self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                                }
                            }
                            let _guard = ConnGuard(active_req);
                            handle_connection(stream, &sessions_req);
                        });
                    if spawned.is_err() {
                        active_conns.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
                    }
                }
            })?;
        Ok(Self { port, sessions })
    }

    /// Returns the server's loopback URL (`http://127.0.0.1:<port>/mcp`).
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{}", self.port, MCP_PATH)
    }

    /// Opens a token-scoped session and returns its freshly generated Bearer token.
    pub fn open(&self, session: Arc<dyn McpSession>) -> String {
        let token = generate_token();
        self.sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(token.clone(), session);
        token
    }

    /// Revokes a previously opened Bearer token.
    pub fn close(&self, token: &str) {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(token);
    }
}

fn write_http_response(
    stream: &mut TcpStream,
    code: u16,
    status: &str,
    extra_headers: &[(&str, &str)],
    body: Option<&[u8]>,
) {
    let len = body.map_or(0, <[u8]>::len);
    let mut head = format!("HTTP/1.1 {code} {status}\r\nConnection: close\r\nContent-Length: {len}\r\n");
    if body.is_some() {
        head.push_str("Content-Type: application/json\r\n");
    }
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    if let Some(bytes) = body {
        let _ = stream.write_all(bytes);
    }
    let _ = stream.flush();
}

const MAX_HEADER_LINE_BYTES: usize = 8192;
const MAX_JSONRPC_BATCH: usize = 64;

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<Option<String>, ()> {
    let mut buf = Vec::new();
    let mut total = 0usize;
    loop {
        let avail = reader.fill_buf().map_err(|_| ())?;
        if avail.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return String::from_utf8(buf).map(Some).map_err(|_| ());
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if total.saturating_add(take) > max_bytes {
                return Err(());
            }
            buf.extend_from_slice(&avail[..take]);
            reader.consume(take);
            return String::from_utf8(buf).map(Some).map_err(|_| ());
        }
        let len = avail.len();
        if total.saturating_add(len) > max_bytes {
            return Err(());
        }
        buf.extend_from_slice(avail);
        total += len;
        reader.consume(len);
    }
}

fn read_chunked_body<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, ()> {
    let mut out = Vec::new();
    loop {
        let Some(size_line) = read_bounded_line(reader, MAX_HEADER_LINE_BYTES)? else {
            return Err(());
        };
        let hex = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(hex, 16).map_err(|_| ())?;
        if size == 0 {
            // Drain trailer lines until blank line.
            let mut trailer_count = 0usize;
            while let Some(trailer) = read_bounded_line(reader, MAX_HEADER_LINE_BYTES)? {
                if trailer == "\r\n" || trailer == "\n" {
                    break;
                }
                trailer_count += 1;
                if trailer_count > 64 {
                    return Err(());
                }
            }
            return Ok(out);
        }
        if out.len().saturating_add(size) > MAX_BODY {
            return Err(());
        }
        let mut chunk = vec![0u8; size];
        reader.read_exact(&mut chunk).map_err(|_| ())?;
        out.extend_from_slice(&chunk);
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).map_err(|_| ())?;
    }
}

fn is_valid_loopback_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    if h == "[::1]" || h.starts_with("[::1]:") {
        return true;
    }
    let without_port = h.split(':').next().unwrap_or("");
    matches!(without_port, "127.0.0.1" | "localhost")
}

fn handle_connection(mut stream: TcpStream, sessions: &Mutex<HashMap<String, Arc<dyn McpSession>>>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

    let mut reader = match stream.try_clone() {
        Ok(clone) => BufReader::new(clone),
        Err(_) => return,
    };

    let request_line = match read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES) {
        Ok(Some(line)) => line,
        Ok(None) => return,
        Err(()) => {
            write_http_response(&mut stream, 400, "Bad Request", &[], None);
            return;
        }
    };
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        write_http_response(&mut stream, 400, "Bad Request", &[], None);
        return;
    }
    let method = parts[0];
    let path = parts[1].split('?').next().unwrap_or("");

    let mut headers: HashMap<String, String> = HashMap::new();
    let mut header_count = 0usize;
    loop {
        let line = match read_bounded_line(&mut reader, MAX_HEADER_LINE_BYTES) {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(()) => {
                write_http_response(&mut stream, 400, "Bad Request", &[], None);
                return;
            }
        };
        if line == "\r\n" || line == "\n" {
            break;
        }
        header_count += 1;
        if header_count > 128 {
            write_http_response(&mut stream, 400, "Bad Request", &[], None);
            return;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    match headers.get("host") {
        Some(host) if is_valid_loopback_host(host) => {}
        _ => {
            write_http_response(&mut stream, 400, "Bad Request", &[], None);
            return;
        }
    }

    if path != MCP_PATH {
        write_http_response(&mut stream, 404, "Not Found", &[], None);
        return;
    }

    if headers.contains_key("origin") {
        write_http_response(&mut stream, 403, "Forbidden", &[], None);
        return;
    }

    let auth = headers.get("authorization").map(String::as_str).unwrap_or("");
    let token = auth
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, tok)| tok.trim())
        .unwrap_or("");
    let session = sessions.lock().unwrap_or_else(|e| e.into_inner()).get(token).cloned();
    let Some(session) = session else {
        write_http_response(&mut stream, 401, "Unauthorized", &[], None);
        return;
    };

    if method != "POST" {
        write_http_response(&mut stream, 405, "Method Not Allowed", &[("Allow", "POST")], None);
        return;
    }

    let body_bytes = if headers
        .get("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        match read_chunked_body(&mut reader) {
            Ok(b) => b,
            Err(()) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": { "code": -32700, "message": "Parse error" }
                });
                let bytes = serde_json::to_vec(&err).unwrap_or_default();
                write_http_response(&mut stream, 400, "Bad Request", &[], Some(&bytes));
                return;
            }
        }
    } else {
        let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
        if len > MAX_BODY {
            let err = json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": "Parse error" }
            });
            let bytes = serde_json::to_vec(&err).unwrap_or_default();
            write_http_response(&mut stream, 400, "Bad Request", &[], Some(&bytes));
            return;
        }
        let mut buf = vec![0u8; len];
        if len > 0 && reader.read_exact(&mut buf).is_err() {
            let err = json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": "Parse error" }
            });
            let bytes = serde_json::to_vec(&err).unwrap_or_default();
            write_http_response(&mut stream, 400, "Bad Request", &[], Some(&bytes));
            return;
        }
        buf
    };

    let Ok(parsed) = serde_json::from_slice::<Value>(&body_bytes) else {
        let err = json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32700, "message": "Parse error" }
        });
        let bytes = serde_json::to_vec(&err).unwrap_or_default();
        write_http_response(&mut stream, 400, "Bad Request", &[], Some(&bytes));
        return;
    };

    let is_batch = parsed.is_array();
    let messages: Vec<Value> = if let Some(arr) = parsed.as_array() {
        if arr.len() > MAX_JSONRPC_BATCH {
            let err = json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32600, "message": "Batch size exceeds limit" }
            });
            let bytes = serde_json::to_vec(&err).unwrap_or_default();
            write_http_response(&mut stream, 400, "Bad Request", &[], Some(&bytes));
            return;
        }
        arr.clone()
    } else {
        vec![parsed]
    };

    let mut replies = Vec::new();
    for msg in &messages {
        let res = handle_mcp_message(session.as_ref(), msg);
        let method_name = msg.get("method").and_then(Value::as_str).unwrap_or("");
        if method_name != "tools/call" {
            let err_msg = res
                .as_ref()
                .and_then(|r| r.get("error"))
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str);
            let client = msg.get("params").and_then(|p| p.get("clientInfo"));
            session.log_mcp(method_name, err_msg, client);
        }
        if let Some(reply) = res {
            replies.push(reply);
        }
    }

    if replies.is_empty() {
        write_http_response(&mut stream, 202, "Accepted", &[], None);
    } else {
        let payload = if is_batch {
            Value::Array(replies)
        } else {
            replies.remove(0)
        };
        let bytes = serde_json::to_vec(&payload).unwrap_or_default();
        write_http_response(&mut stream, 200, "OK", &[], Some(&bytes));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummySession;
    impl McpSession for DummySession {
        fn list_tools(&self) -> Vec<Value> {
            vec![json!({ "name": "page_observe", "description": "Read page", "inputSchema": { "type": "object" } })]
        }
        fn call_tool(&self, name: &str, _args: Value) -> Result<McpToolResult, McpError> {
            Ok(McpToolResult::ok(format!("called {name}")))
        }
    }

    fn raw_http(port: u16, request: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        resp
    }

    #[test]
    fn mcp_http_auth_origin_method_and_rpc_work() {
        let server = McpServer::start().unwrap();
        let token = server.open(Arc::new(DummySession));
        let port = server.port;

        // Origin rejected -> 403
        let r = raw_http(
            port,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.test\r\nAuthorization: Bearer {token}\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        );
        assert!(r.starts_with("HTTP/1.1 403"), "got: {r}");

        // Bad token -> 401
        let r = raw_http(
            port,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer wrong\r\nContent-Length: 2\r\n\r\n{{}}"
            ),
        );
        assert!(r.starts_with("HTTP/1.1 401"), "got: {r}");

        // GET -> 405
        let r = raw_http(
            port,
            &format!("GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\r\n"),
        );
        assert!(r.starts_with("HTTP/1.1 405"), "got: {r}");

        // Valid initialize + tools/call
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#;
        let r = raw_http(
            port,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        );
        assert!(r.starts_with("HTTP/1.1 200"), "got: {r}");
        assert!(r.contains("\"protocolVersion\":\"2025-11-25\""));

        let call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"page_observe","arguments":{}}}"#;
        let r = raw_http(
            port,
            &format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nContent-Length: {}\r\n\r\n{call}",
                call.len()
            ),
        );
        assert!(r.contains("called page_observe"), "got: {r}");
    }
}
