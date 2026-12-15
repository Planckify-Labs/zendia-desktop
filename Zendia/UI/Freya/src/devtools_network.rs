/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Engine-level network capture for the AI agent (`network_list` / `network_read` / `network_fetch`) over Ladybird's
//! built-in `LibDevTools::DevToolsServer` Firefox RDP socket.
//!
//! Captures real engine fetches across documents, subresources (scripts, styles, images, fonts, media), XHR, and fetch
//! — including real request headers, text POST bodies, status codes, timings, cache state, and decoded response bodies
//! — without modifying upstream Ladybird C++. Because `LibDevTools::DevToolsServer` allows a single active client at a
//! time, [`DevToolsNetworkFeed::yield_to_external_client`] disconnects cleanly before Firefox DevTools is launched,
//! allowing `AgentAdapter` to fall back seamlessly to Automation World capture while external DevTools is open.

use hub_protocol::ipc_types::hub_server::messages as server;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use zendia_browser_core::model::TabId;

const MAX_BUFFERED_PER_TAB: usize = 300;
const MAX_PACKET_BYTES: usize = 32 * 1024 * 1024;
const MAX_BODY_CHARS: usize = 1024 * 1024;
const MAX_REQUEST_BODY_CHARS: usize = 64 * 1024;
const MAX_FETCH_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const SOCKET_POLL_TIMEOUT: Duration = Duration::from_millis(40);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const QUERY_STALE_TIMEOUT: Duration = Duration::from_millis(800);

/// Callback invoked by [`DevToolsNetworkFeed`] to obtain (and lazily start in background if needed) Hub's local
/// `LibDevTools::DevToolsServer` port. Returns `None` when DevTools is unavailable or yielded to an external client.
pub type DevToolsPortProvider = Arc<dyn Fn() -> Option<u16> + Send + Sync>;

enum NetCmd {
    WatchTab {
        tab_id: TabId,
        view_id: u64,
        clear: bool,
        ack: Option<mpsc::Sender<bool>>,
    },
    UnwatchTab {
        tab_id: TabId,
    },
    YieldExternal {
        ack: mpsc::Sender<()>,
    },
    Shutdown,
}

#[derive(Default)]
struct SharedState {
    buffers: HashMap<TabId, VecDeque<Value>>,
    active_tabs: HashSet<TabId>,
    in_flight_queries: usize,
    yielded: bool,
    /// Views watched through the Hub (`zendia_watch_network`) while DevTools is off, and the tab each shows.
    hub_views: HashMap<u64, TabId>,
    /// Their requests in flight, by (view, request id).
    hub_requests: HashMap<(u64, u64), HubRequest>,
}

/// A request reported by the Hub's network watch, until it finishes.
#[derive(Debug, Default)]
struct HubRequest {
    url: String,
    method: String,
    kind: String,
    status: u16,
    mime: String,
    cached: bool,
    headers: BTreeMap<String, String>,
    request_body: Option<String>,
    request_body_cut: bool,
    body: Vec<u8>,
    body_cut: bool,
    started: Option<Instant>,
}

/// Manages a background Firefox RDP client connected to Hub's local `LibDevTools::DevToolsServer` to capture real
/// engine network events for watched browser tabs.
pub struct DevToolsNetworkFeed {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    cmd_tx: Mutex<Option<mpsc::Sender<NetCmd>>>,
    port_provider: DevToolsPortProvider,
}

impl DevToolsNetworkFeed {
    /// Creates a new feed that resolves Hub's DevTools port via `port_provider` on demand.
    pub fn new(port_provider: DevToolsPortProvider) -> Arc<Self> {
        Arc::new(Self {
            shared: Arc::new((Mutex::new(SharedState::default()), Condvar::new())),
            cmd_tx: Mutex::new(None),
            port_provider,
        })
    }

    /// Starts watching `tab_id` (backed by Hub `view_id`) for engine-level network requests.
    /// When `clear` is `true`, clears any buffered entries for `tab_id` first (used before `network_list(reload: true)`).
    /// Returns `true` if the engine DevTools connection is actively watching this tab.
    pub fn watch_tab(&self, tab_id: TabId, view_id: u64, clear: bool) -> bool {
        {
            let (lock, _) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if clear {
                st.buffers.remove(&tab_id);
            }
            if st.hub_views.get(&view_id) == Some(&tab_id) {
                return true;
            }
            if st.yielded {
                return false;
            }
        }
        // Without the user's DevTools server, the page reports its network events through the Hub instead.
        if (self.port_provider)().is_none() {
            let (lock, _) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.hub_views.insert(view_id, tab_id);
            st.active_tabs.insert(tab_id);
            drop(st);
            crate::hub::connection().post_or_log(server::ZendiaWatchNetwork { view_id, enabled: true });
            return true;
        }
        let tx = self.ensure_worker();
        let (ack_tx, ack_rx) = mpsc::channel();
        if tx
            .send(NetCmd::WatchTab {
                tab_id,
                view_id,
                clear,
                ack: Some(ack_tx),
            })
            .is_err()
        {
            return false;
        }
        ack_rx.recv_timeout(Duration::from_secs(3)).unwrap_or(false)
    }

