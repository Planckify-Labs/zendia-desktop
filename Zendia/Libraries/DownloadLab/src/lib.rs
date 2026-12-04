// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Deterministic HTTP/1.1 Range test server with request logging and query-string fault injection for testing
//! `zendia-download-engine` and `zendia-download-server`.

pub mod ftp;
pub mod proxy;
pub mod tracker;

use percent_encoding::percent_decode_str;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// One HTTP request observed by [`LabServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub range: Option<String>,
    pub if_range: Option<String>,
    pub attempt_for_path: usize,
    pub connection_id: usize,
    /// The request body (forms and JSON posts).
    pub body: Vec<u8>,
}

/// A fixed answer for a path (and optionally an exact query), whatever the method.
#[derive(Clone, Debug)]
struct CannedResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Clone)]
struct MemoryFile {
    bytes: Arc<Vec<u8>>,
    mime_type: String,
    etag: String,
    last_modified: String,
}

struct SharedLabState {
    root_dir: Option<PathBuf>,
    files: Mutex<HashMap<String, MemoryFile>>,
    canned: Mutex<HashMap<String, CannedResponse>>,
    requests: Mutex<Vec<RecordedRequest>>,
    path_counts: Mutex<HashMap<String, usize>>,
    path_conns: Mutex<HashMap<String, usize>>,
    active_conns: AtomicUsize,
    admitted_conns: AtomicUsize,
    next_conn_id: AtomicUsize,
}

