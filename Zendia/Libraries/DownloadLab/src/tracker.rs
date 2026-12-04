// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A BitTorrent HTTP tracker for offline tests: `GET /announce` remembers each peer by info hash and answers with the
//! others in compact form. `/blocked-announce` answers with a failure, for tracker error tests.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

#[derive(Default)]
struct TrackerState {
    peers: HashMap<Vec<u8>, Vec<(Ipv4Addr, u16)>>,
    announces: usize,
}

/// The running tracker. Dropping it stops it.
pub struct LabTracker {
    addr: SocketAddr,
    state: Arc<Mutex<TrackerState>>,
    task: JoinHandle<()>,
}

impl LabTracker {
    pub async fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let state = Arc::new(Mutex::new(TrackerState::default()));
        let shared = Arc::clone(&state);
        let task = tokio::spawn(async move {
            while let Ok((mut stream, peer)) = listener.accept().await {
                let state = Arc::clone(&shared);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let mut len = 0;
                    loop {
                        let Ok(n) = stream.read(&mut buf[len..]).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        len += n;
                        if buf[..len].windows(4).any(|w| w == b"\r\n\r\n") || len == buf.len() {
                            break;
                        }
                    }
                    let request = String::from_utf8_lossy(&buf[..len]).into_owned();
                    let target = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                    let body = answer(&state, &target, peer);
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Ok(Self { addr, state, task })
    }

    pub fn announce_url(&self) -> String {
        format!("http://{}/announce", self.addr)
    }

    /// How many announces arrived.
    pub fn announces(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).announces
    }

    /// Peers known for an info hash (as 20 raw bytes).
    pub fn peers(&self, info_hash: &[u8]) -> Vec<(Ipv4Addr, u16)> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .peers
            .get(info_hash)
            .cloned()
            .unwrap_or_default()
    }
}

impl Drop for LabTracker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn answer(state: &Mutex<TrackerState>, target: &str, peer: SocketAddr) -> Vec<u8> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path == "/blocked-announce" {
        return b"d14:failure reason11:not allowede".to_vec();
    }
    let mut info_hash = None;
    let mut port = None;
    let mut stopped = false;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        match key {
            "info_hash" => info_hash = Some(percent_decode_bytes(value)),
            "port" => port = value.parse::<u16>().ok(),
            "event" => stopped = value == "stopped",
            _ => {}
        }
    }
    let (Some(info_hash), Some(port)) = (info_hash, port) else {
        return b"d14:failure reason15:missing fieldse".to_vec();
    };
    let ip = match peer.ip() {
        std::net::IpAddr::V4(v4) => v4,
        std::net::IpAddr::V6(v6) => v6.to_ipv4_mapped().unwrap_or(Ipv4Addr::LOCALHOST),
    };
    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
    guard.announces += 1;
    let list = guard.peers.entry(info_hash).or_default();
    list.retain(|&(i, p)| !(i == ip && p == port));
    let others: Vec<(Ipv4Addr, u16)> = list.clone();
    if !stopped {
        list.push((ip, port));
    }
    let mut compact = Vec::with_capacity(others.len() * 6);
    for (ip, port) in others {
        compact.extend_from_slice(&ip.octets());
        compact.extend_from_slice(&port.to_be_bytes());
    }
    let mut body = b"d8:intervali2e12:min intervali1e5:peers".to_vec();
    body.extend_from_slice(compact.len().to_string().as_bytes());
    body.push(b':');
    body.extend_from_slice(&compact);
    body.push(b'e');
    body
}

fn percent_decode_bytes(value: &str) -> Vec<u8> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(byte) = u8::from_str_radix(&value[i + 1..i + 3], 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}