    /// Stops tracking `tab_id` and discards its buffered entries.
    pub fn unwatch_tab(&self, tab_id: TabId) {
        {
            let (lock, _) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.buffers.remove(&tab_id);
            st.active_tabs.remove(&tab_id);
            let views: Vec<u64> = st
                .hub_views
                .iter()
                .filter(|(_, t)| **t == tab_id)
                .map(|(v, _)| *v)
                .collect();
            for view_id in views {
                st.hub_views.remove(&view_id);
                st.hub_requests.retain(|(v, _), _| *v != view_id);
                crate::hub::connection().post_or_log(server::ZendiaWatchNetwork {
                    view_id,
                    enabled: false,
                });
            }
        }
        if let Some(tx) = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            let _ = tx.send(NetCmd::UnwatchTab { tab_id });
        }
    }

    /// Takes a network event of a view watched through the Hub (`zendia_network_event`: JSON with `type` start,
    /// response or finish). A finished request becomes an entry like the DevTools feed's.
    pub fn feed_hub_event(&self, view_id: u64, event_json: &str) {
        let Ok(event) = serde_json::from_str::<Value>(event_json) else {
            return;
        };
        let Some(id) = event.get("id").and_then(Value::as_u64) else {
            return;
        };
        let text = |key: &str| event.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
        let header_map = |key: &str| -> BTreeMap<String, String> {
            event
                .get(key)
                .and_then(Value::as_array)
                .map(|pairs| {
                    pairs
                        .iter()
                        .filter_map(|pair| {
                            Some((pair.get(0)?.as_str()?.to_string(), pair.get(1)?.as_str()?.to_string()))
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(&tab_id) = st.hub_views.get(&view_id) else {
            return;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("start") => {
                let headers = header_map("headers");
                let content_type = headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                    .map(|(_, value)| value.as_str());
                let (request_body, request_body_cut) = match event.get("postData").and_then(Value::as_str) {
                    Some(body) if is_safe_post_content_type(content_type) => {
                        let (body, cut) = truncate_chars(body, MAX_REQUEST_BODY_CHARS);
                        (Some(body), cut)
                    }
                    _ => (None, false),
                };
                let navigation = event.get("navigation").and_then(Value::as_bool).unwrap_or(false);
                st.hub_requests.insert(
                    (view_id, id),
                    HubRequest {
                        url: text("url"),
                        method: text("method"),
                        kind: map_cause_type(&text("initiator"), navigation).to_string(),
                        headers,
                        request_body,
                        request_body_cut,
                        started: Some(Instant::now()),
                        ..HubRequest::default()
                    },
                );
            }
            Some("response") => {
                if let Some(req) = st.hub_requests.get_mut(&(view_id, id)) {
                    req.status = event.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
                    req.cached = event.get("fromCache").and_then(Value::as_bool).unwrap_or(false);
                    req.mime = header_map("headers")
                        .iter()
                        .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                        .map(|(_, value)| value.clone())
                        .unwrap_or_default();
                }
            }
            Some("finish") => {
                let Some(req) = st.hub_requests.remove(&(view_id, id)) else {
                    return;
                };
                let size = event
                    .get("size")
                    .and_then(Value::as_u64)
                    .unwrap_or(req.body.len() as u64) as usize;
                let (body, truncated) = if is_text_mime(&req.mime) && !req.body.is_empty() {
                    let (body, cut) = truncate_chars(&String::from_utf8_lossy(&req.body), MAX_BODY_CHARS);
                    (Some(body), cut || req.body_cut)
                } else {
                    (None, req.body_cut)
                };
                let ms = req.started.map(|t| t.elapsed().as_millis() as u64).unwrap_or(0);
                let entry = json!({
                    "url": req.url,
                    "method": req.method,
                    "type": req.kind,
                    "status": req.status,
                    "mime": req.mime,
                    "size": size,
                    "ms": ms,
                    "cached": req.cached,
                    "done": true,
                    "body": body,
                    "truncated": truncated,
                    "requestBody": req.request_body,
                    "requestBodyCut": req.request_body_cut,
                    "headers": req.headers,
                    "error": event.get("error").cloned().unwrap_or(Value::Null),
                });
                let buf = st.buffers.entry(tab_id).or_default();
                buf.push_back(entry);
                while buf.len() > MAX_BUFFERED_PER_TAB {
                    buf.pop_front();
                }
                cvar.notify_all();
            }
            _ => {}
        }
    }

    /// Takes response body bytes of a request of a view watched through the Hub (`zendia_network_body`).
    pub fn feed_hub_body(&self, view_id: u64, request_id: u64, data: &[u8]) {
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(req) = st.hub_requests.get_mut(&(view_id, request_id)) {
            let room = MAX_FETCH_RESPONSE_BYTES.saturating_sub(req.body.len());
            req.body.extend_from_slice(&data[..data.len().min(room)]);
            req.body_cut |= data.len() > room;
        }
    }

    /// Returns whether the engine DevTools feed is actively capturing `tab_id`.
    pub fn is_watching(&self, tab_id: TabId) -> bool {
        let (lock, _) = &*self.shared;
        let st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.active_tabs.contains(&tab_id) && (!st.yielded || st.hub_views.values().any(|t| *t == tab_id))
    }

    /// Drains all newly completed engine network entries buffered for `tab_id`, waiting briefly for any in-flight
    /// `getRequestHeaders` / `getResponseContent` replies to finish so headers and bodies are complete.
    pub fn drain_tab(&self, tab_id: TabId) -> Vec<Value> {
        let (lock, cvar) = &*self.shared;
        let deadline = Instant::now() + Duration::from_millis(120);
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while st.in_flight_queries > 0 {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, res) = cvar
                .wait_timeout(st, deadline.saturating_duration_since(now))
                .unwrap_or_else(|e| e.into_inner());
            st = guard;
            if res.timed_out() {
                break;
            }
        }
        st.buffers
            .get_mut(&tab_id)
            .map(|q| q.drain(..).collect())
            .unwrap_or_default()
    }

    /// Cleanly disconnects the internal DevTools TCP client so an external Firefox DevTools client can connect to
    /// Hub's single-client `LibDevTools::DevToolsServer`.
    pub fn yield_to_external_client(&self) {
        {
            let (lock, _) = &*self.shared;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.yielded = true;
            st.active_tabs.clear();
        }
        let tx = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(tx) = tx {
            let (ack_tx, ack_rx) = mpsc::channel();
            if tx.send(NetCmd::YieldExternal { ack: ack_tx }).is_ok() {
                let _ = ack_rx.recv_timeout(Duration::from_millis(250));
            }
        }
    }

    /// Allows the internal network feed to reconnect once the user disables external DevTools.
    pub fn resume_after_external_client(&self) {
        let (lock, _) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.yielded = false;
    }

    /// Shuts down the background worker thread on browser exit.
    pub fn shutdown(&self) {
        if let Some(tx) = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = tx.send(NetCmd::Shutdown);
        }
    }

    fn ensure_worker(&self) -> mpsc::Sender<NetCmd> {
        let mut guard = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref tx) = *guard {
            return tx.clone();
        }
        let (tx, rx) = mpsc::channel();
        let shared = Arc::clone(&self.shared);
        let provider = Arc::clone(&self.port_provider);
        let _ = thread::Builder::new()
            .name("zendia-devtools-net".to_string())
            .spawn(move || {
                let mut worker = Worker::new(shared, provider);
                worker.run(rx);
            });
        *guard = Some(tx.clone());
        tx
    }
}

// --------------------------------------------------------------------------------------------------------------------
// Firefox RDP packet framing (`<decimal-byte-length>:<utf8-json>`)
// --------------------------------------------------------------------------------------------------------------------

/// Serializes and writes one Firefox Remote Debugging Protocol packet (`<byte-len>:<json>`) in a single write.
pub fn write_rdp_packet(writer: &mut impl Write, packet: &Value) -> io::Result<()> {
    let payload = serde_json::to_vec(packet).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let mut frame = Vec::with_capacity(payload.len() + 16);
    write!(&mut frame, "{}:", payload.len())?;
    frame.extend_from_slice(&payload);
    writer.write_all(&frame)?;
    writer.flush()
}

/// Reads one Firefox Remote Debugging Protocol packet (`<byte-len>:<json>`).
pub fn read_rdp_packet(reader: &mut impl BufRead) -> io::Result<Value> {
    let mut first = [0u8; 1];
    reader.read_exact(&mut first)?;
    read_rdp_packet_with_first(reader, first[0])
}

fn read_rdp_packet_with_first(reader: &mut impl BufRead, first_byte: u8) -> io::Result<Value> {
    let mut header = Vec::with_capacity(16);
    let mut current = first_byte;
    loop {
        if current == b':' {
            break;
        }
        if !current.is_ascii_digit() || header.len() >= 12 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid RDP length prefix"));
        }
        header.push(current);
        let mut byte = [0u8; 1];
        reader.read_exact(&mut byte)?;
        current = byte[0];
    }
    let len_str = std::str::from_utf8(&header).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let len: usize = len_str
        .parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    if len == 0 || len > MAX_PACKET_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("RDP packet length out of bounds: {len}"),
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn is_text_mime(mime: &str) -> bool {
    let lower = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    lower.starts_with("text/")
        || lower.contains("json")
        || lower.contains("xml")
        || lower.contains("javascript")
        || lower.contains("graphql")
        || lower.contains("csv")
        || lower.contains("x-www-form-urlencoded")
}

fn is_safe_post_content_type(content_type: Option<&str>) -> bool {
    let Some(ct) = content_type else {
        return true;
    };
    let lower = ct.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if lower.starts_with("multipart/")
        || lower.starts_with("image/")
        || lower.starts_with("audio/")
        || lower.starts_with("video/")
        || lower == "application/octet-stream"
        || lower == "application/pdf"
        || lower == "application/zip"
    {
        return false;
    }
    is_text_mime(&lower)
}

fn map_cause_type(cause: &str, is_navigation: bool) -> &'static str {
    if is_navigation {
        return "document";
    }
    match cause.trim().to_ascii_lowercase().as_str() {
        "document" | "subdocument" | "iframe" | "frame" => "document",
        "xhr" | "xmlhttprequest" => "xhr",
        "fetch" => "fetch",
        "script" => "script",
        "stylesheet" | "css" | "link" => "style",
        "image" | "img" | "imageset" => "image",
        "font" => "font",
        "media" | "audio" | "video" => "media",
        "beacon" | "ping" => "ping",
        _ => "other",
    }
}

