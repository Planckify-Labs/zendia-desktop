// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The aria2 RPC's server: HTTP (`POST /jsonrpc`) and WebSocket (`/jsonrpc`) on `127.0.0.1` only. A request must
//! name this computer as its `Host` (no DNS rebinding); a request from a web page (`Origin`) is answered only for the
//! origins Settings allow; bodies and messages are at most 1 MiB. WebSocket clients get aria2's `onDownload*`
//! notifications.

use crate::{Backend, Item, Rpc, notifications};
use base64::Engine;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

const MAX_BODY: usize = 1024 * 1024;
const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// What the server reads at each request (Settings can change it while it runs).
#[derive(Clone, Debug, Default)]
pub struct Access {
    pub secret: String,
    pub origins: Vec<String>,
}

pub struct Server {
    stop: Arc<AtomicBool>,
    pub port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

type Clients = Arc<Mutex<Vec<Sender<String>>>>;

impl Server {
    /// Listens on `127.0.0.1:port` (`0` for any free port).
    pub fn start(port: u16, access: Arc<RwLock<Access>>, backend: Arc<dyn Backend>) -> Result<Server, String> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("port {port}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let stop = Arc::new(AtomicBool::new(false));
        let clients: Clients = Arc::new(Mutex::new(Vec::new()));
        // Notifications: what changed, to every WebSocket client.
        {
            let (stop, clients, backend) = (Arc::clone(&stop), Arc::clone(&clients), Arc::clone(&backend));
            thread::spawn(move || {
                let mut before: Vec<Item> = backend.list();
                while !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(1000));
                    let now = backend.list();
                    for n in notifications(&before, &now) {
                        let text = n.to_string();
                        clients
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .retain(|c| c.send(text.clone()).is_ok());
                    }
                    before = now;
                }
            });
        }
        {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (access, backend, clients, stop) = (
                                Arc::clone(&access),
                                Arc::clone(&backend),
                                Arc::clone(&clients),
                                Arc::clone(&stop),
                            );
                            thread::spawn(move || {
                                let _ = serve(stream, port, &access, &*backend, &clients, &stop);
                            });
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(50))
                        }
                        Err(_) => thread::sleep(Duration::from_millis(200)),
                    }
                }
            });
        }
        Ok(Server { stop, port })
    }
}

struct Request {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn read_request(reader: &mut BufReader<TcpStream>) -> Option<Request> {
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).ok()? == 0 || headers.len() > 100 {
            return None;
        }
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let len: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    if len > MAX_BODY {
        return None;
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).ok()?;
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}

