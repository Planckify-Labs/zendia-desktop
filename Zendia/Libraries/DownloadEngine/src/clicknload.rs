// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Click'n'Load 2: a listener on `127.0.0.1:9666` that link sites post packages to. Off unless Settings turns it on;
//! nothing it receives is added without asking the person.
//!
//! `/flash/add` takes plain links; `/flash/addcrypted2` takes them AES-128-CBC encrypted, with the key returned by a
//! small JavaScript function (`jk`) that runs in the same bounded interpreter as proxy scripts. Requests must name
//! the listener itself as `Host` (so a web page cannot reach it under another name), an `Origin`, when sent, must be
//! a web origin, and bodies and link lists have limits.

use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::NoPadding};
use boa_engine::vm::RuntimeLimits;
use boa_engine::{Context, Source};
use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zendia_download_protocol::grabber::ClickNLoadPackage;

/// The port link sites post to.
pub const PORT: u16 = 9666;
/// The largest request body read.
pub const MAX_BODY: usize = 1024 * 1024;
/// The most links taken from one package, and the longest link.
pub const MAX_LINKS: usize = 5000;
pub const MAX_LINK_LEN: usize = 4096;

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

/// Runs a `jk` function (`function f(){ return '…'; }`) and returns what it returns, in a fresh interpreter with no
/// host functions and limits on loops, recursion and stack.
pub fn eval_jk(js: &str) -> Option<String> {
    if js.len() > 16 * 1024 {
        return None;
    }
    let mut context = Context::default();
    let mut limits = RuntimeLimits::default();
    limits.set_loop_iteration_limit(100_000);
    limits.set_recursion_limit(64);
    limits.set_stack_size_limit(1024);
    context.set_runtime_limits(limits);
    context.eval(Source::from_bytes(js)).ok()?;
    let value = context.eval(Source::from_bytes("f()")).ok()?;
    let s = value.to_string(&mut context).ok()?.to_std_string_escaped();
    (!s.is_empty() && s.len() <= 256).then_some(s)
}

/// Decrypts `crypted` (base64) with the hex `key` (16 bytes, also the IV) into the links it holds.
pub fn decrypt_links(crypted: &str, key_hex: &str) -> Option<Vec<String>> {
    use base64::Engine;
    let key = hex::decode(key_hex.trim()).ok()?;
    if key.len() != 16 {
        return None;
    }
    let mut data = base64::engine::general_purpose::STANDARD
        .decode(crypted.trim().replace([' ', '\n', '\r'], ""))
        .ok()?;
    if data.is_empty() || data.len() % 16 != 0 || data.len() > MAX_BODY {
        return None;
    }
    let plain = Aes128CbcDec::new_from_slices(&key, &key)
        .ok()?
        .decrypt_padded_mut::<NoPadding>(&mut data)
        .ok()?;
    let text = String::from_utf8_lossy(plain);
    Some(links_in(&text))
}

/// The links in a newline-separated list: web, FTP and magnet addresses only, trimmed, at most [`MAX_LINKS`].
pub fn links_in(text: &str) -> Vec<String> {
    text.split(['\r', '\n'])
        .map(|l| l.trim_matches(|c: char| c.is_whitespace() || c == '\0'))
        .filter(|l| !l.is_empty() && l.len() <= MAX_LINK_LEN)
        .filter(|l| {
            let lower = l.to_ascii_lowercase();
            ["http://", "https://", "ftp://", "ftps://", "magnet:?"]
                .iter()
                .any(|p| lower.starts_with(p))
        })
        .take(MAX_LINKS)
        .map(str::to_string)
        .collect()
}

/// A request's answer: status, content type, body, and the package it carried.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
    pub package: Option<ClickNLoadPackage>,
}

fn answer(status: u16, body: &str) -> Answer {
    Answer {
        status,
        content_type: "text/plain; charset=utf-8",
        body: body.to_string(),
        package: None,
    }
}

