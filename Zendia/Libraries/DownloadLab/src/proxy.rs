// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Small proxies for engine tests: SOCKS5 (optionally with a login), SOCKS4/4a, and HTTP (`CONNECT` tunnels and
//! plain forwarding of absolute-URL requests). Each records the targets it was asked to reach.

use base64::Engine;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// What kind of proxy to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LabProxyKind {
    /// SOCKS5; with `Some((user, pass))` only that login is accepted.
    Socks5(Option<(String, String)>),
    /// SOCKS4 and SOCKS4a.
    Socks4,
    /// HTTP proxy; with `Some((user, pass))` it answers 407 without that `Proxy-Authorization`. When
    /// `allow_connect` is false, `CONNECT` is refused and only forwarding works.
    Http {
        login: Option<(String, String)>,
        allow_connect: bool,
    },
}

/// A running lab proxy on `127.0.0.1`.
pub struct LabProxy {
    addr: SocketAddr,
    targets: Arc<Mutex<Vec<String>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl LabProxy {
    pub async fn start(kind: LabProxyKind) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let targets = Arc::new(Mutex::new(Vec::new()));
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let task_targets = Arc::clone(&targets);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let kind = kind.clone();
                        let targets = Arc::clone(&task_targets);
                        tokio::spawn(async move {
                            let _ = match kind {
                                LabProxyKind::Socks5(login) => serve_socks5(stream, login, targets).await,
                                LabProxyKind::Socks4 => serve_socks4(stream, targets).await,
                                LabProxyKind::Http { login, allow_connect } => {
                                    serve_http(stream, login, allow_connect, targets).await
                                }
                            };
                        });
                    }
                }
            }
        });
        Ok(Self {
            addr,
            targets,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// The `host:port` targets requested so far (for HTTP forwarding, the absolute URL).
    pub fn targets(&self) -> Vec<String> {
        self.targets.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for LabProxy {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn connect_target(host: &str, port: u16) -> std::io::Result<TcpStream> {
    // Names resolve on the proxy side (SOCKS5 domain addresses, SOCKS4a, HTTP).
    TcpStream::connect((host.trim_start_matches('[').trim_end_matches(']'), port)).await
}

async fn serve_socks5(
    mut client: TcpStream,
    login: Option<(String, String)>,
    targets: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    let mut methods = vec![0u8; head[1] as usize];
    client.read_exact(&mut methods).await?;
    let wanted = if login.is_some() { 0x02 } else { 0x00 };
    if head[0] != 5 || !methods.contains(&wanted) {
        client.write_all(&[5, 0xff]).await?;
        return Ok(());
    }
    client.write_all(&[5, wanted]).await?;
    if let Some((user, pass)) = &login {
        let mut ver_len = [0u8; 2];
        client.read_exact(&mut ver_len).await?;
        let mut got_user = vec![0u8; ver_len[1] as usize];
        client.read_exact(&mut got_user).await?;
        let mut plen = [0u8; 1];
        client.read_exact(&mut plen).await?;
        let mut got_pass = vec![0u8; plen[0] as usize];
        client.read_exact(&mut got_pass).await?;
        let ok = got_user == user.as_bytes() && got_pass == pass.as_bytes();
        client.write_all(&[1, if ok { 0 } else { 1 }]).await?;
        if !ok {
            return Ok(());
        }
    }
    let mut req = [0u8; 4];
    client.read_exact(&mut req).await?;
    let host = match req[3] {
        1 => {
            let mut b = [0u8; 4];
            client.read_exact(&mut b).await?;
            IpAddr::V4(Ipv4Addr::from(b)).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; len[0] as usize];
            client.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).to_string()
        }
        4 => {
            let mut b = [0u8; 16];
            client.read_exact(&mut b).await?;
            format!("[{}]", Ipv6Addr::from(b))
        }
        _ => return Ok(()),
    };
    let mut port_b = [0u8; 2];
    client.read_exact(&mut port_b).await?;
    let port = u16::from_be_bytes(port_b);
    targets
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(format!("{host}:{port}"));
    match connect_target(&host, port).await {
        Ok(mut upstream) => {
            client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
            let _ = copy_bidirectional(&mut client, &mut upstream).await;
        }
        Err(_) => {
            client.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        }
    }
    Ok(())
}

async fn serve_socks4(mut client: TcpStream, targets: Arc<Mutex<Vec<String>>>) -> std::io::Result<()> {
    let mut head = [0u8; 8];
    client.read_exact(&mut head).await?;
    let port = u16::from_be_bytes([head[2], head[3]]);
    let ip = Ipv4Addr::new(head[4], head[5], head[6], head[7]);
    let read_cstr = async |c: &mut TcpStream| -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut b = [0u8; 1];
        loop {
            c.read_exact(&mut b).await?;
            if b[0] == 0 {
                return Ok(out);
            }
            out.push(b[0]);
        }
    };
    let _user = read_cstr(&mut client).await?;
    let host = if head[4] == 0 && head[5] == 0 && head[6] == 0 && head[7] != 0 {
        String::from_utf8_lossy(&read_cstr(&mut client).await?).to_string()
    } else {
        ip.to_string()
    };
    targets
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(format!("{host}:{port}"));
    match connect_target(&host, port).await {
        Ok(mut upstream) => {
            client.write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0]).await?;
            let _ = copy_bidirectional(&mut client, &mut upstream).await;
        }
        Err(_) => client.write_all(&[0, 0x5b, 0, 0, 0, 0, 0, 0]).await?,
    }
    Ok(())
}