fn respond(stream: &mut TcpStream, status: &str, extra: &[(String, String)], body: &[u8]) {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (k, v) in extra {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

/// The `Host` names this computer on our port (a page that rebinds a name to 127.0.0.1 names its own host).
fn host_ok(host: Option<&str>, port: u16) -> bool {
    matches!(host, Some(h) if h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}") || h == format!("[::1]:{port}"))
}

fn serve(
    stream: TcpStream,
    port: u16,
    access: &RwLock<Access>,
    backend: &dyn Backend,
    clients: &Clients,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut out = stream;
    let Some(req) = read_request(&mut reader) else {
        respond(&mut out, "400 Bad Request", &[], b"");
        return Ok(());
    };
    let access = access.read().unwrap_or_else(|e| e.into_inner()).clone();
    if !host_ok(req.header("host"), port) {
        respond(&mut out, "403 Forbidden", &[], b"");
        return Ok(());
    }
    let origin = req.header("origin").map(str::to_string);
    let cors: Vec<(String, String)> = match &origin {
        Some(o)
            if access
                .origins
                .iter()
                .any(|a| a.trim_end_matches('/') == o.trim_end_matches('/')) =>
        {
            vec![
                ("Access-Control-Allow-Origin".into(), o.clone()),
                ("Access-Control-Allow-Methods".into(), "POST, GET, OPTIONS".into()),
                ("Access-Control-Allow-Headers".into(), "Content-Type".into()),
                ("Vary".into(), "Origin".into()),
            ]
        }
        Some(_) => {
            respond(&mut out, "403 Forbidden", &[], b"");
            return Ok(());
        }
        None => Vec::new(),
    };
    if req.path.split('?').next() != Some("/jsonrpc") {
        respond(&mut out, "404 Not Found", &[], b"");
        return Ok(());
    }
    if req.method == "OPTIONS" {
        respond(&mut out, "204 No Content", &cors, b"");
        return Ok(());
    }
    if req.method == "GET"
        && req
            .header("upgrade")
            .is_some_and(|u| u.eq_ignore_ascii_case("websocket"))
    {
        let Some(key) = req.header("sec-websocket-key") else {
            respond(&mut out, "400 Bad Request", &[], b"");
            return Ok(());
        };
        let accept =
            base64::engine::general_purpose::STANDARD.encode(Sha1::digest(format!("{key}{WS_GUID}").as_bytes()));
        let head = format!(
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
        );
        out.write_all(head.as_bytes())?;
        return websocket(reader, out, &access, backend, clients, stop);
    }
    if req.method != "POST" {
        respond(
            &mut out,
            "405 Method Not Allowed",
            &[("Allow".into(), "POST, OPTIONS".into())],
            b"",
        );
        return Ok(());
    }
    let answer = match serde_json::from_slice::<Value>(&req.body) {
        Ok(v) => Rpc {
            backend,
            secret: &access.secret,
        }
        .handle(&v),
        Err(_) => Some(
            serde_json::json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error." } }),
        ),
    };
    let mut headers = cors;
    headers.push(("Content-Type".into(), "application/json-rpc".into()));
    let body = answer.map(|a| a.to_string()).unwrap_or_default();
    respond(&mut out, "200 OK", &headers, body.as_bytes());
    Ok(())
}

fn write_frame(out: &mut TcpStream, opcode: u8, payload: &[u8]) -> std::io::Result<()> {
    let mut frame = vec![0x80 | opcode];
    match payload.len() {
        n if n < 126 => frame.push(n as u8),
        n if n <= 0xFFFF => {
            frame.push(126);
            frame.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            frame.push(127);
            frame.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    frame.extend_from_slice(payload);
    out.write_all(&frame)
}

/// One frame: opcode and unmasked payload (clients must mask; frames of at most 1 MiB).
fn read_frame(reader: &mut BufReader<TcpStream>) -> std::io::Result<(u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    reader.read_exact(&mut h)?;
    let opcode = h[0] & 0x0F;
    let masked = h[1] & 0x80 != 0;
    let mut len = u64::from(h[1] & 0x7F);
    if len == 126 {
        let mut b = [0u8; 2];
        reader.read_exact(&mut b)?;
        len = u64::from(u16::from_be_bytes(b));
    } else if len == 127 {
        let mut b = [0u8; 8];
        reader.read_exact(&mut b)?;
        len = u64::from_be_bytes(b);
    }
    if len as usize > MAX_BODY || !masked {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "frame refused"));
    }
    let mut mask = [0u8; 4];
    reader.read_exact(&mut mask)?;
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload)?;
    for (i, b) in payload.iter_mut().enumerate() {
        *b ^= mask[i % 4];
    }
    Ok((opcode, payload))
}

fn subscribe_ws_notifications(out: &Arc<Mutex<TcpStream>>, clients: &Clients) {
    let (tx, rx): (Sender<String>, Receiver<String>) = channel();
    clients.lock().unwrap_or_else(|e| e.into_inner()).push(tx);
    let out = Arc::clone(out);
    thread::spawn(move || {
        for text in rx {
            if write_frame(&mut out.lock().unwrap_or_else(|e| e.into_inner()), 1, text.as_bytes()).is_err() {
                break;
            }
        }
    });
}

fn websocket(
    mut reader: BufReader<TcpStream>,
    out: TcpStream,
    access: &Access,
    backend: &dyn Backend,
    clients: &Clients,
    stop: &AtomicBool,
) -> std::io::Result<()> {
    reader.get_ref().set_read_timeout(None)?;
    let out = Arc::new(Mutex::new(out));
    let mut subscribed = false;
    if access.secret.is_empty() {
        subscribe_ws_notifications(&out, clients);
        subscribed = true;
    }
    while !stop.load(Ordering::Relaxed) {
        let (opcode, payload) = match read_frame(&mut reader) {
            Ok(f) => f,
            Err(_) => break,
        };
        let mut w = out.lock().unwrap_or_else(|e| e.into_inner());
        match opcode {
            0x1 => {
                let answer = match serde_json::from_slice::<Value>(&payload) {
                    Ok(v) => {
                        if !subscribed && crate::request_has_valid_token(&v, &access.secret) {
                            subscribe_ws_notifications(&out, clients);
                            subscribed = true;
                        }
                        Rpc {
                            backend,
                            secret: &access.secret,
                        }
                        .handle(&v)
                    }
                    Err(_) => Some(
                        serde_json::json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error." } }),
                    ),
                };
                if let Some(a) = answer {
                    write_frame(&mut w, 1, a.to_string().as_bytes())?;
                }
            }
            0x8 => {
                let _ = write_frame(&mut w, 0x8, &[]);
                break;
            }
            0x9 => write_frame(&mut w, 0xA, &payload)?,
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Item;

    struct One;
    impl Backend for One {
        fn add_uri(&self, _: &str, _: Option<String>, _: Option<String>, _: bool) -> Result<Option<u64>, String> {
            Ok(Some(7))
        }
        fn list(&self) -> Vec<Item> {
            vec![Item {
                id: 7,
                status: "active".into(),
                ..Item::default()
            }]
        }
        fn control(&self, _: u64, _: &str) -> Result<(), String> {
            Ok(())
        }
        fn default_folder(&self) -> String {
            "/dl".into()
        }
    }

    fn start(origins: Vec<String>) -> Server {
        let access = Arc::new(RwLock::new(Access {
            secret: "k".into(),
            origins,
        }));
        Server::start(0, access, Arc::new(One)).unwrap()
    }

    fn http(port: u16, raw: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    }

    fn post(port: u16, host: &str, origin: Option<&str>, body: &str) -> String {
        let o = origin.map(|o| format!("Origin: {o}\r\n")).unwrap_or_default();
        http(
            port,
            &format!(
                "POST /jsonrpc HTTP/1.1\r\nHost: {host}\r\n{o}Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    #[test]
    fn http_answers_only_this_computer_and_allowed_pages() {
        let s = start(vec!["https://ariang.example".into()]);
        let host = format!("127.0.0.1:{}", s.port);
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"aria2.getVersion","params":["token:k"]}"#;
        assert!(post(s.port, &host, None, body).contains("\"version\":\"1.37.0\""));
        // Another host name pointing here (DNS rebinding): refused.
        assert!(post(s.port, &format!("evil.example:{}", s.port), None, body).starts_with("HTTP/1.1 403"));
        // A page from elsewhere: refused; from an allowed origin: answered, with CORS.
        assert!(post(s.port, &host, Some("https://evil.example"), body).starts_with("HTTP/1.1 403"));
        let ok = post(s.port, &host, Some("https://ariang.example"), body);
        assert!(ok.contains("Access-Control-Allow-Origin: https://ariang.example") && ok.contains("1.37.0"));
        assert!(post(s.port, &host, None, "{not json").contains("-32700"));
    }

    #[test]
    fn websocket_answers_and_hands_over_the_handshake() {
        let s = start(Vec::new());
        let mut c = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        c.write_all(
            format!(
                "GET /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                s.port
            )
            .as_bytes(),
        )
        .unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut head = String::new();
        loop {
            let mut l = String::new();
            r.read_line(&mut l).unwrap();
            if l == "\r\n" {
                break;
            }
            head.push_str(&l);
        }
        // RFC 6455's example key and answer.
        assert!(head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="));
        let msg = br#"{"jsonrpc":"2.0","id":"a","method":"aria2.tellActive","params":["token:k",["gid"]]}"#;
        let mask = [1u8, 2, 3, 4];
        let mut frame = vec![0x81, 0x80 | msg.len() as u8];
        frame.extend_from_slice(&mask);
        frame.extend(msg.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        c.write_all(&frame).unwrap();
        let mut h = [0u8; 2];
        r.read_exact(&mut h).unwrap();
        let mut len = usize::from(h[1] & 0x7F);
        if len == 126 {
            let mut b = [0u8; 2];
            r.read_exact(&mut b).unwrap();
            len = usize::from(u16::from_be_bytes(b));
        }
        let mut payload = vec![0u8; len];
        r.read_exact(&mut payload).unwrap();
        let v: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(v["result"][0]["gid"], "0000000000000007");
    }

    #[test]
    fn websocket_does_not_leak_notifications_before_token_auth() {
        struct Changing(AtomicBool);
        impl Backend for Changing {
            fn add_uri(&self, _: &str, _: Option<String>, _: Option<String>, _: bool) -> Result<Option<u64>, String> {
                Ok(Some(9))
            }
            fn list(&self) -> Vec<Item> {
                let status = if self.0.load(Ordering::Relaxed) {
                    "complete"
                } else {
                    "active"
                };
                vec![Item {
                    id: 9,
                    status: status.into(),
                    ..Item::default()
                }]
            }
            fn control(&self, _: u64, _: &str) -> Result<(), String> {
                Ok(())
            }
            fn default_folder(&self) -> String {
                "/dl".into()
            }
        }

        let backend = Arc::new(Changing(AtomicBool::new(false)));
        let access = Arc::new(RwLock::new(Access {
            secret: "topsecret".into(),
            origins: Vec::new(),
        }));
        let s = Server::start(0, access, Arc::clone(&backend) as Arc<dyn Backend>).unwrap();

        let mut unauth = TcpStream::connect(("127.0.0.1", s.port)).unwrap();
        unauth
            .write_all(
                format!(
                    "GET /jsonrpc HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                    s.port
                )
                .as_bytes(),
            )
            .unwrap();
        let mut r = BufReader::new(unauth.try_clone().unwrap());
        loop {
            let mut l = String::new();
            r.read_line(&mut l).unwrap();
            if l == "\r\n" {
                break;
            }
        }
        // Trigger a download completion notification while client is unauthenticated.
        backend.0.store(true, Ordering::Relaxed);
        r.get_ref().set_read_timeout(Some(Duration::from_millis(1300))).unwrap();
        let mut probe = [0u8; 2];
        assert!(
            r.read_exact(&mut probe).is_err(),
            "unauthenticated WebSocket client must not receive aria2.onDownloadComplete broadcasts"
        );
    }
}