/// Answers one request. `port` is the port listened on, for the `Host` check.
pub fn handle(method: &str, path: &str, headers: &[(String, String)], body: &[u8], port: u16) -> Answer {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    };
    let host_ok = header("host").is_some_and(|h| {
        let h = h.to_ascii_lowercase();
        h == format!("127.0.0.1:{port}") || h == format!("localhost:{port}")
    });
    if !host_ok {
        return answer(403, "forbidden");
    }
    let origin = header("origin").map(str::to_string);
    if let Some(o) = &origin
        && !(o.starts_with("http://") || o.starts_with("https://"))
    {
        return answer(403, "forbidden");
    }
    let path = path.split('?').next().unwrap_or(path);
    match (method, path) {
        ("GET", "/jdcheck.js") => Answer {
            content_type: "text/javascript",
            ..answer(200, "jdownloader=true;\nvar version='zendia';\n")
        },
        ("GET", "/flash" | "/flash/") => answer(200, "JDownloader\r\n"),
        ("POST", "/flash/add" | "/flash/addcrypted2") => {
            let fields: Vec<(String, String)> = url::form_urlencoded::parse(body).into_owned().collect();
            let field = |k: &str| {
                fields
                    .iter()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            let links = if path == "/flash/add" {
                links_in(&field("urls"))
            } else {
                let Some(key) = eval_jk(&field("jk")) else {
                    return answer(400, "failed: the key function did not run");
                };
                match decrypt_links(&field("crypted"), &key) {
                    Some(l) => l,
                    None => return answer(400, "failed: could not decrypt the links"),
                }
            };
            if links.is_empty() {
                return answer(400, "failed: no links");
            }
            let source = origin
                .or_else(|| Some(field("source")).filter(|s| s.starts_with("http://") || s.starts_with("https://")))
                .unwrap_or_else(|| "an unknown page".to_string());
            let name = field("package")
                .chars()
                .filter(|c| !c.is_control())
                .take(200)
                .collect::<String>();
            let passwords = field("passwords")
                .lines()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .take(50)
                .map(str::to_string)
                .collect();
            Answer {
                package: Some(ClickNLoadPackage {
                    name,
                    links,
                    source,
                    passwords,
                }),
                ..answer(200, "success\r\n")
            }
        }
        _ => answer(404, "not found"),
    }
}