fn truncate_chars(text: &str, max: usize) -> (String, bool) {
    if text.chars().count() <= max {
        (text.to_string(), false)
    } else {
        (text.chars().take(max).collect(), true)
    }
}

// --------------------------------------------------------------------------------------------------------------------
// Background RDP worker state machine
// --------------------------------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingQueryKind {
    GetTab { view_id: u64 },
    GetWatcher { view_id: u64 },
    WatchTargets { view_id: u64 },
    RequestHeaders,
    RequestPostData,
    ResponseContent,
}

#[derive(Debug)]
struct InFlightRequest {
    tab_id: TabId,
    view_id: u64,
    resource_id: u64,
    url: String,
    method: String,
    kind: String,
    status: u16,
    mime: String,
    size: usize,
    ms: u64,
    cached: bool,
    headers: BTreeMap<String, String>,
    request_body: Option<String>,
    request_body_cut: bool,
    body: Option<String>,
    truncated: bool,
    finished: bool,
    waiting_headers: bool,
    waiting_post_data: bool,
    waiting_body: bool,
    finished_at: Option<Instant>,
}

impl InFlightRequest {
    fn ready_to_emit(&self) -> bool {
        self.finished && !self.waiting_headers && !self.waiting_post_data && !self.waiting_body
    }

    fn to_json(&self) -> Value {
        json!({
            "url": self.url,
            "method": self.method,
            "type": self.kind,
            "status": self.status,
            "mime": self.mime,
            "size": self.size,
            "ms": self.ms,
            "cached": self.cached,
            "done": true,
            "body": self.body,
            "truncated": self.truncated,
            "requestBody": self.request_body,
            "requestBodyCut": self.request_body_cut,
            "headers": self.headers,
        })
    }
}

struct RdpConn {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
}

impl RdpConn {
    fn connect(port: u16) -> io::Result<Self> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(CONNECT_TIMEOUT))?;
        stream.set_write_timeout(Some(CONNECT_TIMEOUT))?;
        let writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        // Consume the initial greeting packet from `root`.
        let _greeting = read_rdp_packet(&mut reader)?;
        reader.get_ref().set_read_timeout(Some(SOCKET_POLL_TIMEOUT))?;
        Ok(Self { reader, writer })
    }

    fn send(&mut self, packet: &Value) -> io::Result<()> {
        write_rdp_packet(&mut self.writer, packet)
    }

    fn try_read(&mut self) -> io::Result<Option<Value>> {
        let mut first = [0u8; 1];
        match self.reader.read_exact(&mut first) {
            Ok(()) => {}
            Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                return Ok(None);
            }
            Err(err) => return Err(err),
        }
        // Once the first byte of a packet has arrived, give the remainder a generous read timeout so a slow
        // chunk never leaves the TCP stream mid-frame.
        let _ = self.reader.get_ref().set_read_timeout(Some(CONNECT_TIMEOUT));
        let res = read_rdp_packet_with_first(&mut self.reader, first[0]);
        let _ = self.reader.get_ref().set_read_timeout(Some(SOCKET_POLL_TIMEOUT));
        res.map(Some)
    }
}

