// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A small GET for Page Info's Media tab: the selected image's bytes, type and size for its preview, as Firefox reads
//! them from its cache. HTTP/1.1 over TCP or rustls, identity encoding, up to five redirects, `data:` URLs decoded.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

/// A fetched resource.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Fetched {
    pub bytes: Vec<u8>,
    /// The `Content-Type` without parameters, lowercase.
    pub content_type: Option<String>,
}

trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// GETs `url` (http, https or data), following redirects; fails past `max_bytes`.
pub fn fetch(url: &str, max_bytes: usize) -> Result<Fetched, String> {
    fetch_with_timeout(url, max_bytes, Duration::from_secs(10))
}

fn is_https_url(url: &str) -> bool {
    url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://")
}

fn validate_redirect_location(location: &str) -> Result<(), String> {
    if location.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("bad redirect location".to_string());
    }
    Ok(())
}

/// GETs `url` (http, https or data) with an explicit socket timeout, following redirects; fails past `max_bytes`.
pub fn fetch_with_timeout(url: &str, max_bytes: usize, timeout: Duration) -> Result<Fetched, String> {
    let mut current = url.to_string();
    let mut require_https = is_https_url(&current);
    for _ in 0..6 {
        if let Some(rest) = current.strip_prefix("data:") {
            if require_https {
                return Err("refusing redirect from https: to non-https URL".to_string());
            }
            return decode_data_url(rest, max_bytes);
        }
        if is_https_url(&current) {
            require_https = true;
        }
        match request_once("GET", &current, None, None, max_bytes, timeout)? {
            Response::Done(fetched) => return Ok(fetched),
            Response::Redirect(location) => {
                validate_redirect_location(&location)?;
                let next = resolve(&current, &location);
                if require_https && !is_https_url(&next) {
                    return Err("refusing redirect from https: to non-https URL".to_string());
                }
                current = next;
            }
        }
    }
    Err("too many redirects".to_string())
}

/// POSTs a JSON payload to `url` (http or https), following same-origin redirects; fails past `max_bytes`.
pub fn post_json(url: &str, body: &[u8], max_bytes: usize, timeout: Duration) -> Result<Fetched, String> {
    let (initial_tls, initial_host, initial_port, _) = split_url(url)?;
    let mut current = url.to_string();
    for _ in 0..6 {
        match request_once(
            "POST",
            &current,
            Some("application/json"),
            Some(body),
            max_bytes,
            timeout,
        )? {
            Response::Done(fetched) => return Ok(fetched),
            Response::Redirect(location) => {
                validate_redirect_location(&location)?;
                let next = resolve(&current, &location);
                let (next_tls, next_host, next_port, _) = split_url(&next)?;
                if initial_tls && !next_tls {
                    return Err("refusing redirect from https: to non-https URL".to_string());
                }
                if next_tls != initial_tls
                    || !next_host.eq_ignore_ascii_case(&initial_host)
                    || next_port != initial_port
                {
                    return Err("refusing cross-origin POST redirect".to_string());
                }
                current = next;
            }
        }
    }
    Err("too many redirects".to_string())
}

enum Response {
    Done(Fetched),
    Redirect(String),
}

fn split_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (scheme, rest) = url.split_once("://").ok_or("not an absolute URL")?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        other => return Err(format!("cannot fetch {other}: URLs")),
    };
    let rest = rest.split('#').next().unwrap_or_default();
    let (authority, path) = match rest.find(['/', '?']) {
        Some(index) => (&rest[..index], rest[index..].to_string()),
        None => (rest, "/".to_string()),
    };
    let path = if path.starts_with('?') {
        format!("/{path}")
    } else {
        path
    };
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']').ok_or("bad host")?;
        let port = match after.strip_prefix(':') {
            Some(port_str) => Some(port_str.parse::<u16>().map_err(|_| "bad port")?),
            None if after.is_empty() => None,
            None => return Err("bad host".to_string()),
        };
        (host.to_string(), port)
    } else if let Some((host, port_str)) = authority.rsplit_once(':') {
        let port = port_str.parse::<u16>().map_err(|_| "bad port")?;
        (host.to_string(), Some(port))
    } else {
        (authority.to_string(), None)
    };
    if host.is_empty() || host.bytes().any(|b| b <= b' ' || b == 0x7f) || path.bytes().any(|b| b <= b' ' || b == 0x7f) {
        return Err("bad URL".to_string());
    }
    Ok((tls, host, port.unwrap_or(if tls { 443 } else { 80 }), path))
}

