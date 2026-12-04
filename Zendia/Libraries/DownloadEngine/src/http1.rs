// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Minimal HTTP/1.1 client over [`Connector`], designed so each D1 segment worker owns one persistent TCP/TLS
//! connection with exact control over `Range`, `If-Range`, `Content-Range`, chunked transfer encoding, cookie jars,
//! `<meta http-equiv="refresh">` waiting pages, and redirects.

use crate::connect::{ConnectedStream, Connector, TlsMode};
use crate::error::EngineError;
use crate::fault::{CookieJar, may_forward_origin_credentials, parse_meta_refresh, parse_retry_after_at};
use crate::ftp::FtpBodyReader;
use std::net::IpAddr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 10;
const MAX_WAITING_PAGE_HOPS: usize = 3;

/// Parsed HTTP `Content-Range: bytes <start>-<end>/<total|*>` header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentRange {
    pub start: u64,
    pub end: u64,
    pub total: Option<u64>,
}

/// Parsed HTTP/1.1 response status and headers.
#[derive(Clone, Debug, Default)]
pub struct ResponseHead {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub content_length: Option<u64>,
    pub chunked: bool,
    pub accepts_ranges: bool,
    pub accepts_ranges_none: bool,
    pub raw_content_range: Option<String>,
    pub content_range: Option<ContentRange>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_disposition: Option<String>,
    pub mime_type: Option<String>,
    pub location: Option<String>,
    pub retry_after_secs: Option<u64>,
    pub connection_close: bool,
}

impl ResponseHead {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Parses an HTTP `Content-Range` value such as `"bytes 0-1023/2048"` or `"bytes 500-999/*"`.
pub fn parse_content_range(raw: &str) -> Option<ContentRange> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))?;
    let (range_part, total_part) = rest.trim().split_once('/')?;
    let (start_s, end_s) = range_part.trim().split_once('-')?;
    let start: u64 = start_s.trim().parse().ok()?;
    let end: u64 = end_s.trim().parse().ok()?;
    if end < start {
        return None;
    }
    let total = if total_part.trim() == "*" {
        None
    } else {
        let parsed: u64 = total_part.trim().parse().ok()?;
        if parsed <= end {
            return None;
        }
        Some(parsed)
    };
    Some(ContentRange { start, end, total })
}

/// Parses a `Retry-After` header as seconds (supporting both delta-seconds and HTTP-dates).
pub fn parse_retry_after(raw: &str) -> Option<u64> {
    parse_retry_after_at(raw, now_unix_secs())
}

/// Returns a strong validator suitable for an `If-Range` request header (RFC 9110 §13.1.5 forbids weak ETags in
/// `If-Range`, falling back to `Last-Modified` when only a weak ETag is present).
pub fn select_if_range_validator(etag: Option<&str>, last_modified: Option<&str>) -> Option<String> {
    if let Some(tag) = etag.map(str::trim).filter(|t| !t.is_empty())
        && !tag.starts_with("W/")
        && !tag.starts_with("w/")
    {
        return Some(tag.to_string());
    }
    last_modified
        .map(str::trim)
        .filter(|lm| !lm.is_empty())
        .map(ToString::to_string)
}

/// Opens a single fresh [`Http1Connection`] to `url`'s origin via `connector`.
pub async fn connect_http1(connector: &dyn Connector, url: &Url) -> Result<Http1Connection, EngineError> {
    let tls = match url.scheme() {
        "http" => TlsMode::Plain,
        "https" => TlsMode::Tls,
        other => {
            return Err(EngineError::protocol(format!(
                "unsupported URL scheme `{other}` in HTTP engine"
            )));
        }
    };
    let host = url
        .host_str()
        .ok_or_else(|| EngineError::protocol(format!("URL missing host: `{url}`")))?;
    let port = url.port_or_known_default().unwrap_or(match tls {
        TlsMode::Plain => 80,
        TlsMode::Tls => 443,
    });
    let stream = connector.connect(host, port, tls).await?;
    Ok(Http1Connection::new(stream))
}

/// Persistent-capable HTTP/1.1 client connection with read-ahead buffer.
pub struct Http1Connection {
    conn: ConnectedStream,
    buf: Vec<u8>,
    pos: usize,
}