struct Worker {
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    port_provider: DevToolsPortProvider,
    conn: Option<RdpConn>,
    view_to_tab: HashMap<u64, TabId>,
    tab_to_view: HashMap<TabId, u64>,
    watched_views: HashSet<u64>,
    watch_waiters: HashMap<u64, Vec<mpsc::Sender<bool>>>,
    /// FIFO of expected responses per target actor (RDP delivers replies per actor in request order).
    actor_queries: HashMap<String, VecDeque<PendingQueryKind>>,
    /// In-flight network requests keyed by `NetworkEventActor` name.
    requests_by_actor: HashMap<String, InFlightRequest>,
    /// Lookup from `(view_id, resource_id)` -> `NetworkEventActor` name.
    actor_by_resource: HashMap<(u64, u64), String>,
}

impl Worker {
    fn new(shared: Arc<(Mutex<SharedState>, Condvar)>, port_provider: DevToolsPortProvider) -> Self {
        Self {
            shared,
            port_provider,
            conn: None,
            view_to_tab: HashMap::new(),
            tab_to_view: HashMap::new(),
            watched_views: HashSet::new(),
            watch_waiters: HashMap::new(),
            actor_queries: HashMap::new(),
            requests_by_actor: HashMap::new(),
            actor_by_resource: HashMap::new(),
        }
    }