fn has_uri_scheme(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn resolve(base: &str, location: &str) -> String {
    if location.contains("://") || has_uri_scheme(location) {
        return location.to_string();
    }
    let Some((scheme, rest)) = base.split_once("://") else {
        return location.to_string();
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if let Some(path) = location.strip_prefix("//") {
        return format!("{scheme}://{path}");
    }
    if location.starts_with('/') {
        return format!("{scheme}://{authority}{location}");
    }
    let path = &rest[authority.len()..];
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let directory = path.rsplit_once('/').map_or("", |(directory, _)| directory);
    format!("{scheme}://{authority}{directory}/{location}")
}

fn request_once(
    method: &str,
    url: &str,
    content_type: Option<&str>,
    body: Option<&[u8]>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Response, String> {
    let (tls, host, port, path) = split_url(url)?;
    let mut addresses: Vec<std::net::SocketAddr> = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|error| format!("resolve {host}: {error}"))?
        .collect();
    if addresses.is_empty() {
        return Err(format!("resolve {host}: no address"));
    }
    // Prefer IPv4 addresses first so broken/blackholed IPv6 routes don't stall downloads until timeout.
    addresses.sort_by_key(|addr| u8::from(addr.is_ipv6()));
    let connect_timeout = timeout.min(Duration::from_secs(10));
    let mut socket = None;
    let mut last_connect_err = None;
    for address in &addresses {
        match TcpStream::connect_timeout(address, connect_timeout) {
            Ok(s) => {
                socket = Some(s);
                break;
            }
            Err(error) => last_connect_err = Some(error.to_string()),
        }
    }
    let socket = socket.ok_or_else(|| last_connect_err.unwrap_or_else(|| format!("connect {host}: failed")))?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    let mut stream: Box<dyn Stream> = if tls {
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|error| error.to_string())?
            .with_root_certificates(crate::root_store())
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host.clone()).map_err(|error| error.to_string())?;
        let connection = rustls::ClientConnection::new(Arc::new(config), name).map_err(|error| error.to_string())?;
        Box::new(rustls::StreamOwned::new(connection, socket))
    } else {
        Box::new(socket)
    };
    let host_header = if (tls && port == 443) || (!tls && port == 80) {
        host.clone()
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Mozilla/5.0\r\nAccept: */*\r\n\
         Accept-Encoding: identity\r\nConnection: close\r\n"
    );
    if let Some(ct) = content_type {
        request.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    if let Some(bytes) = body {
        request.push_str(&format!("Content-Length: {}\r\n", bytes.len()));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|error| error.to_string())?;
    if let Some(bytes) = body {
        stream.write_all(bytes).map_err(|error| error.to_string())?;
    }
    stream.flush().map_err(|error| error.to_string())?;

    let mut raw = Vec::new();
    let mut buffer = [0u8; 32768];
    let mut expected_total_len: Option<usize> = None;
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                raw.extend_from_slice(&buffer[..read]);
                if raw.len() > max_bytes + 65536 {
                    return Err("too large".to_string());
                }
                if expected_total_len.is_none()
                    && let Some(head_end) = raw.windows(4).position(|window| window == b"\r\n\r\n")
                {
                    let head_preview = String::from_utf8_lossy(&raw[..head_end]);
                    let mut is_chunked = false;
                    let mut content_len = None;
                    for line in head_preview.lines().skip(1) {
                        if let Some((name, value)) = line.split_once(':') {
                            let name_lower = name.trim().to_ascii_lowercase();
                            if name_lower == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
                                is_chunked = true;
                            } else if name_lower == "content-length" {
                                content_len = value.trim().parse::<usize>().ok();
                            }
                        }
                    }
                    if !is_chunked && let Some(cl) = content_len {
                        if cl > max_bytes {
                            return Err("too large".to_string());
                        }
                        expected_total_len = head_end.checked_add(4).and_then(|n| n.checked_add(cl));
                    }
                }
                if let Some(total) = expected_total_len
                    && raw.len() >= total
                {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            // Servers that close without close_notify end the TLS stream with UnexpectedEof once everything arrived.
            Err(error)
                if !raw.is_empty()
                    && matches!(
                        error.kind(),
                        std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset
                    )
                    && expected_total_len.is_none_or(|total| raw.len() >= total) =>
            {
                break;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    let head_end = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or("no response head")?;
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut body = raw[head_end + 4..].to_vec();
    let mut lines = head.lines();
    let status: u16 = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or("bad status line")?;
    let mut content_type = None;
    let mut location = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "content-type" => {
                content_type = Some(value.split(';').next().unwrap_or_default().trim().to_ascii_lowercase());
            }
            "location" => location = Some(value.to_string()),
            "transfer-encoding" => chunked = value.to_ascii_lowercase().contains("chunked"),
            _ => {}
        }
    }
    if (300..400).contains(&status)
        && let Some(location) = location
    {
        return Ok(Response::Redirect(location));
    }
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    if chunked {
        body = dechunk(&body, max_bytes)?;
    }
    if body.len() > max_bytes {
        return Err("too large".to_string());
    }
    Ok(Response::Done(Fetched {
        bytes: body,
        content_type,
    }))
}

fn dechunk(body: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut rest = body;
    loop {
        let line_end = rest
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or("bad chunk")?;
        let size_text = String::from_utf8_lossy(&rest[..line_end]).to_string();
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or_default().trim(), 16)
            .map_err(|_| "bad chunk size")?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if size > max_bytes || out.len().saturating_add(size) > max_bytes {
            return Err("too large".to_string());
        }
        if rest.len() < size {
            return Err("short chunk".to_string());
        }
        out.extend_from_slice(&rest[..size]);
        rest = rest.get(size + 2..).unwrap_or_default();
    }
}

fn decode_data_url(rest: &str, max_bytes: usize) -> Result<Fetched, String> {
    let (meta, data) = rest.split_once(',').ok_or("bad data: URL")?;
    let base64 = meta.to_ascii_lowercase().ends_with(";base64");
    let mime = meta.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let bytes = if base64 {
        decode_base64_bounded(data, Some(max_bytes))?
    } else {
        percent_decode_bounded(data, max_bytes)?
    };
    Ok(Fetched {
        bytes,
        content_type: Some(if mime.is_empty() {
            "text/plain".to_string()
        } else {
            mime
        }),
    })
}

fn percent_decode_bounded(text: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(max_bytes));
    let mut index = 0;
    while index < bytes.len() {
        if out.len() >= max_bytes {
            return Err("too large".to_string());
        }
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let Ok(value) = u8::from_str_radix(&text[index + 1..index + 3], 16)
        {
            out.push(value);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Ok(out)
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn decode_base64_bytes(text: &str) -> Result<Vec<u8>, String> {
    decode_base64_bounded(text, None)
}

fn decode_base64_bounded(text: &str, max_bytes: Option<usize>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err("bad base64".to_string()),
        };
        buffer = (buffer << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if let Some(limit) = max_bytes
                && out.len() >= limit
            {
                return Err("too large".to_string());
            }
            out.push((buffer >> bits) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_data_urls() {
        let fetched = fetch("data:image/png;base64,iVBORw0K", 100).unwrap();
        assert_eq!(fetched.content_type.as_deref(), Some("image/png"));
        assert_eq!(&fetched.bytes[..4], b"\x89PNG");
        let plain = fetch("data:,a%20b", 100).unwrap();
        assert_eq!(plain.bytes, b"a b");
        assert_eq!(plain.content_type.as_deref(), Some("text/plain"));
    }

    #[test]
    fn resolves_redirects() {
        assert_eq!(resolve("https://a.com/x/y?z", "/p"), "https://a.com/p");
        assert_eq!(resolve("https://a.com/x/y", "q.png"), "https://a.com/x/q.png");
        assert_eq!(resolve("http://a.com/", "https://b.com/"), "https://b.com/");
        assert_eq!(resolve("http://a.com/", "//c.com/i"), "http://c.com/i");
        assert_eq!(resolve("https://a.com/x", "data:text/plain,hi"), "data:text/plain,hi");
    }

    #[test]
    fn reads_chunked_bodies() {
        assert_eq!(dechunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n", 16).unwrap(), b"abcde");
        assert_eq!(
            dechunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n", 4).unwrap_err(),
            "too large"
        );
    }

    #[test]
    fn enforces_max_bytes_on_data_urls() {
        assert_eq!(fetch("data:,abcdef", 5).unwrap_err(), "too large");
        assert_eq!(fetch("data:image/png;base64,iVBORw0K", 4).unwrap_err(), "too large");
    }

    #[test]
    fn rejects_crlf_whitespace_and_invalid_ports_in_urls() {
        for bad in [
            "https://example.com\r\nX-Injected: 1/path",
            "https://example.com/path\r\nX-Injected: 1",
            "https://example.com/path with space",
            "https://example.com:80bad/path",
            "https://[::1]:bad/path",
            "https:///missing-host",
        ] {
            assert!(split_url(bad).is_err(), "{bad:?} must be rejected");
        }
        assert_eq!(
            split_url("https://example.com:8443/a?b=1").unwrap(),
            (true, "example.com".to_string(), 8443, "/a?b=1".to_string())
        );
    }

    #[test]
    fn blocks_cross_origin_post_redirects_and_scheme_downgrades() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for location in ["http://127.0.0.1:9/other", "data:text/plain,hi"] {
                let (mut sock, _) = listener.accept().unwrap();
                let mut req = [0u8; 1024];
                let _ = sock.read(&mut req);
                let resp = format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n");
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let url = format!("http://{addr}/api");
        let err = post_json(&url, b"{}", 1024, Duration::from_secs(2)).unwrap_err();
        assert_eq!(err, "refusing cross-origin POST redirect");

        let err2 = post_json(&url, b"{}", 1024, Duration::from_secs(2)).unwrap_err();
        assert!(err2.contains("not an absolute URL") || err2.contains("cannot fetch"));
        server.join().unwrap();
    }
}