impl Http1Connection {
    pub fn new(conn: ConnectedStream) -> Self {
        Self {
            conn,
            buf: Vec::with_capacity(32 * 1024),
            pos: 0,
        }
    }

    pub fn remote_addr(&self) -> Option<IpAddr> {
        self.conn.remote_addr
    }

    pub async fn send_request(
        &mut self,
        method: &str,
        url: &Url,
        headers: &[(String, String)],
    ) -> Result<ResponseHead, EngineError> {
        self.send_request_with_body(method, url, headers, None).await
    }

    /// Like [`Self::send_request`], with a request body (sent with its `Content-Length`).
    pub async fn send_request_with_body(
        &mut self,
        method: &str,
        url: &Url,
        headers: &[(String, String)],
        body: Option<&[u8]>,
    ) -> Result<ResponseHead, EngineError> {
        let host = url
            .host_str()
            .ok_or_else(|| EngineError::protocol(format!("URL missing host: `{url}`")))?;
        let default_port = match url.scheme() {
            "https" => 443,
            _ => 80,
        };
        let host_header = match url.port() {
            Some(port) if port != default_port => {
                if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]:{port}")
                } else {
                    format!("{host}:{port}")
                }
            }
            _ => {
                if host.contains(':') && !host.starts_with('[') {
                    format!("[{host}]")
                } else {
                    host.to_string()
                }
            }
        };

        let mut target = if url.path().is_empty() {
            "/".to_string()
        } else {
            url.path().to_string()
        };
        if let Some(q) = url.query() {
            target.push('?');
            target.push_str(q);
        }

        // A plain HTTP forward proxy takes the absolute URL as the request target (RFC 9112 section 3.2.2).
        let mut proxy_authorization = None;
        if let Some(forward) = &self.conn.http_proxy_forward {
            let mut absolute = url.clone();
            absolute.set_fragment(None);
            target = absolute.to_string();
            proxy_authorization = forward.proxy_authorization.clone();
        }

        let mut req = format!("{method} {target} HTTP/1.1\r\nHost: {host_header}\r\n");
        if let Some(auth) = proxy_authorization {
            req.push_str("Proxy-Authorization: ");
            req.push_str(&auth);
            req.push_str("\r\n");
        }
        let mut has_ua = false;
        let mut has_accept = false;
        let mut has_conn = false;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("host") || k.contains(['\r', '\n']) || v.contains(['\r', '\n']) {
                continue;
            }
            if k.eq_ignore_ascii_case("user-agent") {
                has_ua = true;
            } else if k.eq_ignore_ascii_case("accept") {
                has_accept = true;
            } else if k.eq_ignore_ascii_case("connection") {
                has_conn = true;
            }
            req.push_str(k);
            req.push_str(": ");
            req.push_str(v);
            req.push_str("\r\n");
        }
        if !has_ua {
            req.push_str("User-Agent: Zendia/0.1\r\n");
        }
        if !has_accept {
            req.push_str("Accept: */*\r\n");
        }
        if !has_conn {
            req.push_str("Connection: keep-alive\r\n");
        }
        if let Some(body) = body {
            req.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        req.push_str("\r\n");

        self.conn
            .stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| EngineError::io("sending HTTP request", &e))?;
        if let Some(body) = body {
            self.conn
                .stream
                .write_all(body)
                .await
                .map_err(|e| EngineError::io("sending HTTP request body", &e))?;
        }
        self.conn
            .stream
            .flush()
            .await
            .map_err(|e| EngineError::io("flushing HTTP request", &e))?;

        loop {
            let head = self.read_response_head().await?;
            if (100..200).contains(&head.status) && head.status != 101 {
                continue;
            }
            return Ok(head);
        }
    }

    async fn read_response_head(&mut self) -> Result<ResponseHead, EngineError> {
        let now_unix = now_unix_secs();
        let header_bytes = loop {
            if let Some(end_offset) = find_double_crlf(&self.buf[self.pos..]) {
                let end = self.pos + end_offset;
                let slice = self.buf[self.pos..end].to_vec();
                self.pos = end + 4;
                self.compact_if_empty();
                break slice;
            }
            if self.buf.len() - self.pos > MAX_HEADER_BYTES {
                return Err(EngineError::protocol("HTTP response header exceeded 64 KiB"));
            }
            let mut tmp = [0u8; 4096];
            let n = self
                .conn
                .stream
                .read(&mut tmp)
                .await
                .map_err(|e| EngineError::io("reading HTTP response headers", &e))?;
            if n == 0 {
                return Err(EngineError::network("server closed connection before sending headers"));
            }
            self.buf.extend_from_slice(&tmp[..n]);
        };

        let text = String::from_utf8_lossy(&header_bytes);
        let mut lines = text.split("\r\n");
        let status_line = lines
            .next()
            .ok_or_else(|| EngineError::protocol("missing HTTP status line"))?;
        let mut parts = status_line.split_whitespace();
        let http_ver = parts
            .next()
            .ok_or_else(|| EngineError::protocol("malformed HTTP status line"))?;
        if !http_ver.starts_with("HTTP/1.") {
            return Err(EngineError::protocol(format!("unsupported HTTP version `{http_ver}`")));
        }
        let status: u16 = parts
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| EngineError::protocol(format!("invalid HTTP status in `{status_line}`")))?;

        let mut headers = Vec::new();
        let mut content_length = None;
        let mut chunked = false;
        let mut accepts_ranges = false;
        let mut accepts_ranges_none = false;
        let mut raw_content_range = None;
        let mut content_range = None;
        let mut etag = None;
        let mut last_modified = None;
        let mut content_disposition = None;
        let mut mime_type = None;
        let mut location = None;
        let mut retry_after_secs = None;
        let mut connection_close = http_ver == "HTTP/1.0";

        for line in lines {
            if line.is_empty() {
                continue;
            }
            let Some((raw_name, raw_val)) = line.split_once(':') else {
                continue;
            };
            let name = raw_name.trim().to_string();
            let val = raw_val.trim().to_string();
            if name.eq_ignore_ascii_case("content-length") {
                if let Ok(len) = val.parse::<u64>() {
                    content_length = Some(len);
                }
            } else if name.eq_ignore_ascii_case("transfer-encoding") {
                if val.to_ascii_lowercase().contains("chunked") {
                    chunked = true;
                }
            } else if name.eq_ignore_ascii_case("accept-ranges") {
                if val.split(',').any(|token| token.trim().eq_ignore_ascii_case("bytes")) {
                    accepts_ranges = true;
                } else if val.trim().eq_ignore_ascii_case("none") {
                    accepts_ranges_none = true;
                }
            } else if name.eq_ignore_ascii_case("content-range") {
                raw_content_range = Some(val.clone());
                content_range = parse_content_range(&val);
                if content_range.is_some() {
                    accepts_ranges = true;
                }
            } else if name.eq_ignore_ascii_case("etag") {
                etag = Some(val.clone());
            } else if name.eq_ignore_ascii_case("last-modified") {
                last_modified = Some(val.clone());
            } else if name.eq_ignore_ascii_case("content-disposition") {
                content_disposition = Some(val.clone());
            } else if name.eq_ignore_ascii_case("content-type") {
                let bare = val.split(';').next().unwrap_or(&val).trim();
                if !bare.is_empty() {
                    mime_type = Some(bare.to_ascii_lowercase());
                }
            } else if name.eq_ignore_ascii_case("location") {
                location = Some(val.clone());
            } else if name.eq_ignore_ascii_case("retry-after") {
                retry_after_secs = parse_retry_after_at(&val, now_unix);
            } else if name.eq_ignore_ascii_case("connection") {
                if val.to_ascii_lowercase().contains("close") {
                    connection_close = true;
                } else if val.to_ascii_lowercase().contains("keep-alive") {
                    connection_close = false;
                }
            }
            headers.push((name, val));
        }

        if accepts_ranges_none && status != 206 {
            accepts_ranges = false;
        }
        if chunked {
            content_length = None;
        }

        Ok(ResponseHead {
            status,
            headers,
            content_length,
            chunked,
            accepts_ranges,
            accepts_ranges_none,
            raw_content_range,
            content_range,
            etag,
            last_modified,
            content_disposition,
            mime_type,
            location,
            retry_after_secs,
            connection_close,
        })
    }

    fn compact_if_empty(&mut self) {
        if self.pos >= self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos > 32 * 1024 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
    }

    async fn read_raw_some(&mut self, out: &mut [u8]) -> Result<usize, EngineError> {
        if self.pos < self.buf.len() {
            let avail = (self.buf.len() - self.pos).min(out.len());
            out[..avail].copy_from_slice(&self.buf[self.pos..self.pos + avail]);
            self.pos += avail;
            self.compact_if_empty();
            return Ok(avail);
        }
        self.conn
            .stream
            .read(out)
            .await
            .map_err(|e| EngineError::io("reading HTTP body", &e))
    }

    async fn read_crlf_line(&mut self) -> Result<String, EngineError> {
        loop {
            if let Some(rel) = self.buf[self.pos..].windows(2).position(|w| w == b"\r\n") {
                let end = self.pos + rel;
                let line = String::from_utf8_lossy(&self.buf[self.pos..end]).into_owned();
                self.pos = end + 2;
                self.compact_if_empty();
                return Ok(line);
            }
            if self.buf.len() - self.pos > 8192 {
                return Err(EngineError::protocol("chunk header line too long"));
            }
            let mut tmp = [0u8; 2048];
            let n = self
                .conn
                .stream
                .read(&mut tmp)
                .await
                .map_err(|e| EngineError::io("reading chunked framing", &e))?;
            if n == 0 {
                return Err(EngineError::network("unexpected EOF inside chunked transfer"));
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
    }

    async fn read_exact_bytes(&mut self, mut remaining: usize) -> Result<(), EngineError> {
        let mut scratch = [0u8; 256];
        while remaining > 0 {
            let want = remaining.min(scratch.len());
            let n = self.read_raw_some(&mut scratch[..want]).await?;
            if n == 0 {
                return Err(EngineError::network("unexpected EOF reading chunk terminator"));
            }
            remaining -= n;
        }
        Ok(())
    }
}

fn find_double_crlf(haystack: &[u8]) -> Option<usize> {
    haystack.windows(4).position(|w| w == b"\r\n\r\n")
}

enum BodyFraming {
    Empty,
    FixedLength { remaining: u64 },
    Chunked { chunk_remaining: u64, done: bool },
    CloseDelimited { done: bool },
}

/// Streams decoded HTTP/1.1 body bytes from an [`Http1Connection`].
pub struct HttpBodyReader {
    conn: Http1Connection,
    framing: BodyFraming,
    connection_close: bool,
}

impl HttpBodyReader {
    pub fn new(conn: Http1Connection, method: &str, head: &ResponseHead) -> Self {
        let framing = if method.eq_ignore_ascii_case("HEAD")
            || matches!(head.status, 204 | 304)
            || (100..200).contains(&head.status)
        {
            BodyFraming::Empty
        } else if head.chunked {
            BodyFraming::Chunked {
                chunk_remaining: 0,
                done: false,
            }
        } else if let Some(len) = head.content_length {
            if len == 0 {
                BodyFraming::Empty
            } else {
                BodyFraming::FixedLength { remaining: len }
            }
        } else {
            BodyFraming::CloseDelimited { done: false }
        };
        Self {
            conn,
            framing,
            connection_close: head.connection_close,
        }
    }

    /// Reads the next chunk of body bytes into `out`, returning `Ok(0)` only on clean body completion.
    pub async fn read_chunk(&mut self, out: &mut [u8]) -> Result<usize, EngineError> {
        match &mut self.framing {
            BodyFraming::Empty => Ok(0),
            BodyFraming::FixedLength { remaining } => {
                if *remaining == 0 {
                    return Ok(0);
                }
                let cap = (*remaining).min(out.len() as u64) as usize;
                let n = self.conn.read_raw_some(&mut out[..cap]).await?;
                if n == 0 {
                    return Err(EngineError::network(format!(
                        "connection closed prematurely ({remaining} bytes still expected)"
                    )));
                }
                *remaining -= n as u64;
                Ok(n)
            }
            BodyFraming::Chunked { chunk_remaining, done } => {
                if *done {
                    return Ok(0);
                }
                if *chunk_remaining == 0 {
                    let line = self.conn.read_crlf_line().await?;
                    let hex_part = line.split(';').next().unwrap_or(&line).trim();
                    let size = u64::from_str_radix(hex_part, 16)
                        .map_err(|_| EngineError::protocol(format!("invalid chunk size `{hex_part}`")))?;
                    if size == 0 {
                        loop {
                            let trailer = self.conn.read_crlf_line().await?;
                            if trailer.is_empty() {
                                break;
                            }
                        }
                        *done = true;
                        return Ok(0);
                    }
                    *chunk_remaining = size;
                }
                let cap = (*chunk_remaining).min(out.len() as u64) as usize;
                let n = self.conn.read_raw_some(&mut out[..cap]).await?;
                if n == 0 {
                    return Err(EngineError::network("unexpected EOF inside chunk body"));
                }
                *chunk_remaining -= n as u64;
                if *chunk_remaining == 0 {
                    self.conn.read_exact_bytes(2).await?;
                }
                Ok(n)
            }
            BodyFraming::CloseDelimited { done } => {
                if *done {
                    return Ok(0);
                }
                let n = self.conn.read_raw_some(out).await?;
                if n == 0 {
                    *done = true;
                }
                Ok(n)
            }
        }
    }

    pub fn remaining_fixed_bytes(&self) -> Option<u64> {
        match self.framing {
            BodyFraming::Empty => Some(0),
            BodyFraming::FixedLength { remaining } => Some(remaining),
            _ => None,
        }
    }

    /// Returns the underlying persistent [`Http1Connection`] if the body finished cleanly and keep-alive is active.
    pub fn into_reusable_connection(self) -> Option<Http1Connection> {
        let finished = match self.framing {
            BodyFraming::Empty => true,
            BodyFraming::FixedLength { remaining } => remaining == 0,
            BodyFraming::Chunked { done, .. } => done,
            BodyFraming::CloseDelimited { .. } => false,
        };
        if finished && !self.connection_close {
            Some(self.conn)
        } else {
            None
        }
    }

    /// Drains up to `max_drain_bytes` of unconsumed fixed-length body so a connection shortened near its end can still
    /// be reused for the next HTTP/1.1 keep-alive request.
    pub async fn drain_and_into_reusable(mut self, max_drain_bytes: u64) -> Option<Http1Connection> {
        if self.connection_close {
            return None;
        }
        if let Some(mut rem) = self.remaining_fixed_bytes() {
            if rem > max_drain_bytes {
                return None;
            }
            let mut scratch = [0u8; 8192];
            while rem > 0 {
                let want = (rem as usize).min(scratch.len());
                match self.read_chunk(&mut scratch[..want]).await {
                    Ok(0) | Err(_) => return None,
                    Ok(n) => rem -= n as u64,
                }
            }
        }
        self.into_reusable_connection()
    }
}

/// Body reader with an optional prefetched prefix (used so probing can sniff the first few KiB for `<meta refresh>` or
/// HTML error pages without losing byte `0..n` when streaming the real file).
pub struct PrefetchedBodyReader {
    prefix: Vec<u8>,
    prefix_pos: usize,
    inner: BodySource,
}

/// Where body bytes come from: an HTTP/1.1 response, or an FTP data connection.
enum BodySource {
    Http(HttpBodyReader),
    Ftp(FtpBodyReader),
}

impl BodySource {
    async fn read_chunk(&mut self, out: &mut [u8]) -> Result<usize, EngineError> {
        match self {
            Self::Http(r) => r.read_chunk(out).await,
            Self::Ftp(r) => r.read_chunk(out).await,
        }
    }
}

impl PrefetchedBodyReader {
    pub fn new(inner: HttpBodyReader) -> Self {
        Self {
            prefix: Vec::new(),
            prefix_pos: 0,
            inner: BodySource::Http(inner),
        }
    }

    pub fn from_ftp(inner: FtpBodyReader) -> Self {
        Self {
            prefix: Vec::new(),
            prefix_pos: 0,
            inner: BodySource::Ftp(inner),
        }
    }

    /// Reads up to `target_len` initial body bytes into the internal prefix buffer and returns a slice of them.
    pub async fn peek_initial(&mut self, target_len: usize) -> Result<&[u8], EngineError> {
        let mut tmp = [0u8; 1024];
        while self.prefix.len() - self.prefix_pos < target_len {
            let want = (target_len - (self.prefix.len() - self.prefix_pos)).min(tmp.len());
            let n = self.inner.read_chunk(&mut tmp[..want]).await?;
            if n == 0 {
                break;
            }
            self.prefix.extend_from_slice(&tmp[..n]);
            // Once we have at least one chunk (e.g. an HTML head or binary magic), don't block waiting for slow streams!
            if self.prefix.len() - self.prefix_pos >= 256 {
                break;
            }
        }
        Ok(&self.prefix[self.prefix_pos..])
    }

    pub async fn read_chunk(&mut self, out: &mut [u8]) -> Result<usize, EngineError> {
        if self.prefix_pos < self.prefix.len() {
            let avail = (self.prefix.len() - self.prefix_pos).min(out.len());
            out[..avail].copy_from_slice(&self.prefix[self.prefix_pos..self.prefix_pos + avail]);
            self.prefix_pos += avail;
            if self.prefix_pos >= self.prefix.len() {
                self.prefix.clear();
                self.prefix_pos = 0;
            }
            return Ok(avail);
        }
        self.inner.read_chunk(out).await
    }

    pub async fn read_exact(&mut self, mut out: &mut [u8]) -> Result<(), EngineError> {
        while !out.is_empty() {
            let n = self.read_chunk(out).await?;
            if n == 0 {
                return Err(EngineError::network("unexpected EOF while reading overlap bytes"));
            }
            out = &mut out[n..];
        }
        Ok(())
    }

    /// Ends the body. An HTTP connection that can take another request is handed back; an FTP control session goes
    /// back to its pool instead.
    pub async fn drain_and_into_reusable(self, max_drain_bytes: u64) -> Option<Http1Connection> {
        let buffered_left = (self.prefix.len() - self.prefix_pos) as u64;
        match self.inner {
            BodySource::Ftp(ftp) => {
                ftp.finish().await;
                None
            }
            BodySource::Http(_) if buffered_left > max_drain_bytes => None,
            BodySource::Http(http) => http.drain_and_into_reusable(max_drain_bytes - buffered_left).await,
        }
    }
}

/// Opens `initial_url` over `connector`, following HTTP 3xx redirects (updating `cookie_jar` and applying RFC 6265 /
/// cross-domain credential rules) as well as `<meta http-equiv="refresh" content="N; url=...">` waiting pages (`N <= 15s`).
pub async fn open_with_cookies_and_waiting_pages(
    connector: &dyn Connector,
    initial_method: &str,
    initial_url: &Url,
    base_headers: &[(String, String)],
    cookie_jar: &mut CookieJar,
) -> Result<(Url, ResponseHead, PrefetchedBodyReader, Option<IpAddr>), EngineError> {
    let mut current_url = initial_url.clone();
    let mut method = initial_method.to_string();
    let mut waiting_hops = 0usize;

    for _hop in 0..=(MAX_REDIRECTS + MAX_WAITING_PAGE_HOPS) {
        let now_unix = now_unix_secs();
        let allow_sensitive = may_forward_origin_credentials(initial_url, &current_url);
        let jar_cookie = cookie_jar.cookie_header_for(&current_url, now_unix);

        let mut hop_headers: Vec<(String, String)> = Vec::with_capacity(base_headers.len() + 1);
        let mut added_cookie = false;
        for (k, v) in base_headers {
            if k.eq_ignore_ascii_case("cookie") {
                if let Some(jc) = &jar_cookie {
                    hop_headers.push(("Cookie".to_string(), jc.clone()));
                    added_cookie = true;
                } else if allow_sensitive {
                    hop_headers.push((k.clone(), v.clone()));
                    added_cookie = true;
                }
                continue;
            }
            if k.eq_ignore_ascii_case("authorization") && !allow_sensitive {
                continue;
            }
            hop_headers.push((k.clone(), v.clone()));
        }
        if !added_cookie && let Some(jc) = jar_cookie {
            hop_headers.push(("Cookie".to_string(), jc));
        }

        let mut conn = connect_http1(connector, &current_url).await?;
        let remote_ip = conn.remote_addr();
        let head = conn.send_request(&method, &current_url, &hop_headers).await?;
        cookie_jar.ingest_response_headers(&current_url, &head.headers, now_unix);

        if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = head.location.as_deref() else {
                return Err(EngineError::protocol(format!(
                    "HTTP {} redirect missing Location header",
                    head.status
                )));
            };
            let next_url = current_url
                .join(loc)
                .map_err(|e| EngineError::protocol(format!("invalid redirect Location `{loc}`: {e}")))?;
            if head.status == 303 || ((head.status == 301 || head.status == 302) && method == "POST") {
                method = "GET".to_string();
            }
            // Drop any Range header if we are redirected from a waiting gateway? No, keep Range on CDN redirects!
            current_url = next_url;
            continue;
        }

        let mut reader = PrefetchedBodyReader::new(HttpBodyReader::new(conn, &method, &head));

        // Check for `<meta http-equiv="refresh" content="N; url=...">` waiting pages (`N <= 15s`).
        let is_html = head
            .mime_type
            .as_deref()
            .is_some_and(|m| m == "text/html" || m == "application/xhtml+xml");
        if head.status == 200 && is_html && method != "HEAD" && waiting_hops < MAX_WAITING_PAGE_HOPS {
            let sniff = reader.peek_initial(2048).await?;
            if let Some((delay_secs, refresh_target)) = parse_meta_refresh(sniff) {
                let next_url = current_url
                    .join(&refresh_target)
                    .map_err(|e| EngineError::protocol(format!("invalid meta-refresh URL `{refresh_target}`: {e}")))?;
                if next_url != current_url {
                    waiting_hops += 1;
                    if delay_secs > 0 {
                        tokio::time::sleep(Duration::from_secs(delay_secs)).await;
                    }
                    current_url = next_url;
                    method = "GET".to_string();
                    continue;
                }
            }
        }

        return Ok((current_url, head, reader, remote_ip));
    }

    Err(EngineError::protocol("too many HTTP redirects (exceeded 10 hops)"))
}