/// Running instance of the download lab HTTP/1.1 server.
pub struct LabServer {
    addr: SocketAddr,
    shared: Arc<SharedLabState>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl LabServer {
    /// Starts a new lab server bound to `127.0.0.1:0` (or `bind_addr`) with optional static `root_dir`.
    pub async fn start(bind_addr: &str, root_dir: Option<PathBuf>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(bind_addr).await?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(SharedLabState {
            root_dir,
            files: Mutex::new(HashMap::new()),
            canned: Mutex::new(HashMap::new()),
            requests: Mutex::new(Vec::new()),
            path_counts: Mutex::new(HashMap::new()),
            path_conns: Mutex::new(HashMap::new()),
            active_conns: AtomicUsize::new(0),
            admitted_conns: AtomicUsize::new(0),
            next_conn_id: AtomicUsize::new(1),
        });

        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let task_state = Arc::clone(&shared);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _peer)) = accepted else { break; };
                        let conn_state = Arc::clone(&task_state);
                        tokio::spawn(async move {
                            let _ = handle_connection(stream, conn_state).await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            addr,
            shared,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    pub fn url(&self, path_and_query: &str) -> String {
        if path_and_query.starts_with('/') {
            format!("{}{path_and_query}", self.base_url())
        } else {
            format!("{}/{path_and_query}", self.base_url())
        }
    }

    /// Registers an in-memory file at `path` (e.g. `"/sample.bin"`).
    pub fn add_file(&self, path: &str, bytes: Vec<u8>, mime_type: &str) {
        let key = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        let etag = format!("\"lab-{}-{}\"", key.trim_start_matches('/'), bytes.len());
        self.shared.files.lock().unwrap_or_else(|e| e.into_inner()).insert(
            key,
            MemoryFile {
                bytes: Arc::new(bytes),
                mime_type: mime_type.to_string(),
                etag,
                last_modified: "Wed, 01 Dec 2026 00:00:00 GMT".to_string(),
            },
        );
    }

    /// Answers `target` (a path, or a path with `?query` to match that query exactly) with `status`, `headers` and
    /// `body`, whatever the method: for site API fakes. A target with a query wins over the bare path.
    pub fn add_response(&self, target: &str, status: u16, headers: Vec<(String, String)>, body: impl Into<Vec<u8>>) {
        self.shared.canned.lock().unwrap_or_else(|e| e.into_inner()).insert(
            target.to_string(),
            CannedResponse {
                status,
                headers,
                body: body.into(),
            },
        );
    }

    /// Returns a snapshot of every HTTP request received so far.
    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.shared.requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn clear_requests(&self) {
        self.shared.requests.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.shared
            .path_counts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.shared.path_conns.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for LabServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

const DIGEST_REALM: &str = "lab@zendia";
const DIGEST_NONCE: &str = "6d1b2f0c0a5e";

/// Checks an HTTP Digest answer (MD5, `qop=auth`) to the lab's challenge.
fn digest_authorization_ok(authorization: Option<&str>, method: &str, user: &str, pass: &str) -> bool {
    use md5::{Digest, Md5};
    let Some(rest) = authorization.and_then(|a| a.strip_prefix("Digest ")) else {
        return false;
    };
    let mut fields = HashMap::new();
    for part in rest.split(',') {
        if let Some((k, v)) = part.trim().split_once('=') {
            fields.insert(k.trim().to_ascii_lowercase(), v.trim().trim_matches('"').to_string());
        }
    }
    let field = |name: &str| fields.get(name).map(String::as_str).unwrap_or("");
    let hex = |text: String| {
        Md5::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    if field("username") != user || field("realm") != DIGEST_REALM || field("nonce") != DIGEST_NONCE {
        return false;
    }
    let ha1 = hex(format!("{user}:{DIGEST_REALM}:{pass}"));
    let ha2 = hex(format!("{method}:{}", field("uri")));
    let expected = hex(format!(
        "{ha1}:{DIGEST_NONCE}:{}:{}:auth:{ha2}",
        field("nc"),
        field("cnonce")
    ));
    field("qop") == "auth" && field("response") == expected
}

/// Deterministic byte value at `offset` for `/gen/<size>/<name>` streams (with optional generation XOR mask).
pub fn virtual_stream_byte(offset: u64, xor_mask: u8) -> u8 {
    let mixed = offset
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    ((mixed >> 56) as u8) ^ xor_mask
}

/// Generates the expected byte vector of length `len` starting at `start_offset` for `/gen/<size>/<name>`.
pub fn expected_virtual_bytes(start_offset: u64, len: usize, xor_mask: u8) -> Vec<u8> {
    (0..len)
        .map(|i| virtual_stream_byte(start_offset + i as u64, xor_mask))
        .collect()
}

struct ActiveConnGuard {
    state: Arc<SharedLabState>,
    admitted: bool,
}

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.state.active_conns.fetch_sub(1, Ordering::SeqCst);
        if self.admitted {
            self.state.admitted_conns.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[derive(Default)]
struct FaultParams {
    drop_after: Option<u64>,
    drop_times: usize,
    slow_bps: Option<u64>,
    slow_first_conn_bps: Option<u64>,
    stall_first_conn_after: Option<u64>,
    stall_ms: u64,
    delay_ms: Option<u64>,
    no_ranges: bool,
    wrong_range: bool,
    change_file: bool,
    retry_503: usize,
    retry_after_secs: u64,
    retry_after_raw: Option<String>,
    max_conns: Option<usize>,
    max_conns_status: u16,
    disposition: Option<String>,
    endless: bool,
    html_error: bool,
    expired_link: bool,
    bot_check: bool,
    digest_login: Option<(String, String)>,
    corrupt_byte: Option<u64>,
    require_cookie: Option<String>,
    set_cookie: Option<String>,
    redirect_to: Option<String>,
    redirect_status: u16,
    meta_refresh_to: Option<String>,
    meta_refresh_secs: u64,
    custom_etag: Option<String>,
    custom_lm: Option<String>,
    custom_digest: Option<String>,
    custom_content_md5: Option<String>,
}

fn parse_fault_params(query: &str) -> FaultParams {
    let mut params = FaultParams {
        drop_times: 1,
        retry_after_secs: 1,
        stall_ms: 15_000,
        max_conns_status: 503,
        redirect_status: 302,
        ..FaultParams::default()
    };
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        match k {
            "drop_after" => params.drop_after = v.parse().ok(),
            "drop_times" => {
                if let Ok(n) = v.parse() {
                    params.drop_times = n;
                }
            }
            "slow" | "conn_bps" => params.slow_bps = v.parse().ok().filter(|&r| r > 0),
            "slow_first_conn" => params.slow_first_conn_bps = v.parse().ok().filter(|&r| r > 0),
            "stall_first_conn_after" => params.stall_first_conn_after = v.parse().ok(),
            "stall_ms" => {
                if let Ok(ms) = v.parse() {
                    params.stall_ms = ms;
                }
            }
            "delay_ms" => params.delay_ms = v.parse().ok(),
            "no_ranges" => params.no_ranges = v == "1" || v.eq_ignore_ascii_case("true"),
            "wrong_range" => params.wrong_range = v == "1" || v.eq_ignore_ascii_case("true"),
            "change_file" => params.change_file = v == "1" || v.eq_ignore_ascii_case("true"),
            "retry_503" => params.retry_503 = v.parse().unwrap_or(0),
            "retry_after" => params.retry_after_secs = v.parse().unwrap_or(1),
            "retry_after_date" => {
                params.retry_after_raw = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            "max_conns" => params.max_conns = v.parse().ok(),
            "max_conns_status" => params.max_conns_status = v.parse().unwrap_or(503),
            "disposition" => {
                params.disposition = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            "endless" => params.endless = v == "1" || v.eq_ignore_ascii_case("true"),
            "html_error" => params.html_error = v == "1" || v.eq_ignore_ascii_case("true"),
            "expired" => params.expired_link = v == "1" || v.eq_ignore_ascii_case("true"),
            "bot_check" => params.bot_check = v == "1" || v.eq_ignore_ascii_case("true"),
            "digest_login" => {
                let decoded = percent_decode_str(v).decode_utf8_lossy().into_owned();
                if let Some((user, pass)) = decoded.split_once(':') {
                    params.digest_login = Some((user.to_string(), pass.to_string()));
                }
            }
            "corrupt_byte" => params.corrupt_byte = v.parse().ok(),
            "require_cookie" => {
                params.require_cookie = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            "set_cookie" => {
                params.set_cookie = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            "redirect_to" | "to" => {
                params.redirect_to = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            "redirect_status" => params.redirect_status = v.parse().unwrap_or(302),
            "meta_refresh_to" => {
                params.meta_refresh_to = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            "meta_refresh_secs" => params.meta_refresh_secs = v.parse().unwrap_or(0),
            "etag" => params.custom_etag = Some(percent_decode_str(v).decode_utf8_lossy().into_owned()),
            "lm" => params.custom_lm = Some(percent_decode_str(v).decode_utf8_lossy().into_owned()),
            "digest" => params.custom_digest = Some(percent_decode_str(v).decode_utf8_lossy().into_owned()),
            "content_md5" => {
                params.custom_content_md5 = Some(percent_decode_str(v).decode_utf8_lossy().into_owned());
            }
            _ => {}
        }
    }
    params
}

enum DataSource {
    Memory(Arc<Vec<u8>>, u8),
    Virtual { total: u64, xor_mask: u8 },
    Disk { path: PathBuf, total: u64, xor_mask: u8 },
}

impl DataSource {
    fn total_len(&self) -> u64 {
        match self {
            Self::Memory(b, _) => b.len() as u64,
            Self::Virtual { total, .. } | Self::Disk { total, .. } => *total,
        }
    }
}

async fn handle_connection(mut stream: TcpStream, state: Arc<SharedLabState>) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let connection_id = state.next_conn_id.fetch_add(1, Ordering::SeqCst);
    state.active_conns.fetch_add(1, Ordering::SeqCst);
    let mut guard = ActiveConnGuard {
        state: Arc::clone(&state),
        admitted: false,
    };
    let mut assigned_conn_index_for_path: Option<usize> = None;

    let mut buf = Vec::with_capacity(4096);
    loop {
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if buf.len() > 65_536 {
                return Ok(());
            }
            let mut tmp = [0u8; 2048];
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&tmp[..n]);
        };

        let raw_head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
        buf.drain(..head_end + 4);

        let mut lines = raw_head.split("\r\n");
        let Some(req_line) = lines.next() else {
            return Ok(());
        };
        let mut req_parts = req_line.split_whitespace();
        let method = req_parts.next().unwrap_or("GET").to_string();
        let raw_target = req_parts.next().unwrap_or("/");
        let (path, query) = match raw_target.split_once('?') {
            Some((p, q)) => (p.to_string(), q.to_string()),
            None => (raw_target.to_string(), String::new()),
        };

        let mut headers = Vec::new();
        let mut range = None;
        let mut if_range = None;
        let mut cookie_hdr = None;
        let mut authorization_hdr = None;
        let mut want_close = false;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                let name = k.trim().to_string();
                let val = v.trim().to_string();
                if name.eq_ignore_ascii_case("range") {
                    range = Some(val.clone());
                } else if name.eq_ignore_ascii_case("if-range") {
                    if_range = Some(val.clone());
                } else if name.eq_ignore_ascii_case("cookie") {
                    cookie_hdr = Some(val.clone());
                } else if name.eq_ignore_ascii_case("authorization") {
                    authorization_hdr = Some(val.clone());
                } else if name.eq_ignore_ascii_case("connection") && val.to_ascii_lowercase().contains("close") {
                    want_close = true;
                }
                headers.push((name, val));
            }
        }
        let body_len = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse::<usize>().ok())
            .unwrap_or(0)
            .min(16 * 1024 * 1024);
        while buf.len() < body_len {
            let mut tmp = [0u8; 4096];
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                return Ok(());
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body: Vec<u8> = buf.drain(..body_len).collect();

        let attempt_for_path = {
            let mut counts = state.path_counts.lock().unwrap_or_else(|e| e.into_inner());
            let entry = counts.entry(path.clone()).or_insert(0);
            *entry += 1;
            *entry
        };
        let path_conn_idx = match assigned_conn_index_for_path {
            Some(idx) => idx,
            None => {
                let mut pc = state.path_conns.lock().unwrap_or_else(|e| e.into_inner());
                let entry = pc.entry(path.clone()).or_insert(0);
                *entry += 1;
                let idx = *entry;
                assigned_conn_index_for_path = Some(idx);
                idx
            }
        };

        state
            .requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(RecordedRequest {
                method: method.clone(),
                path: path.clone(),
                query: query.clone(),
                headers,
                range: range.clone(),
                if_range: if_range.clone(),
                attempt_for_path,
                connection_id,
                body,
            });

        let canned = {
            let map = state.canned.lock().unwrap_or_else(|e| e.into_inner());
            map.get(&format!("{path}?{query}")).or_else(|| map.get(&path)).cloned()
        };
        if let Some(c) = canned {
            let mut head = format!("HTTP/1.1 {} Lab\r\nContent-Length: {}\r\n", c.status, c.body.len());
            for (k, v) in &c.headers {
                head.push_str(&format!("{k}: {v}\r\n"));
            }
            if want_close {
                head.push_str("Connection: close\r\n");
            }
            head.push_str("\r\n");
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&c.body).await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        let faults = parse_fault_params(&query);
        if let Some(delay_ms) = faults.delay_ms {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        }

        if let Some(max_c) = faults.max_conns
            && !guard.admitted
        {
            let mut cur = state.admitted_conns.load(Ordering::SeqCst);
            let mut got_slot = false;
            while cur < max_c {
                match state
                    .admitted_conns
                    .compare_exchange(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst)
                {
                    Ok(_) => {
                        guard.admitted = true;
                        got_slot = true;
                        break;
                    }
                    Err(actual) => cur = actual,
                }
            }
            if !got_slot {
                if faults.max_conns_status == 0 {
                    // Simulate abrupt TCP reset / EOF when exceeding host limit.
                    return Ok(());
                }
                let code = faults.max_conns_status;
                let reason = if code == 429 {
                    "Too Many Requests"
                } else {
                    "Service Unavailable"
                };
                let retry_hdr = faults
                    .retry_after_raw
                    .clone()
                    .unwrap_or_else(|| faults.retry_after_secs.to_string());
                let resp = format!(
                    "HTTP/1.1 {code} {reason}\r\nRetry-After: {retry_hdr}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
                );
                stream.write_all(resp.as_bytes()).await?;
                stream.flush().await?;
                return Ok(());
            }
        }

        if (path == "/redirect" || faults.redirect_to.is_some())
            && let Some(loc) = &faults.redirect_to
        {
            let status = faults.redirect_status;
            let mut resp = format!("HTTP/1.1 {status} Found\r\nLocation: {loc}\r\nContent-Length: 0\r\n");
            if let Some(sc) = &faults.set_cookie {
                resp.push_str(&format!("Set-Cookie: {sc}\r\n"));
            }
            resp.push_str("\r\n");
            stream.write_all(resp.as_bytes()).await?;
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        if (path == "/waiting-page" || faults.meta_refresh_to.is_some())
            && let Some(target) = &faults.meta_refresh_to
        {
            let body = format!(
                "<!DOCTYPE html><html><head><meta http-equiv=\"refresh\" content=\"{}; url={target}\"><title>Preparing download</title></head><body>Your download will start shortly...</body></html>",
                faults.meta_refresh_secs
            );
            let mut resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n",
                body.len()
            );
            if let Some(sc) = &faults.set_cookie {
                resp.push_str(&format!("Set-Cookie: {sc}\r\n"));
            }
            resp.push_str("\r\n");
            stream.write_all(resp.as_bytes()).await?;
            if method != "HEAD" {
                stream.write_all(body.as_bytes()).await?;
            }
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        if let Some(req_cookie) = &faults.require_cookie {
            let has_cookie = cookie_hdr
                .as_deref()
                .is_some_and(|c| c.split(';').any(|part| part.trim() == req_cookie.trim()));
            if !has_cookie {
                let body =
                    b"<!DOCTYPE html><html><head><title>Sign in</title></head><body>Session required</body></html>";
                let resp = format!(
                    "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await?;
                if method != "HEAD" {
                    stream.write_all(body).await?;
                }
                stream.flush().await?;
                if want_close {
                    return Ok(());
                }
                continue;
            }
        }

        if let Some((user, pass)) = &faults.digest_login
            && !digest_authorization_ok(authorization_hdr.as_deref(), &method, user, pass)
        {
            let body = b"Sign in";
            let resp = format!(
                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"{DIGEST_REALM}\"\r\nWWW-Authenticate: Digest realm=\"{DIGEST_REALM}\", nonce=\"{DIGEST_NONCE}\", opaque=\"lab\", qop=\"auth\", algorithm=MD5\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await?;
            if method != "HEAD" {
                stream.write_all(body).await?;
            }
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        if faults.bot_check {
            let body = b"<!DOCTYPE html><html><head><title>Just a moment</title></head><body>Checking your browser</body></html>";
            let resp = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Type: text/html; charset=utf-8\r\ncf-mitigated: challenge\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await?;
            if method != "HEAD" {
                stream.write_all(body).await?;
            }
            stream.flush().await?;
            return Ok(());
        }

        if faults.expired_link {
            let body = b"Link expired";
            let resp = format!(
                "HTTP/1.1 410 Gone\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await?;
            if method != "HEAD" {
                stream.write_all(body).await?;
            }
            stream.flush().await?;
            return Ok(());
        }

        if faults.html_error {
            let body = b"<!DOCTYPE html><html><head><title>Download Error - Sign In</title></head><body><h1>Please sign in to continue</h1><form action=\"/login\"></form></body></html>";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await?;
            if method != "HEAD" {
                stream.write_all(body).await?;
            }
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        if attempt_for_path <= faults.retry_503 {
            let retry_hdr = faults
                .retry_after_raw
                .clone()
                .unwrap_or_else(|| faults.retry_after_secs.to_string());
            let resp =
                format!("HTTP/1.1 503 Service Unavailable\r\nRetry-After: {retry_hdr}\r\nContent-Length: 0\r\n\r\n");
            stream.write_all(resp.as_bytes()).await?;
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        if faults.endless {
            let rate = faults.slow_bps.unwrap_or(256 * 1024);
            let mut resp_head = "HTTP/1.1 200 OK\r\nContent-Type: audio/mpeg\r\nAccept-Ranges: none\r\nicy-name: Zendia Lab Live Stream\r\nConnection: close\r\n".to_string();
            if let Some(cd) = &faults.disposition {
                resp_head.push_str(&format!("Content-Disposition: {cd}\r\n"));
            }
            resp_head.push_str("\r\n");
            stream.write_all(resp_head.as_bytes()).await?;
            stream.flush().await?;
            if method == "HEAD" {
                return Ok(());
            }
            let endless_src = DataSource::Virtual {
                total: u64::MAX,
                xor_mask: 0,
            };
            let _ = stream_body(&mut stream, &endless_src, 0, u64::MAX / 2, Some(rate), None).await;
            return Ok(());
        }

        let generation = if faults.change_file && attempt_for_path >= 2 {
            2u32
        } else {
            1u32
        };
        let xor_mask = if generation == 1 { 0x00 } else { 0x5A };

        let Some((source, mime_type, base_etag, base_lm)) = resolve_resource(&state, &path, xor_mask).await else {
            let body = b"Not Found";
            let resp = format!(
                "HTTP/1.1 404 Not Found\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await?;
            if method != "HEAD" {
                stream.write_all(body).await?;
            }
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        };

        let etag = if let Some(custom) = &faults.custom_etag {
            custom.clone()
        } else if generation == 1 {
            base_etag
        } else {
            format!("\"gen-{generation}-{}\"", source.total_len())
        };
        let last_modified = if let Some(custom) = &faults.custom_lm {
            custom.clone()
        } else if generation == 1 {
            base_lm
        } else {
            "Wed, 01 Dec 2026 00:05:00 GMT".to_string()
        };

        let total = source.total_len();
        let if_range_matches = match if_range.as_deref().map(str::trim) {
            None => true,
            Some(validator) => validator == etag || validator == last_modified,
        };

        let parsed_range = if !faults.no_ranges && if_range_matches {
            range.as_deref().and_then(|r| parse_request_range(r, total))
        } else {
            None
        };

        if !faults.no_ranges && if_range_matches && range.is_some() && parsed_range.is_none() && total > 0 {
            let resp = format!(
                "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\n\r\n"
            );
            stream.write_all(resp.as_bytes()).await?;
            stream.flush().await?;
            if want_close {
                return Ok(());
            }
            continue;
        }

        let (status_line, start, end_inclusive, send_partial) = match parsed_range {
            Some((s, e)) => ("HTTP/1.1 206 Partial Content", s, e, true),
            None => ("HTTP/1.1 200 OK", 0, total.saturating_sub(1), false),
        };
        let body_len = if total == 0 { 0 } else { end_inclusive - start + 1 };

        let mut resp_head = format!(
            "{status_line}\r\nContent-Type: {mime_type}\r\nContent-Length: {body_len}\r\nETag: {etag}\r\nLast-Modified: {last_modified}\r\n"
        );
        if !faults.no_ranges {
            resp_head.push_str("Accept-Ranges: bytes\r\n");
        } else {
            resp_head.push_str("Accept-Ranges: none\r\n");
        }
        if send_partial || faults.wrong_range {
            if faults.wrong_range {
                let bogus_start = start.saturating_add(1024);
                let bogus_end = bogus_start.saturating_add(body_len.saturating_sub(1));
                resp_head.push_str(&format!(
                    "Content-Range: bytes {bogus_start}-{bogus_end}/{}\r\n",
                    total.max(bogus_end + 1)
                ));
            } else {
                resp_head.push_str(&format!("Content-Range: bytes {start}-{end_inclusive}/{total}\r\n"));
            }
        }
        if let Some(cd) = &faults.disposition {
            resp_head.push_str(&format!("Content-Disposition: {cd}\r\n"));
        }
        if let Some(sc) = &faults.set_cookie {
            resp_head.push_str(&format!("Set-Cookie: {sc}\r\n"));
        }
        if let Some(dg) = &faults.custom_digest {
            resp_head.push_str(&format!("Digest: {dg}\r\n"));
        }
        if let Some(md5_hdr) = &faults.custom_content_md5 {
            resp_head.push_str(&format!("Content-MD5: {md5_hdr}\r\n"));
        }
        resp_head.push_str("\r\n");

        stream.write_all(resp_head.as_bytes()).await?;
        stream.flush().await?;

        if method == "HEAD" || body_len == 0 {
            if want_close {
                return Ok(());
            }
            continue;
        }

        let effective_slow_bps = if path_conn_idx == 1 && faults.slow_first_conn_bps.is_some() {
            faults.slow_first_conn_bps
        } else {
            faults.slow_bps
        };

        if path_conn_idx == 1
            && let Some(stall_after) = faults.stall_first_conn_after
        {
            let before_stall = stall_after.min(body_len);
            if before_stall > 0 {
                stream_body(
                    &mut stream,
                    &source,
                    start,
                    before_stall,
                    effective_slow_bps,
                    faults.corrupt_byte,
                )
                .await?;
                stream.flush().await?;
            }
            tokio::time::sleep(Duration::from_millis(faults.stall_ms)).await;
            return Ok(());
        }

        let should_drop_early = faults.drop_after.filter(|_| attempt_for_path <= faults.drop_times);
        let max_to_send = match should_drop_early {
            Some(limit) => limit.min(body_len),
            None => body_len,
        };

        stream_body(
            &mut stream,
            &source,
            start,
            max_to_send,
            effective_slow_bps,
            faults.corrupt_byte,
        )
        .await?;
        stream.flush().await?;

        if should_drop_early.is_some() && max_to_send < body_len {
            // Abruptly close socket to simulate mid-stream TCP drop!
            return Ok(());
        }
        if want_close {
            return Ok(());
        }
    }
}

async fn resolve_resource(
    state: &SharedLabState,
    path: &str,
    xor_mask: u8,
) -> Option<(DataSource, String, String, String)> {
    if let Some(mem) = state.files.lock().unwrap_or_else(|e| e.into_inner()).get(path).cloned() {
        return Some((
            DataSource::Memory(mem.bytes, xor_mask),
            mem.mime_type,
            mem.etag,
            mem.last_modified,
        ));
    }

    // Virtual deterministic byte stream `/gen/<size>/<filename>`
    if let Some(rest) = path.strip_prefix("/gen/") {
        let (size_str, name_part) = rest.split_once('/').unwrap_or((rest, "stream.bin"));
        if let Ok(total) = size_str.parse::<u64>() {
            let mime = guess_mime(name_part);
            let etag = format!("\"gen-1-{total}-{name_part}\"");
            let lm = "Wed, 01 Dec 2026 00:00:00 GMT".to_string();
            return Some((DataSource::Virtual { total, xor_mask }, mime.to_string(), etag, lm));
        }
    }

    if let Some(root) = &state.root_dir {
        let decoded = percent_decode_str(path.trim_start_matches('/'))
            .decode_utf8_lossy()
            .into_owned();
        let rel = Path::new(if decoded.is_empty() { "index.html" } else { &decoded });
        if rel.components().all(|c| matches!(c, Component::Normal(_))) {
            let full = root.join(rel);
            if let Ok(meta) = tokio::fs::metadata(&full).await
                && meta.is_file()
            {
                let total = meta.len();
                let mime = guess_mime(&full.to_string_lossy());
                let etag = format!("\"disk-1-{total}\"");
                let lm = "Wed, 01 Dec 2026 00:00:00 GMT".to_string();
                return Some((
                    DataSource::Disk {
                        path: full,
                        total,
                        xor_mask,
                    },
                    mime.to_string(),
                    etag,
                    lm,
                ));
            }
        }
    }

    None
}

fn guess_mime(name: &str) -> &'static str {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".html") || lower.ends_with(".htm") {
        "text/html; charset=utf-8"
    } else if lower.ends_with(".txt") {
        "text/plain; charset=utf-8"
    } else if lower.ends_with(".json") {
        "application/json"
    } else if lower.ends_with(".pdf") {
        "application/pdf"
    } else if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".zip") {
        "application/zip"
    } else if lower.ends_with(".gz") {
        "application/gzip"
    } else if lower.ends_with(".mp3") {
        "audio/mpeg"
    } else {
        "application/octet-stream"
    }
}

fn parse_request_range(raw: &str, total: u64) -> Option<(u64, u64)> {
    if total == 0 {
        return None;
    }
    let rest = raw.trim().strip_prefix("bytes=")?;
    let first = rest.split(',').next()?.trim();
    let (start_s, end_s) = first.split_once('-')?;
    if start_s.is_empty() {
        let suffix: u64 = end_s.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total.saturating_sub(suffix);
        Some((start, total - 1))
    } else {
        let start: u64 = start_s.parse().ok()?;
        if start >= total {
            return None;
        }
        let end = if end_s.is_empty() {
            total - 1
        } else {
            end_s.parse::<u64>().ok()?.min(total - 1)
        };
        (end >= start).then_some((start, end))
    }
}

async fn stream_body(
    stream: &mut TcpStream,
    source: &DataSource,
    start: u64,
    bytes_to_send: u64,
    slow_bps: Option<u64>,
    corrupt_byte: Option<u64>,
) -> std::io::Result<()> {
    let chunk_cap: usize = match slow_bps {
        Some(rate) => (rate / 50).clamp(512, 16 * 1024) as usize,
        None => 64 * 1024,
    };
    let mut buf = vec![0u8; chunk_cap];
    let mut disk_file = match source {
        DataSource::Disk { path, .. } => {
            let mut f = tokio::fs::File::open(path).await?;
            f.seek(SeekFrom::Start(start)).await?;
            Some(f)
        }
        _ => None,
    };

    let started = Instant::now();
    let mut sent: u64 = 0;

    while sent < bytes_to_send {
        let n = ((bytes_to_send - sent).min(buf.len() as u64)) as usize;
        let cur_offset = start + sent;
        match source {
            DataSource::Memory(data, mask) => {
                for i in 0..n {
                    buf[i] = data[(cur_offset as usize) + i] ^ *mask;
                }
            }
            DataSource::Virtual { xor_mask, .. } => {
                for (i, slot) in buf[..n].iter_mut().enumerate() {
                    *slot = virtual_stream_byte(cur_offset + i as u64, *xor_mask);
                }
            }
            DataSource::Disk { xor_mask, .. } => {
                let f = disk_file.as_mut().expect("opened disk file");
                f.read_exact(&mut buf[..n]).await?;
                if *xor_mask != 0 {
                    for slot in &mut buf[..n] {
                        *slot ^= *xor_mask;
                    }
                }
            }
        }

        if let Some(bad_offset) = corrupt_byte
            && bad_offset >= cur_offset
            && bad_offset < cur_offset + (n as u64)
        {
            buf[(bad_offset - cur_offset) as usize] ^= 0xFF;
        }

        stream.write_all(&buf[..n]).await?;
        sent += n as u64;

        if let Some(rate) = slow_bps {
            let ideal_secs = sent as f64 / rate as f64;
            let actual_secs = started.elapsed().as_secs_f64();
            if ideal_secs > actual_secs {
                tokio::time::sleep(Duration::from_secs_f64(ideal_secs - actual_secs)).await;
            }
        }
    }
    Ok(())
}