async fn serve_http(
    mut client: TcpStream,
    login: Option<(String, String)>,
    allow_connect: bool,
    targets: Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        let mut tmp = [0u8; 2048];
        let n = client.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let request_line = head.lines().next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();

    if let Some((user, pass)) = &login {
        let expected = format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"))
        );
        let given = head.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.trim()
                .eq_ignore_ascii_case("proxy-authorization")
                .then(|| v.trim().to_string())
        });
        if given.as_deref() != Some(expected.as_str()) {
            client
                .write_all(
                    b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"lab\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await?;
            return Ok(());
        }
    }

    if method.eq_ignore_ascii_case("CONNECT") {
        if !allow_connect {
            client
                .write_all(b"HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
            return Ok(());
        }
        targets.lock().unwrap_or_else(|e| e.into_inner()).push(target.clone());
        let (host, port) = target.rsplit_once(':').unwrap_or((target.as_str(), "443"));
        let port: u16 = port.parse().unwrap_or(443);
        match connect_target(host, port).await {
            Ok(mut upstream) => {
                client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
                if buf.len() > head_end {
                    upstream.write_all(&buf[head_end..]).await?;
                }
                let _ = copy_bidirectional(&mut client, &mut upstream).await;
            }
            Err(_) => {
                client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await?;
            }
        }
        return Ok(());
    }

    // Forwarding: `GET http://host:port/path HTTP/1.1`.
    let Some(rest) = target.strip_prefix("http://") else {
        client
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    targets.lock().unwrap_or_else(|e| e.into_inner()).push(target.clone());
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse().unwrap_or(80)),
        None => (authority, 80),
    };
    let Ok(mut upstream) = connect_target(host, port).await else {
        client
            .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    };
    let mut forwarded = format!("{method} {path} HTTP/1.1\r\n");
    for line in head.lines().skip(1) {
        if line.is_empty() {
            continue;
        }
        let name = line.split(':').next().unwrap_or_default().trim();
        if name.eq_ignore_ascii_case("proxy-authorization") || name.eq_ignore_ascii_case("connection") {
            continue;
        }
        forwarded.push_str(line);
        forwarded.push_str("\r\n");
    }
    forwarded.push_str("Connection: close\r\n\r\n");
    upstream.write_all(forwarded.as_bytes()).await?;
    // One request per connection keeps the forwarding proxy simple; the client sees `Connection: close`.
    let mut response = Vec::new();
    upstream.read_to_end(&mut response).await?;
    client.write_all(&response).await?;
    Ok(())
}