/// Legacy D0 redirect helper delegating to [`open_with_cookies_and_waiting_pages`].
pub async fn open_following_redirects(
    connector: &dyn Connector,
    initial_method: &str,
    initial_url: &Url,
    headers: &[(String, String)],
) -> Result<(Url, ResponseHead, PrefetchedBodyReader, Option<IpAddr>), EngineError> {
    let mut jar = CookieJar::new();
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("cookie") {
            jar.seed_cookie_header(initial_url, v);
        }
    }
    open_with_cookies_and_waiting_pages(connector, initial_method, initial_url, headers, &mut jar).await
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sends one `POST` with `body` to `url`, then follows a redirect as `GET` like
/// [`open_with_cookies_and_waiting_pages`]. For site forms and APIs; the body is never sent to another host.
pub async fn post_once_then_follow(
    connector: &dyn Connector,
    url: &Url,
    headers: &[(String, String)],
    body: &[u8],
    cookie_jar: &mut CookieJar,
) -> Result<(Url, ResponseHead, PrefetchedBodyReader, Option<IpAddr>), EngineError> {
    let now_unix = now_unix_secs();
    let mut hop_headers: Vec<(String, String)> = headers.to_vec();
    if let Some(jc) = cookie_jar.cookie_header_for(url, now_unix) {
        hop_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("cookie"));
        hop_headers.push(("Cookie".to_string(), jc));
    }
    let mut conn = connect_http1(connector, url).await?;
    let remote_ip = conn.remote_addr();
    let head = conn
        .send_request_with_body("POST", url, &hop_headers, Some(body))
        .await?;
    cookie_jar.ingest_response_headers(url, &head.headers, now_unix);
    if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
        let loc = head
            .location
            .as_deref()
            .ok_or_else(|| EngineError::protocol("redirect without a Location header"))?;
        let next = url
            .join(loc)
            .map_err(|e| EngineError::protocol(format!("invalid redirect Location `{loc}`: {e}")))?;
        let follow: Vec<(String, String)> = headers
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("content-type"))
            .cloned()
            .collect();
        return open_with_cookies_and_waiting_pages(connector, "GET", &next, &follow, cookie_jar).await;
    }
    let reader = PrefetchedBodyReader::new(HttpBodyReader::new(conn, "POST", &head));
    Ok((url.clone(), head, reader, remote_ip))
}