/// Listens on `addr` and hands every package to `on_package`, until the task is aborted.
pub async fn listen(
    addr: SocketAddr,
    on_package: impl Fn(ClickNLoadPackage) + Send + Sync + 'static,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    let listener = TcpListener::bind(addr).await?;
    let port = listener.local_addr()?.port();
    let on_package = std::sync::Arc::new(on_package);
    Ok(tokio::spawn(async move {
        loop {
            let Ok((mut stream, peer)) = listener.accept().await else {
                continue;
            };
            if !peer.ip().is_loopback() {
                continue;
            }
            let on_package = std::sync::Arc::clone(&on_package);
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let head_end = loop {
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break p;
                    }
                    if buf.len() > 16 * 1024 {
                        return;
                    }
                    match tokio::time::timeout(std::time::Duration::from_secs(10), stream.read(&mut tmp)).await {
                        Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&tmp[..n]),
                        _ => return,
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
                let mut lines = head.split("\r\n");
                let mut first = lines.next().unwrap_or_default().split_whitespace();
                let (method, path) = (
                    first.next().unwrap_or_default().to_string(),
                    first.next().unwrap_or("/").to_string(),
                );
                let headers: Vec<(String, String)> = lines
                    .filter_map(|l| {
                        l.split_once(':')
                            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
                    })
                    .collect();
                let len = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, v)| v.parse::<usize>().ok())
                    .unwrap_or(0);
                if len > MAX_BODY {
                    let _ = stream
                        .write_all(b"HTTP/1.1 413 Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .await;
                    return;
                }
                let mut body = buf[head_end + 4..].to_vec();
                while body.len() < len {
                    match tokio::time::timeout(std::time::Duration::from_secs(10), stream.read(&mut tmp)).await {
                        Ok(Ok(n)) if n > 0 => body.extend_from_slice(&tmp[..n]),
                        _ => return,
                    }
                }
                body.truncate(len);
                let a = handle(&method, &path, &headers, &body, port);
                let reply = format!(
                    "HTTP/1.1 {} CNL\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    a.status,
                    a.content_type,
                    a.body.len(),
                    a.body
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                if let Some(p) = a.package {
                    on_package(p);
                }
            });
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncryptMut;

    fn encrypt(links: &str, key: &[u8; 16]) -> String {
        use base64::Engine;
        let mut data = links.as_bytes().to_vec();
        while !data.len().is_multiple_of(16) {
            data.push(0);
        }
        let len = data.len();
        let enc = cbc::Encryptor::<aes::Aes128>::new_from_slices(key, key)
            .unwrap()
            .encrypt_padded_mut::<NoPadding>(&mut data, len)
            .unwrap()
            .to_vec();
        base64::engine::general_purpose::STANDARD.encode(enc)
    }

    fn h(host: &str, origin: Option<&str>) -> Vec<(String, String)> {
        let mut v = vec![("Host".to_string(), host.to_string())];
        if let Some(o) = origin {
            v.push(("Origin".to_string(), o.to_string()));
        }
        v
    }

    #[test]
    fn an_encrypted_package_is_opened_with_the_key_its_function_returns() {
        let key = *b"0123456789abcdef";
        let crypted = encrypt(
            "https://files.example/a.rar\r\nhttps://files.example/b.rar\r\njavascript:alert(1)",
            &key,
        );
        let jk = format!("function f(){{ return '{}'; }}", hex::encode(key));
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("jk", &jk)
            .append_pair("crypted", &crypted)
            .append_pair("passwords", "pw1\npw2")
            .append_pair("package", "Season 1")
            .finish();
        let a = handle(
            "POST",
            "/flash/addcrypted2",
            &h("127.0.0.1:9666", Some("https://links.example")),
            body.as_bytes(),
            9666,
        );
        assert_eq!(a.status, 200);
        let p = a.package.unwrap();
        assert_eq!(p.links, ["https://files.example/a.rar", "https://files.example/b.rar"]);
        assert_eq!(
            (p.name.as_str(), p.source.as_str()),
            ("Season 1", "https://links.example")
        );
        assert_eq!(p.passwords, ["pw1", "pw2"]);
    }

    #[test]
    fn hosts_origins_and_runaway_scripts_are_refused() {
        let body = b"urls=https%3A%2F%2Fa.example%2Fx";
        assert_eq!(
            handle("POST", "/flash/add", &h("evil.example:9666", None), body, 9666).status,
            403
        );
        assert_eq!(
            handle("POST", "/flash/add", &h("127.0.0.1:9666", Some("null")), body, 9666).status,
            403
        );
        assert_eq!(
            handle("POST", "/flash/add", &h("localhost:9666", None), body, 9666).status,
            200
        );
        assert_eq!(
            handle("GET", "/jdcheck.js", &h("127.0.0.1:9666", None), b"", 9666).status,
            200
        );
        assert_eq!(eval_jk("function f(){ while(true){} }"), None);
        assert_eq!(eval_jk("function f(){ return f(); }"), None);
        assert_eq!(
            eval_jk("function f(){ return '00112233445566778899aabbccddeeff'; }").as_deref(),
            Some("00112233445566778899aabbccddeeff")
        );
    }

    #[tokio::test]
    async fn the_listener_hands_packages_over() {
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let task = listen(format!("127.0.0.1:{port}").parse().unwrap(), move |p| {
            let _ = tx.send(p);
        })
        .await
        .unwrap();
        let body = "urls=https%3A%2F%2Ffiles.example%2Fa.zip%0Ahttps%3A%2F%2Ffiles.example%2Fb.zip&package=Pack";
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(
            format!(
                "POST /flash/add HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://links.example\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply).await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
        let p = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(p.links.len(), 2);
        assert_eq!(p.name, "Pack");
        task.abort();
    }
}