    fn run(&mut self, rx: mpsc::Receiver<NetCmd>) {
        loop {
            // Drain pending control commands.
            let mut should_exit = false;
            let mut got_cmd = false;
            loop {
                let cmd = if self.conn.is_some() {
                    rx.try_recv().ok()
                } else {
                    match rx.recv_timeout(Duration::from_millis(100)) {
                        Ok(c) => Some(c),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            should_exit = true;
                            None
                        }
                    }
                };
                let Some(cmd) = cmd else { break };
                got_cmd = true;
                match cmd {
                    NetCmd::WatchTab {
                        tab_id,
                        view_id,
                        clear,
                        ack,
                    } => self.handle_watch_tab(tab_id, view_id, clear, ack),
                    NetCmd::UnwatchTab { tab_id } => self.handle_unwatch_tab(tab_id),
                    NetCmd::YieldExternal { ack } => {
                        self.disconnect_cleanly();
                        let _ = ack.send(());
                    }
                    NetCmd::Shutdown => {
                        self.disconnect_cleanly();
                        should_exit = true;
                        break;
                    }
                }
            }
            if should_exit {
                break;
            }

            if self.conn.is_some() {
                let read_res = self.conn.as_mut().unwrap().try_read();
                match read_res {
                    Ok(Some(packet)) => self.handle_packet(packet),
                    Ok(None) => {}
                    Err(_) => {
                        self.disconnect_cleanly();
                    }
                }
                self.flush_stale_requests();
            } else if !got_cmd {
                // Idle without connection; nothing to poll.
            }
        }
    }

    fn disconnect_cleanly(&mut self) {
        self.conn = None;
        self.watched_views.clear();
        self.actor_queries.clear();
        for (_, waiters) in self.watch_waiters.drain() {
            for w in waiters {
                let _ = w.send(false);
            }
        }
        // Flush any already-finished requests before clearing state.
        let finished_actors: Vec<String> = self
            .requests_by_actor
            .iter()
            .filter(|(_, req)| req.finished)
            .map(|(a, _)| a.clone())
            .collect();
        for actor in finished_actors {
            self.emit_actor(&actor);
        }
        self.requests_by_actor.clear();
        self.actor_by_resource.clear();
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.active_tabs.clear();
        st.in_flight_queries = 0;
        cvar.notify_all();
    }

    fn ensure_connected(&mut self) -> bool {
        if self.conn.is_some() {
            return true;
        }
        let yielded = {
            let (lock, _) = &*self.shared;
            lock.lock().unwrap_or_else(|e| e.into_inner()).yielded
        };
        if yielded {
            return false;
        }
        let Some(port) = (self.port_provider)() else {
            return false;
        };
        match RdpConn::connect(port) {
            Ok(conn) => {
                self.conn = Some(conn);
                true
            }
            Err(_) => false,
        }
    }

    fn send_query(&mut self, actor: &str, kind: PendingQueryKind, packet: Value) -> bool {
        let Some(conn) = self.conn.as_mut() else {
            return false;
        };
        if conn.send(&packet).is_err() {
            self.disconnect_cleanly();
            return false;
        }
        self.actor_queries.entry(actor.to_string()).or_default().push_back(kind);
        self.update_in_flight_count();
        true
    }

    fn handle_watch_tab(&mut self, tab_id: TabId, view_id: u64, clear: bool, ack: Option<mpsc::Sender<bool>>) {
        if let Some(old_view) = self.tab_to_view.insert(tab_id, view_id)
            && old_view != view_id
        {
            self.view_to_tab.remove(&old_view);
            self.watched_views.remove(&old_view);
        }
        self.view_to_tab.insert(view_id, tab_id);

        if clear {
            let stale: Vec<String> = self
                .requests_by_actor
                .iter()
                .filter(|(_, r)| r.tab_id == tab_id || r.view_id == view_id)
                .map(|(a, _)| a.clone())
                .collect();
            for actor in stale {
                if let Some(req) = self.requests_by_actor.remove(&actor) {
                    self.actor_by_resource.remove(&(req.view_id, req.resource_id));
                }
            }
            let (lock, _) = &*self.shared;
            lock.lock().unwrap_or_else(|e| e.into_inner()).buffers.remove(&tab_id);
        }

        if !self.ensure_connected() {
            if let Some(w) = ack {
                let _ = w.send(false);
            }
            return;
        }

        if self.watched_views.contains(&view_id) {
            {
                let (lock, _) = &*self.shared;
                lock.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .active_tabs
                    .insert(tab_id);
            }
            if let Some(w) = ack {
                let _ = w.send(true);
            }
            return;
        }

        if let Some(w) = ack {
            self.watch_waiters.entry(view_id).or_default().push(w);
        }
        let ok = self.send_query(
            "root",
            PendingQueryKind::GetTab { view_id },
            json!({
                "to": "root",
                "type": "getTab",
                "browserId": view_id,
            }),
        );
        if !ok && let Some(waiters) = self.watch_waiters.remove(&view_id) {
            for w in waiters {
                let _ = w.send(false);
            }
        }
    }

    fn handle_unwatch_tab(&mut self, tab_id: TabId) {
        if let Some(view_id) = self.tab_to_view.remove(&tab_id) {
            self.view_to_tab.remove(&view_id);
            self.watched_views.remove(&view_id);
        }
    }

    fn handle_packet(&mut self, packet: Value) {
        if let Some(pkt_type) = packet.get("type").and_then(Value::as_str) {
            match pkt_type {
                "resources-available-array" => {
                    self.handle_resources_available(&packet);
                    return;
                }
                "resources-updated-array" => {
                    self.handle_resources_updated(&packet);
                    return;
                }
                "target-destroyed-form" => {
                    if let Some(view_id) = packet
                        .get("target")
                        .and_then(|t| t.get("browsingContextID"))
                        .and_then(Value::as_u64)
                    {
                        self.flush_view_requests(view_id);
                    }
                    return;
                }
                "target-available-form" | "frameUpdate" | "tabListChanged" => {
                    return;
                }
                _ => {}
            }
        }

        let Some(from) = packet.get("from").and_then(Value::as_str).map(str::to_string) else {
            return;
        };
        // Upstream `DevToolsServer::on_message_received` replies with `from: "root"` and `error: "noSuchActor"` when
        // a query targets an actor destroyed during `WatcherActor::switch_frame_target`. Handle that without popping
        // unrelated pending `root` queries, and unblock the referenced network actor if still tracked.
        if packet.get("error").and_then(Value::as_str) == Some("noSuchActor") {
            let msg = packet.get("message").and_then(Value::as_str).unwrap_or("");
            let matched: Vec<String> = self
                .requests_by_actor
                .keys()
                .filter(|actor| msg.contains(actor.as_str()))
                .cloned()
                .collect();
            for actor in matched {
                self.actor_queries.remove(&actor);
                if let Some(req) = self.requests_by_actor.get_mut(&actor) {
                    req.waiting_headers = false;
                    req.waiting_post_data = false;
                    req.waiting_body = false;
                    req.finished = true;
                }
                self.emit_actor(&actor);
            }
            return;
        }
        let query = self.actor_queries.get_mut(&from).and_then(VecDeque::pop_front);
        if self.actor_queries.get(&from).is_some_and(VecDeque::is_empty) {
            self.actor_queries.remove(&from);
        }

        let Some(kind) = query else {
            return;
        };

        let is_error = packet.get("error").is_some();
        match kind {
            PendingQueryKind::GetTab { view_id } => {
                if !is_error
                    && let Some(tab_actor) = packet.get("tab").and_then(|t| t.get("actor")).and_then(Value::as_str)
                {
                    let _ = self.send_query(
                        tab_actor,
                        PendingQueryKind::GetWatcher { view_id },
                        json!({
                            "to": tab_actor,
                            "type": "getWatcher",
                        }),
                    );
                } else {
                    self.resolve_watch_waiters(view_id, false);
                }
            }
            PendingQueryKind::GetWatcher { view_id } => {
                if !is_error && let Some(watcher_actor) = packet.get("actor").and_then(Value::as_str) {
                    let _ = self.send_query(
                        watcher_actor,
                        PendingQueryKind::WatchTargets { view_id },
                        json!({
                            "to": watcher_actor,
                            "type": "watchTargets",
                            "targetType": "frame",
                        }),
                    );
                } else {
                    self.resolve_watch_waiters(view_id, false);
                }
            }
            PendingQueryKind::WatchTargets { view_id } => {
                let ok = !is_error;
                if ok {
                    self.watched_views.insert(view_id);
                    if let Some(&tab_id) = self.view_to_tab.get(&view_id) {
                        let (lock, _) = &*self.shared;
                        lock.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .active_tabs
                            .insert(tab_id);
                    }
                }
                self.resolve_watch_waiters(view_id, ok);
            }
            PendingQueryKind::RequestHeaders => {
                let mut should_fetch_post = false;
                if let Some(req) = self.requests_by_actor.get_mut(&from) {
                    req.waiting_headers = false;
                    if !is_error && let Some(arr) = packet.get("headers").and_then(Value::as_array) {
                        for h in arr {
                            if let (Some(name), Some(value)) = (
                                h.get("name").and_then(Value::as_str),
                                h.get("value").and_then(Value::as_str),
                            ) {
                                req.headers
                                    .insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
                            }
                        }
                    }
                    if matches!(req.method.as_str(), "POST" | "PUT" | "PATCH") {
                        let ct = req.headers.get("content-type").map(String::as_str);
                        if is_safe_post_content_type(ct) {
                            req.waiting_post_data = true;
                            should_fetch_post = true;
                        }
                    }
                }
                if should_fetch_post {
                    let sent = self.send_query(
                        &from,
                        PendingQueryKind::RequestPostData,
                        json!({
                            "to": from,
                            "type": "getRequestPostData",
                        }),
                    );
                    if !sent && let Some(req) = self.requests_by_actor.get_mut(&from) {
                        req.waiting_post_data = false;
                    }
                }
                self.maybe_emit_actor(&from);
            }
            PendingQueryKind::RequestPostData => {
                if let Some(req) = self.requests_by_actor.get_mut(&from) {
                    req.waiting_post_data = false;
                    if !is_error
                        && let Some(text) = packet
                            .get("postData")
                            .and_then(|p| p.get("text"))
                            .and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        let (body, cut) = truncate_chars(text, MAX_REQUEST_BODY_CHARS);
                        req.request_body = Some(body);
                        req.request_body_cut = cut;
                    }
                }
                self.maybe_emit_actor(&from);
            }
            PendingQueryKind::ResponseContent => {
                if let Some(req) = self.requests_by_actor.get_mut(&from) {
                    req.waiting_body = false;
                    if !is_error && let Some(content) = packet.get("content").and_then(Value::as_object) {
                        if req.mime.is_empty()
                            && let Some(m) = content.get("mimeType").and_then(Value::as_str)
                        {
                            req.mime = m.split(';').next().unwrap_or("").trim().to_string();
                        }
                        if req.size == 0
                            && let Some(sz) = content.get("size").and_then(Value::as_u64)
                        {
                            req.size = sz as usize;
                        }
                        let encoding = content.get("encoding").and_then(Value::as_str);
                        if encoding.is_none()
                            && let Some(text) = content.get("text").and_then(Value::as_str)
                        {
                            let (body, cut) = truncate_chars(text, MAX_BODY_CHARS);
                            let discarded = packet.get("contentDiscarded").and_then(Value::as_bool).unwrap_or(false);
                            req.body = Some(body);
                            req.truncated = cut || discarded;
                        }
                    }
                }
                self.maybe_emit_actor(&from);
            }
        }
        self.update_in_flight_count();
    }

    fn resolve_watch_waiters(&mut self, view_id: u64, ok: bool) {
        if let Some(waiters) = self.watch_waiters.remove(&view_id) {
            for w in waiters {
                let _ = w.send(ok);
            }
        }
    }

    fn handle_resources_available(&mut self, packet: &Value) {
        let Some(groups) = packet.get("array").and_then(Value::as_array) else {
            return;
        };
        for group in groups {
            let Some(pair) = group.as_array() else { continue };
            if pair.len() < 2 {
                continue;
            }
            if pair[0].as_str() == Some("document-event") {
                if let Some(events) = pair[1].as_array() {
                    let is_will_navigate = events
                        .iter()
                        .any(|ev| ev.get("name").and_then(Value::as_str) == Some("will-navigate"));
                    if is_will_navigate {
                        // Upstream `FrameActor::on_navigation_started` clears `m_network_events`, which can drop the
                        // completion event for the in-flight navigation document request. Mark any unfinished
                        // navigation document requests finished so they still flush cleanly.
                        let now = Instant::now();
                        let nav_actors: Vec<String> = self
                            .requests_by_actor
                            .iter()
                            .filter(|(_, r)| r.kind == "document" && !r.finished)
                            .map(|(a, _)| a.clone())
                            .collect();
                        for actor in nav_actors {
                            if let Some(req) = self.requests_by_actor.get_mut(&actor) {
                                req.finished = true;
                                req.finished_at = Some(now);
                            }
                            self.maybe_emit_actor(&actor);
                        }
                    }
                }
                continue;
            }
            if pair[0].as_str() != Some("network-event") {
                continue;
            }
            let Some(entries) = pair[1].as_array() else { continue };
            for ev in entries {
                let Some(actor) = ev.get("actor").and_then(Value::as_str).map(str::to_string) else {
                    continue;
                };
                let Some(resource_id) = ev.get("resourceId").and_then(Value::as_u64) else {
                    continue;
                };
                let view_id = ev.get("browsingContextID").and_then(Value::as_u64).unwrap_or(0);
                let Some(&tab_id) = self.view_to_tab.get(&view_id) else {
                    continue;
                };
                let url = ev.get("url").and_then(Value::as_str).unwrap_or("").to_string();
                if url.is_empty() {
                    continue;
                }
                let method = ev
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or("GET")
                    .to_ascii_uppercase();
                let is_nav = ev.get("isNavigationRequest").and_then(Value::as_bool).unwrap_or(false);
                let cause = ev
                    .get("cause")
                    .and_then(|c| c.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let kind = map_cause_type(cause, is_nav).to_string();
                let cached = ev.get("fromCache").and_then(Value::as_bool).unwrap_or(false);

                let req = InFlightRequest {
                    tab_id,
                    view_id,
                    resource_id,
                    url,
                    method,
                    kind,
                    status: 0,
                    mime: String::new(),
                    size: 0,
                    ms: 0,
                    cached,
                    headers: BTreeMap::new(),
                    request_body: None,
                    request_body_cut: false,
                    body: None,
                    truncated: false,
                    finished: false,
                    waiting_headers: true,
                    waiting_post_data: false,
                    waiting_body: false,
                    finished_at: None,
                };
                self.actor_by_resource.insert((view_id, resource_id), actor.clone());
                self.requests_by_actor.insert(actor.clone(), req);
                let sent = self.send_query(
                    &actor,
                    PendingQueryKind::RequestHeaders,
                    json!({
                        "to": actor,
                        "type": "getRequestHeaders",
                    }),
                );
                if !sent && let Some(r) = self.requests_by_actor.get_mut(&actor) {
                    r.waiting_headers = false;
                }
            }
        }
    }

    fn handle_resources_updated(&mut self, packet: &Value) {
        let Some(groups) = packet.get("array").and_then(Value::as_array) else {
            return;
        };
        for group in groups {
            let Some(pair) = group.as_array() else { continue };
            if pair.len() < 2 || pair[0].as_str() != Some("network-event") {
                continue;
            }
            let Some(updates) = pair[1].as_array() else { continue };
            for upd in updates {
                let Some(resource_id) = upd.get("resourceId").and_then(Value::as_u64) else {
                    continue;
                };
                let view_id = upd.get("browsingContextID").and_then(Value::as_u64).unwrap_or(0);
                let Some(actor) = self.actor_by_resource.get(&(view_id, resource_id)).cloned() else {
                    continue;
                };
                let Some(fields) = upd.get("resourceUpdates").and_then(Value::as_object) else {
                    continue;
                };

                let mut should_fetch_body = false;
                if let Some(req) = self.requests_by_actor.get_mut(&actor) {
                    if let Some(st_val) = fields.get("status") {
                        let code = st_val
                            .as_u64()
                            .or_else(|| st_val.as_str().and_then(|s| s.parse::<u64>().ok()));
                        if let Some(c) = code {
                            req.status = c as u16;
                        }
                    }
                    if let Some(mime) = fields.get("mimeType").and_then(Value::as_str) {
                        let clean = mime.split(';').next().unwrap_or("").trim();
                        if !clean.is_empty() {
                            req.mime = clean.to_string();
                        }
                    }
                    if let Some(cached) = fields.get("fromCache").and_then(Value::as_bool) {
                        req.cached = cached;
                    }
                    if let Some(size) = fields.get("contentSize").and_then(Value::as_u64) {
                        req.size = size as usize;
                    }
                    if let Some(ms) = fields.get("totalTime").and_then(Value::as_u64) {
                        req.ms = ms;
                    }
                    if fields
                        .get("responseContentAvailable")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        req.finished = true;
                        req.finished_at = Some(Instant::now());
                        if !req.waiting_body
                            && req.body.is_none()
                            && req.size <= MAX_FETCH_RESPONSE_BYTES
                            && (req.mime.is_empty() || is_text_mime(&req.mime))
                        {
                            req.waiting_body = true;
                            should_fetch_body = true;
                        }
                    }
                }
                if should_fetch_body {
                    let sent = self.send_query(
                        &actor,
                        PendingQueryKind::ResponseContent,
                        json!({
                            "to": actor,
                            "type": "getResponseContent",
                        }),
                    );
                    if !sent && let Some(req) = self.requests_by_actor.get_mut(&actor) {
                        req.waiting_body = false;
                    }
                }
                self.maybe_emit_actor(&actor);
            }
        }
    }

    fn maybe_emit_actor(&mut self, actor: &str) {
        if self
            .requests_by_actor
            .get(actor)
            .is_some_and(InFlightRequest::ready_to_emit)
        {
            self.emit_actor(actor);
        }
    }

    fn emit_actor(&mut self, actor: &str) {
        let Some(req) = self.requests_by_actor.remove(actor) else {
            return;
        };
        self.actor_by_resource.remove(&(req.view_id, req.resource_id));
        let entry = req.to_json();
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        let buf = st.buffers.entry(req.tab_id).or_default();
        buf.push_back(entry);
        while buf.len() > MAX_BUFFERED_PER_TAB {
            buf.pop_front();
        }
        st.in_flight_queries = self.count_pending_request_queries();
        cvar.notify_all();
    }

    fn flush_view_requests(&mut self, view_id: u64) {
        let actors: Vec<String> = self
            .requests_by_actor
            .iter()
            .filter(|(_, r)| r.view_id == view_id)
            .map(|(a, _)| a.clone())
            .collect();
        for actor in actors {
            self.actor_queries.remove(&actor);
            if let Some(req) = self.requests_by_actor.get_mut(&actor) {
                req.waiting_headers = false;
                req.waiting_post_data = false;
                req.waiting_body = false;
                req.finished = true;
            }
            self.emit_actor(&actor);
        }
    }

    fn flush_stale_requests(&mut self) {
        let now = Instant::now();
        let stale: Vec<String> = self
            .requests_by_actor
            .iter()
            .filter(|(_, r)| {
                r.finished
                    && r.finished_at
                        .is_some_and(|t| now.duration_since(t) >= QUERY_STALE_TIMEOUT)
            })
            .map(|(a, _)| a.clone())
            .collect();
        for actor in stale {
            self.emit_actor(&actor);
        }
    }

    fn count_pending_request_queries(&self) -> usize {
        self.requests_by_actor
            .values()
            .filter(|r| r.finished && (r.waiting_headers || r.waiting_post_data || r.waiting_body))
            .count()
    }

    fn update_in_flight_count(&self) {
        let count = self.count_pending_request_queries();
        let (lock, cvar) = &*self.shared;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        st.in_flight_queries = count;
        if count == 0 {
            cvar.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::TcpListener;

    #[test]
    fn rdp_packet_framing_handles_ascii_and_utf8_byte_lengths() {
        let pkt = json!({ "from": "root", "msg": "日本語 ✓" });
        let mut wire = Vec::new();
        write_rdp_packet(&mut wire, &pkt).unwrap();
        let mut cursor = Cursor::new(wire);
        let decoded = read_rdp_packet(&mut cursor).unwrap();
        assert_eq!(decoded, pkt);
    }

    #[test]
    fn mock_devtools_server_streams_document_subresource_and_post_fetch_with_bodies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let eof_seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let eof_flag = Arc::clone(&eof_seen);

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);

            // Greeting from root.
            write_rdp_packet(
                &mut writer,
                &json!({ "from": "root", "applicationType": "browser", "traits": {} }),
            )
            .unwrap();

            // Expect getTab -> getWatcher -> watchTargets.
            let p1 = read_rdp_packet(&mut reader).unwrap();
            assert_eq!(p1["type"], "getTab");
            let bid = p1["browserId"].as_u64().unwrap();
            write_rdp_packet(&mut writer, &json!({ "from": "root", "tab": { "actor": "tab1" } })).unwrap();

            let p2 = read_rdp_packet(&mut reader).unwrap();
            assert_eq!(p2["to"], "tab1");
            assert_eq!(p2["type"], "getWatcher");
            write_rdp_packet(&mut writer, &json!({ "from": "tab1", "actor": "watcher1" })).unwrap();

            let p3 = read_rdp_packet(&mut reader).unwrap();
            assert_eq!(p3["to"], "watcher1");
            assert_eq!(p3["type"], "watchTargets");
            write_rdp_packet(&mut writer, &json!({ "from": "watcher1" })).unwrap();

            // Emit 3 requests: document, stylesheet, and POST fetch.
            write_rdp_packet(
                &mut writer,
                &json!({
                    "from": "frame1",
                    "type": "resources-available-array",
                    "array": [["network-event", [
                        {
                            "actor": "net1",
                            "resourceId": 101,
                            "browsingContextID": bid,
                            "url": "http://127.0.0.1:8890/index.html",
                            "method": "GET",
                            "isNavigationRequest": true,
                            "cause": { "type": "document" },
                            "fromCache": false
                        },
                        {
                            "actor": "net2",
                            "resourceId": 102,
                            "browsingContextID": bid,
                            "url": "http://127.0.0.1:8890/app.css",
                            "method": "GET",
                            "isNavigationRequest": false,
                            "cause": { "type": "stylesheet" },
                            "fromCache": true
                        },
                        {
                            "actor": "net3",
                            "resourceId": 103,
                            "browsingContextID": bid,
                            "url": "http://127.0.0.1:8890/api/items",
                            "method": "POST",
                            "isNavigationRequest": false,
                            "cause": { "type": "fetch" },
                            "fromCache": false
                        }
                    ]]]
                }),
            )
            .unwrap();

            // Emit headers + completion updates for all 3.
            write_rdp_packet(
                &mut writer,
                &json!({
                    "from": "frame1",
                    "type": "resources-updated-array",
                    "array": [["network-event", [
                        {
                            "resourceId": 101,
                            "browsingContextID": bid,
                            "resourceUpdates": {
                                "status": "200",
                                "mimeType": "text/html; charset=utf-8",
                                "fromCache": false,
                                "contentSize": 25,
                                "totalTime": 11,
                                "responseContentAvailable": true
                            }
                        },
                        {
                            "resourceId": 102,
                            "browsingContextID": bid,
                            "resourceUpdates": {
                                "status": "200",
                                "mimeType": "text/css",
                                "fromCache": true,
                                "contentSize": 18,
                                "totalTime": 2,
                                "responseContentAvailable": true
                            }
                        },
                        {
                            "resourceId": 103,
                            "browsingContextID": bid,
                            "resourceUpdates": {
                                "status": "201",
                                "mimeType": "application/json",
                                "fromCache": false,
                                "contentSize": 16,
                                "totalTime": 19,
                                "responseContentAvailable": true
                            }
                        }
                    ]]]
                }),
            )
            .unwrap();

            // Answer actor queries until client disconnects cleanly.
            while let Ok(req) = read_rdp_packet(&mut reader) {
                let to = req["to"].as_str().unwrap_or("");
                match req["type"].as_str().unwrap_or("") {
                    "getRequestHeaders" => {
                        let headers = if to == "net3" {
                            json!([
                                { "name": "Content-Type", "value": "application/json" },
                                { "name": "Authorization", "value": "Bearer super-secret-token" },
                                { "name": "X-Custom", "value": "zendia-test" }
                            ])
                        } else {
                            json!([{ "name": "Accept", "value": "*/*" }])
                        };
                        write_rdp_packet(&mut writer, &json!({ "from": to, "headers": headers })).unwrap();
                    }
                    "getRequestPostData" => {
                        write_rdp_packet(
                            &mut writer,
                            &json!({ "from": to, "postData": { "text": "{\"q\":\"widgets\"}" } }),
                        )
                        .unwrap();
                    }
                    "getResponseContent" => {
                        let (mime, text) = match to {
                            "net1" => ("text/html", "<html><body>Hi</body></html>"),
                            "net2" => ("text/css", "body{color:black}"),
                            _ => ("application/json", "{\"ok\":true,\"n\":3}"),
                        };
                        write_rdp_packet(
                            &mut writer,
                            &json!({
                                "from": to,
                                "content": { "text": text, "encoding": null, "mimeType": mime, "size": text.len() },
                                "contentDiscarded": false
                            }),
                        )
                        .unwrap();
                    }
                    _ => {}
                }
            }
            eof_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });

        let feed = DevToolsNetworkFeed::new(Arc::new(move || Some(port)));
        assert!(feed.watch_tab(TabId(7), 42, true));
        assert!(feed.is_watching(TabId(7)));

        // Wait briefly for the 3 pushed events + actor queries to settle.
        let mut drained = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while drained.len() < 3 && Instant::now() < deadline {
            drained.extend(feed.drain_tab(TabId(7)));
            if drained.len() < 3 {
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(drained.len(), 3, "expected 3 captured requests, got: {drained:?}");

        let doc = drained.iter().find(|e| e["type"] == "document").unwrap();
        assert_eq!(doc["status"], 200);
        assert_eq!(doc["body"], "<html><body>Hi</body></html>");

        let css = drained.iter().find(|e| e["type"] == "style").unwrap();
        assert_eq!(css["cached"], true);
        assert_eq!(css["body"], "body{color:black}");

        let post = drained.iter().find(|e| e["type"] == "fetch").unwrap();
        assert_eq!(post["method"], "POST");
        assert_eq!(post["status"], 201);
        assert_eq!(post["requestBody"], "{\"q\":\"widgets\"}");
        assert_eq!(post["body"], "{\"ok\":true,\"n\":3}");
        assert_eq!(post["headers"]["x-custom"], "zendia-test");
        assert_eq!(post["headers"]["authorization"], "Bearer super-secret-token");

        // Yielding to external DevTools disconnects cleanly.
        feed.yield_to_external_client();
        assert!(!feed.is_watching(TabId(7)));
        server.join().unwrap();
        assert!(eof_seen.load(std::sync::atomic::Ordering::SeqCst));
        feed.shutdown();
    }

    #[test]
    fn flushes_in_flight_requests_on_will_navigate_and_target_destroyed() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().unwrap().port();

        let server = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut writer = stream.try_clone().unwrap();
            let mut reader = BufReader::new(stream);

            write_rdp_packet(
                &mut writer,
                &json!({ "from": "root", "applicationType": "browser", "traits": {} }),
            )
            .unwrap();

            let p1 = read_rdp_packet(&mut reader).unwrap();
            let bid = p1["browserId"].as_u64().unwrap();
            write_rdp_packet(&mut writer, &json!({ "from": "root", "tab": { "actor": "tab1" } })).unwrap();
            let _ = read_rdp_packet(&mut reader).unwrap();
            write_rdp_packet(&mut writer, &json!({ "from": "tab1", "actor": "watcher1" })).unwrap();
            let _ = read_rdp_packet(&mut reader).unwrap();
            write_rdp_packet(&mut writer, &json!({ "from": "watcher1" })).unwrap();

            // Start a navigation document request whose completion event is dropped by FrameActor::on_navigation_started.
            write_rdp_packet(
                &mut writer,
                &json!({
                    "from": "frame1",
                    "type": "resources-available-array",
                    "array": [["network-event", [
                        {
                            "actor": "net-nav",
                            "resourceId": 201,
                            "browsingContextID": bid,
                            "url": "http://127.0.0.1:8890/reloaded.html",
                            "method": "GET",
                            "isNavigationRequest": true,
                            "cause": { "type": "document" },
                            "fromCache": false
                        }
                    ]]]
                }),
            )
            .unwrap();

            // Upstream emits will-navigate and switches frame targets (destroying net-nav before headers answer).
            write_rdp_packet(
                &mut writer,
                &json!({
                    "from": "frame1",
                    "type": "resources-available-array",
                    "array": [["document-event", [{ "name": "will-navigate" }]]]
                }),
            )
            .unwrap();
            write_rdp_packet(
                &mut writer,
                &json!({
                    "from": "watcher1",
                    "type": "target-destroyed-form",
                    "target": { "browsingContextID": bid }
                }),
            )
            .unwrap();

            // Reply with root noSuchActor for any late query on the destroyed actor.
            while let Ok(req) = read_rdp_packet(&mut reader) {
                let to = req["to"].as_str().unwrap_or("");
                write_rdp_packet(
                    &mut writer,
                    &json!({
                        "from": "root",
                        "error": "noSuchActor",
                        "message": format!("No such actor for ID: {to}")
                    }),
                )
                .unwrap();
            }
        });

        let feed = DevToolsNetworkFeed::new(Arc::new(move || Some(port)));
        assert!(feed.watch_tab(TabId(9), 77, true));

        let mut drained = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while drained.is_empty() && Instant::now() < deadline {
            drained.extend(feed.drain_tab(TabId(9)));
            if drained.is_empty() {
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(drained.len(), 1, "expected flushed nav doc request, got: {drained:?}");
        assert_eq!(drained[0]["url"], "http://127.0.0.1:8890/reloaded.html");
        assert_eq!(drained[0]["type"], "document");

        feed.shutdown();
        server.join().unwrap();
    }
}
