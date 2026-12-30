/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The template every Zendia service process is built on: its IPC framing, protocol version handshake, launch from
//! the UI process, entering its sandbox, and restart after a crash.
//!
//! See `Zendia/Documentation/Architecture.md`, "Processes".

use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

/// Cross-platform bidirectional byte stream used between the UI process and Zendia services.
#[cfg(unix)]
pub type IpcStream = UnixStream;
/// Cross-platform bidirectional byte stream used between the UI process and Zendia services.
#[cfg(windows)]
pub type IpcStream = std::net::TcpStream;

/// Platform handle for the optional direct Hub embedder channel.
#[cfg(unix)]
pub type EmbedderHandle = OwnedFd;
/// Platform handle for the optional direct Hub embedder channel.
#[cfg(windows)]
pub type EmbedderHandle = std::net::TcpStream;

/// Creates an in-process connected pair of [`IpcStream`]s (Unix `socketpair` on Unix,
/// localhost TCP pair with `TCP_NODELAY` on Windows).
pub fn ipc_pair() -> io::Result<(IpcStream, IpcStream)> {
    #[cfg(unix)]
    {
        UnixStream::pair()
    }
    #[cfg(windows)]
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let client = std::net::TcpStream::connect(addr)?;
        let (server, _) = listener.accept()?;
        let _ = client.set_nodelay(true);
        let _ = server.set_nodelay(true);
        Ok((client, server))
    }
}

/// Environment variable carrying the inherited UI-process IPC socket descriptor in every Zendia service.
pub const ENV_UI_SOCKET_FD: &str = "ZENDIA_UI_FD";
/// Environment variable carrying the optional inherited Hub embedder-channel socket descriptor.
pub const ENV_EMBEDDER_SOCKET_FD: &str = "ZENDIA_EMBEDDER_FD";
/// Windows loopback address / shared-secret environment variable suffixes (`<ENV>_ADDR`, `<ENV>_TOKEN`).
pub const ENV_ADDR_SUFFIX: &str = "_ADDR";
pub const ENV_TOKEN_SUFFIX: &str = "_TOKEN";

/// Maximum frame body size (64 MiB — large enough for extension packages while bounding allocations).
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

/// Default timeout for synchronous request/response exchanges over a service channel.
pub const DEFAULT_SYNC_TIMEOUT: Duration = Duration::from_secs(15);

/// Wire discriminant for one [`Frame`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Request = 0,
    Response = 1,
    Event = 2,
}

impl FrameKind {
    pub fn from_byte(byte: u8) -> io::Result<Self> {
        match byte {
            0 => Ok(Self::Request),
            1 => Ok(Self::Response),
            2 => Ok(Self::Event),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown service frame kind {other}"),
            )),
        }
    }
}

/// One framed message exchanged over a Zendia service or Hub embedder channel.
///
/// Binary layout on the wire (little-endian):
/// `[u32 body_len][u8 kind][u64 id][u32 json_len][json_bytes][binary_bytes]`
/// where `body_len = 1 + 8 + 4 + json_len + binary_bytes.len()`.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub kind: FrameKind,
    pub id: u64,
    pub json: Value,
    pub binary: Vec<u8>,
}

impl Frame {
    pub fn request(id: u64, json: Value) -> Self {
        Self {
            kind: FrameKind::Request,
            id,
            json,
            binary: Vec::new(),
        }
    }

    pub fn request_with_binary(id: u64, json: Value, binary: Vec<u8>) -> Self {
        Self {
            kind: FrameKind::Request,
            id,
            json,
            binary,
        }
    }

    pub fn response_ok(id: u64, data: Value) -> Self {
        Self {
            kind: FrameKind::Response,
            id,
            json: json!({ "ok": true, "data": data }),
            binary: Vec::new(),
        }
    }

    pub fn response_ok_with_binary(id: u64, data: Value, binary: Vec<u8>) -> Self {
        Self {
            kind: FrameKind::Response,
            id,
            json: json!({ "ok": true, "data": data }),
            binary,
        }
    }

    pub fn response_err(id: u64, error: impl Into<String>) -> Self {
        Self {
            kind: FrameKind::Response,
            id,
            json: json!({ "ok": false, "error": error.into() }),
            binary: Vec::new(),
        }
    }

    pub fn event(json: Value) -> Self {
        Self {
            kind: FrameKind::Event,
            id: 0,
            json,
            binary: Vec::new(),
        }
    }

    pub fn event_with_binary(json: Value, binary: Vec<u8>) -> Self {
        Self {
            kind: FrameKind::Event,
            id: 0,
            json,
            binary,
        }
    }

    pub fn op(&self) -> Option<&str> {
        self.json.get("op").and_then(Value::as_str)
    }
}

/// Writes one framed message atomically to `writer`.
pub fn write_frame<W: Write>(writer: &mut W, frame: &Frame) -> io::Result<()> {
    let json_bytes =
        serde_json::to_vec(&frame.json).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let body_len = 1usize
        .checked_add(8)
        .and_then(|n| n.checked_add(4))
        .and_then(|n| n.checked_add(json_bytes.len()))
        .and_then(|n| n.checked_add(frame.binary.len()))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame size overflow"))?;
    if body_len > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame exceeds {MAX_FRAME_BYTES} byte limit"),
        ));
    }

    let mut header = [0u8; 4 + 1 + 8 + 4];
    header[0..4].copy_from_slice(&(body_len as u32).to_le_bytes());
    header[4] = frame.kind as u8;
    header[5..13].copy_from_slice(&frame.id.to_le_bytes());
    header[13..17].copy_from_slice(&(json_bytes.len() as u32).to_le_bytes());

    writer.write_all(&header)?;
    writer.write_all(&json_bytes)?;
    if !frame.binary.is_empty() {
        writer.write_all(&frame.binary)?;
    }
    writer.flush()
}

/// Reads one framed message from `reader`. Returns `Ok(None)` on clean EOF.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<Frame>> {
    let mut len_buf = [0u8; 4];
    match reader.read_exact(&mut len_buf) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let body_len = u32::from_le_bytes(len_buf) as usize;
    if !(13..=MAX_FRAME_BYTES).contains(&body_len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid frame body length {body_len}"),
        ));
    }
    let mut body = vec![0u8; body_len];
    reader.read_exact(&mut body)?;

    let kind = FrameKind::from_byte(body[0])?;
    let id = u64::from_le_bytes(body[1..9].try_into().expect("8-byte id"));
    let json_len = u32::from_le_bytes(body[9..13].try_into().expect("4-byte json length")) as usize;
    let json_end = 13usize
        .checked_add(json_len)
        .filter(|&end| end <= body_len)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame json_len out of range"))?;
    let json: Value = serde_json::from_slice(&body[13..json_end])
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let binary = if json_end == body_len {
        Vec::new()
    } else {
        body[json_end..].to_vec()
    };
    drop(body);
    if body_len > 256 * 1024 {
        release_unused_heap();
    }

    Ok(Some(Frame { kind, id, json, binary }))
}

/// Full-duplex client/server connection over an [`IpcStream`] with request/response correlation and an event callback.
pub struct ServiceConnection {
    writer: Mutex<IpcStream>,
    next_id: AtomicU64,
    pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Frame>>>>,
}

impl ServiceConnection {
    /// Starts a reader thread on `stream` and delivers incoming requests and events to `on_incoming`.
    /// When the remote end disconnects, `on_disconnect` runs once.
    pub fn start(
        stream: IpcStream,
        thread_name: impl Into<String>,
        on_incoming: impl Fn(Frame) + Send + 'static,
        on_disconnect: impl FnOnce() + Send + 'static,
    ) -> io::Result<Arc<Self>> {
        let mut reader = stream.try_clone()?;
        let pending: Arc<Mutex<HashMap<u64, mpsc::Sender<Frame>>>> = Arc::new(Mutex::new(HashMap::new()));
        let conn = Arc::new(Self {
            writer: Mutex::new(stream),
            next_id: AtomicU64::new(1),
            pending: Arc::clone(&pending),
        });

        std::thread::Builder::new().name(thread_name.into()).spawn(move || {
            while let Ok(Some(frame)) = read_frame(&mut reader) {
                if frame.kind == FrameKind::Response {
                    let tx = pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&frame.id);
                    if let Some(tx) = tx {
                        let _ = tx.send(frame);
                    }
                } else {
                    on_incoming(frame);
                }
            }
            // Wake any blocked sync callers immediately on disconnect.
            pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
            on_disconnect();
        })?;

        Ok(conn)
    }

    /// Sends a one-way event or response frame.
    pub fn send(&self, frame: &Frame) -> io::Result<()> {
        let mut writer = self.writer.lock().unwrap_or_else(|e| e.into_inner());
        write_frame(&mut *writer, frame)
    }

    /// Sends a one-way event JSON payload.
    pub fn send_event(&self, json: Value) -> io::Result<()> {
        self.send(&Frame::event(json))
    }

    /// Sends a synchronous request and blocks until the matching response arrives or `timeout` elapses.
    pub fn request_sync(&self, json: Value, binary: Vec<u8>, timeout: Duration) -> io::Result<Frame> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, tx);

        if let Err(error) = self.send(&Frame::request_with_binary(id, json, binary)) {
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            return Err(error);
        }

        match rx.recv_timeout(timeout) {
            Ok(frame) => Ok(frame),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                Err(io::Error::new(io::ErrorKind::TimedOut, "service request timed out"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "service disconnected"))
            }
        }
    }

    /// Closes the underlying socket to trigger shutdown on both ends.
    pub fn shutdown(&self) {
        if let Ok(writer) = self.writer.lock() {
            let _ = writer.shutdown(std::net::Shutdown::Both);
        }
    }
}

/// Protocol version handshake payload exchanged when a service connects to the UI process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandshakeInfo {
    pub service: String,
    pub protocol_version: u32,
}

/// Runs the UI side of the version handshake on a newly spawned service connection.
/// Returns `Ok(info)` if versions match, or an error describing the mismatch so the caller can disable the service
/// without crashing the browser.
pub fn verify_service_handshake(
    conn: &ServiceConnection,
    expected_service: &str,
    expected_protocol_version: u32,
) -> io::Result<HandshakeInfo> {
    let reply = conn.request_sync(
        json!({
            "op": "hello",
            "expectedService": expected_service,
            "protocolVersion": expected_protocol_version,
        }),
        Vec::new(),
        Duration::from_secs(5),
    )?;

    let ok = reply.json.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if !ok {
        let msg = reply
            .json
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("handshake rejected");
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, msg));
    }

    let data = reply.json.get("data").unwrap_or(&Value::Null);
    let service = data
        .get("service")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let protocol_version = data.get("protocolVersion").and_then(Value::as_u64).unwrap_or(0) as u32;

    if service != expected_service {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unexpected service `{service}` (expected `{expected_service}`)"),
        ));
    }
    if protocol_version != expected_protocol_version {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{expected_service} protocol version mismatch: service speaks v{protocol_version}, UI expects v{expected_protocol_version}"
            ),
        ));
    }

    Ok(HandshakeInfo {
        service,
        protocol_version,
    })
}

/// Generates a 16-byte OS CSPRNG authentication token formatted as 32 lowercase hex characters for
/// Windows loopback service IPC handshakes.
pub fn generate_ipc_token() -> String {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).expect("OS CSPRNG unavailable for IPC authentication token");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Accepts one authenticated localhost TCP client presenting the exact 32-byte `expected_token`.
pub fn accept_authenticated_tcp(
    listener: &std::net::TcpListener,
    expected_token: &str,
    timeout: Duration,
) -> io::Result<std::net::TcpStream> {
    if expected_token.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "IPC authentication token must not be empty",
        ));
    }
    listener.set_nonblocking(true)?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                stream.set_nonblocking(false)?;
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut got = vec![0u8; expected_token.len()];
                if stream.read_exact(&mut got).is_ok() && constant_time_eq(&got, expected_token.as_bytes()) {
                    let _ = stream.set_read_timeout(None);
                    return Ok(stream);
                }
                // Reject unauthenticated local probes and keep waiting until deadline.
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out waiting for service IPC connection",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err),
        }
    }
}

/// Connects to an authenticated localhost TCP listener and writes `token`.
pub fn connect_authenticated_tcp(addr: &str, token: &str) -> io::Result<std::net::TcpStream> {
    let mut stream = std::net::TcpStream::connect(addr)?;
    let _ = stream.set_nodelay(true);
    stream.write_all(token.as_bytes())?;
    stream.flush()?;
    Ok(stream)
}

/// Takes ownership of an IPC stream passed from the parent UI process in `env_var`.
///
/// Restores `FD_CLOEXEC` (Unix) and removes the inherited IPC environment variables so child processes spawned by a
/// service (e.g. `yt-dlp`, `ffmpeg`, `claude`) cannot inherit live authenticated UI/Hub IPC descriptors or tokens.
pub fn take_inherited_stream(env_var: &str) -> io::Result<IpcStream> {
    #[cfg(unix)]
    {
        let raw = std::env::var(env_var).map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("missing inherited socket environment variable `{env_var}`"),
            )
        })?;
        // SAFETY: Called during single-threaded service bootstrap before spawning worker or child processes.
        unsafe { std::env::remove_var(env_var) };
        let fd: i32 = raw.parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("invalid file descriptor in `{env_var}`: `{raw}`"),
            )
        })?;
        if fd < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "negative file descriptor"));
        }
        // Restore FD_CLOEXEC immediately so child processes spawned by this service cannot inherit the IPC socket.
        // SAFETY: Valid inherited fd; F_GETFD/F_SETFD only toggle the close-on-exec flag.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
        // SAFETY: the parent UI process cleared FD_CLOEXEC and passed exclusive ownership of `fd` to this child.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        Ok(UnixStream::from(owned))
    }
    #[cfg(windows)]
    {
        let addr_var = format!("{env_var}{ENV_ADDR_SUFFIX}");
        let token_var = format!("{env_var}{ENV_TOKEN_SUFFIX}");
        let addr = std::env::var(&addr_var).map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("missing inherited IPC address environment variable `{addr_var}`"),
            )
        })?;
        let token = std::env::var(&token_var).map_err(|_| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("missing inherited IPC token environment variable `{token_var}`"),
            )
        })?;
        // SAFETY: Called during single-threaded service bootstrap before spawning worker or child processes.
        unsafe {
            std::env::remove_var(&addr_var);
            std::env::remove_var(&token_var);
        }
        connect_authenticated_tcp(&addr, &token)
    }
}

/// Locates a Zendia service binary (such as `zendia-extension-server`) next to the current executable or via `env_var`.
pub fn find_service_executable(binary_name: &str, env_var: Option<&str>) -> io::Result<PathBuf> {
    if let Some(var) = env_var
        && let Some(path) = std::env::var_os(var)
    {
        return Ok(PathBuf::from(path));
    }

    let names: Vec<String> = if cfg!(windows) && !binary_name.ends_with(".exe") {
        vec![format!("{binary_name}.exe"), binary_name.to_string()]
    } else {
        vec![binary_name.to_string()]
    };

    let exe = std::env::current_exe()?;
    let mut candidates = Vec::new();
    for name in &names {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
            // Support running from a test binary inside `target/<profile>/deps/`.
            if let Some(parent) = dir.parent() {
                candidates.push(parent.join(name));
            }
        }
        for ancestor in exe.ancestors().skip(1) {
            candidates.push(ancestor.join("Zendia/target/release").join(name));
            candidates.push(ancestor.join("Zendia/target/debug").join(name));
        }
    }

    candidates
        .into_iter()
        .find(|candidate| is_executable(candidate))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("unable to locate service executable `{binary_name}`"),
            )
        })
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|metadata| metadata.is_file() && (metadata.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.metadata().map(|metadata| metadata.is_file()).unwrap_or(false)
    }
}

/// Starts `command` in a session of its own, and so without a terminal.
///
/// A process that uses the terminal while another job has it stops its whole process group, and an interactive shell
/// does so on purpose. When the browser was started from a terminal, its helpers' children shared the browser's group,
/// and looking up the login shell's PATH stopped the browser with all its processes.
#[cfg(unix)]
pub fn detach_from_terminal(command: &mut Command) {
    // SAFETY: Between fork and exec, this only calls setsid() and signal(), which are async-signal-safe.
    unsafe {
        command.pre_exec(|| {
            // NB: This fails only for a process that leads a group already, which a new one does not.
            let _ = libc::setsid();
            // The browser ignores these, which its children would inherit. Shells that they start expect the default.
            libc::signal(libc::SIGTTIN, libc::SIG_DFL);
            libc::signal(libc::SIGTTOU, libc::SIG_DFL);
            Ok(())
        });
    }
}

/// A newly spawned Zendia service process together with its UI stream and optional Hub embedder handle.
pub struct SpawnedService {
    pub child: Child,
    pub ui_stream: IpcStream,
    pub embedder_hub_fd: Option<EmbedderHandle>,
}

/// Spawns a Zendia service binary with an inherited UI IPC stream and an optional direct Hub embedder stream.
pub fn spawn_service(executable: &Path, args: &[String], with_embedder_channel: bool) -> io::Result<SpawnedService> {
    #[cfg(unix)]
    {
        let (ui_ours, ui_theirs) = UnixStream::pair()?;
        let ui_their_fd = ui_theirs.as_raw_fd();

        let (embedder_ours, embedder_theirs) = if with_embedder_channel {
            let (a, b) = UnixStream::pair()?;
            (Some(a), Some(b))
        } else {
            (None, None)
        };
        let embedder_their_fd = embedder_theirs.as_ref().map(AsRawFd::as_raw_fd);

        let mut command = Command::new(executable);
        command.args(args).env(ENV_UI_SOCKET_FD, ui_their_fd.to_string());
        if let Some(fd) = embedder_their_fd {
            command.env(ENV_EMBEDDER_SOCKET_FD, fd.to_string());
        }

        detach_from_terminal(&mut command);
        // SAFETY: pre_exec only invokes async-signal-safe fcntl() to clear FD_CLOEXEC on inherited socket fds.
        unsafe {
            command.pre_exec(move || {
                for fd in std::iter::once(ui_their_fd).chain(embedder_their_fd) {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }

        let child = command.spawn()?;
        drop(ui_theirs);
        drop(embedder_theirs);

        let embedder_hub_fd = embedder_ours.map(OwnedFd::from);
        Ok(SpawnedService {
            child,
            ui_stream: ui_ours,
            embedder_hub_fd,
        })
    }
    #[cfg(windows)]
    {
        let ui_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let ui_addr = ui_listener.local_addr()?.to_string();
        let ui_token = generate_ipc_token();

        let embedder_setup = if with_embedder_channel {
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let addr = listener.local_addr()?.to_string();
            let token = generate_ipc_token();
            Some((listener, addr, token))
        } else {
            None
        };

        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let mut command = Command::new(executable);
        command
            .creation_flags(CREATE_NO_WINDOW)
            .args(args)
            .env(format!("{ENV_UI_SOCKET_FD}{ENV_ADDR_SUFFIX}"), &ui_addr)
            .env(format!("{ENV_UI_SOCKET_FD}{ENV_TOKEN_SUFFIX}"), &ui_token);
        if let Some((_, ref addr, ref token)) = embedder_setup {
            command
                .env(format!("{ENV_EMBEDDER_SOCKET_FD}{ENV_ADDR_SUFFIX}"), addr)
                .env(format!("{ENV_EMBEDDER_SOCKET_FD}{ENV_TOKEN_SUFFIX}"), token);
        }

        let mut child = command.spawn()?;
        let ui_stream = match accept_authenticated_tcp(&ui_listener, &ui_token, Duration::from_secs(10)) {
            Ok(stream) => stream,
            Err(err) => {
                let _ = child.kill();
                return Err(err);
            }
        };
        let embedder_hub_fd = if let Some((listener, _, token)) = embedder_setup {
            match accept_authenticated_tcp(&listener, &token, Duration::from_secs(10)) {
                Ok(stream) => Some(stream),
                Err(err) => {
                    let _ = child.kill();
                    return Err(err);
                }
            }
        } else {
            None
        };

        Ok(SpawnedService {
            child,
            ui_stream,
            embedder_hub_fd,
        })
    }
}

/// Returns unused allocator arenas back to the OS after large parsing or IPC spikes.
pub fn release_unused_heap() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: `malloc_trim(0)` is thread-safe in glibc and only releases free heap pages to the OS.
        unsafe {
            let _ = malloc_trim(0);
        }
    }
    #[cfg(target_os = "windows")]
    {
        unsafe extern "C" {
            fn _heapmin() -> i32;
        }
        // SAFETY: `_heapmin()` releases unused committed CRT heap pages back to Windows.
        unsafe {
            let _ = _heapmin();
        }
    }
}

/// Reclaims unused heap pages and evicts cold read-only code/rodata pages (Linux) or trims the idle working set
/// (Windows) once startup or heavy package parsing has settled.
pub fn release_cold_program_pages() {
    release_unused_heap();
    #[cfg(target_os = "linux")]
    linux_program_pages::release_program_pages();
    #[cfg(target_os = "windows")]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn SetProcessWorkingSetSize(
                process: *mut std::ffi::c_void,
                minimum_working_set_size: usize,
                maximum_working_set_size: usize,
            ) -> i32;
        }
        // SAFETY: `(-1, -1)` (`usize::MAX`) asks Windows to trim cold resident pages of the current process.
        unsafe {
            let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_program_pages {
    pub(super) fn release_program_pages() {
        // SAFETY: `sysconf(_SC_PAGESIZE)` has no side effects and returns the OS page size or -1 on error.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        let Ok(mut page) = usize::try_from(page) else {
            return;
        };
        if page == 0 || !page.is_power_of_two() {
            return;
        }
        // SAFETY: The callback has the exact `dl_iterate_phdr` signature, never unwinds, and `page` outlives the call.
        unsafe {
            libc::dl_iterate_phdr(Some(release_pages_of), (&raw mut page).cast());
        }
    }

    fn align_up(value: usize, page: usize) -> Option<usize> {
        let mask = page - 1;
        value.checked_add(mask).map(|v| v & !mask)
    }

    fn align_down(value: usize, page: usize) -> usize {
        value & !(page - 1)
    }

    fn for_each_safe_range(start: usize, end: usize, excluded: &[(usize, usize)], mut visit: impl FnMut(usize, usize)) {
        if start >= end {
            return;
        }
        let mut pieces: [(usize, usize); 16] = [(0, 0); 16];
        let mut count = 1usize;
        pieces[0] = (start, end);
        for &(ex_start, ex_end) in excluded {
            if ex_start >= ex_end {
                continue;
            }
            let mut next: [(usize, usize); 16] = [(0, 0); 16];
            let mut next_count = 0usize;
            for &(p_start, p_end) in &pieces[..count] {
                if ex_end <= p_start || ex_start >= p_end {
                    if next_count < next.len() {
                        next[next_count] = (p_start, p_end);
                        next_count += 1;
                    }
                    continue;
                }
                if p_start < ex_start && next_count < next.len() {
                    next[next_count] = (p_start, ex_start);
                    next_count += 1;
                }
                if ex_end < p_end && next_count < next.len() {
                    next[next_count] = (ex_end, p_end);
                    next_count += 1;
                }
            }
            pieces = next;
            count = next_count;
            if count == 0 {
                break;
            }
        }
        for &(p_start, p_end) in &pieces[..count] {
            if p_end > p_start {
                visit(p_start, p_end);
            }
        }
    }

    unsafe fn has_text_relocations(base: usize, headers: &[libc::Elf64_Phdr]) -> bool {
        #[repr(C)]
        #[derive(Clone, Copy)]
        struct Elf64Dyn {
            d_tag: i64,
            d_val: u64,
        }
        const DT_NULL: i64 = 0;
        const DT_TEXTREL: i64 = 22;
        const DT_FLAGS: i64 = 30;
        const DF_TEXTREL: u64 = 0x4;

        for header in headers {
            if header.p_type != libc::PT_DYNAMIC || header.p_memsz == 0 {
                continue;
            }
            let Some(dyn_addr) = base.checked_add(header.p_vaddr as usize) else {
                return true;
            };
            let max_entries = (header.p_memsz as usize) / size_of::<Elf64Dyn>();
            let entries = dyn_addr as *const Elf64Dyn;
            for index in 0..max_entries {
                // SAFETY: `PT_DYNAMIC` is mapped inside this live DSO for `p_memsz` bytes.
                let entry = unsafe { *entries.add(index) };
                if entry.d_tag == DT_NULL {
                    break;
                }
                if entry.d_tag == DT_TEXTREL || (entry.d_tag == DT_FLAGS && (entry.d_val & DF_TEXTREL) != 0) {
                    return true;
                }
            }
        }
        false
    }

    unsafe extern "C" fn release_pages_of(
        info: *mut libc::dl_phdr_info,
        _: libc::size_t,
        data: *mut libc::c_void,
    ) -> libc::c_int {
        // SAFETY: `dl_iterate_phdr` passes a valid `info` and our `page` pointer.
        let (info, headers, page) = unsafe {
            if info.is_null() || data.is_null() {
                return 0;
            }
            let info = &*info;
            if info.dlpi_phdr.is_null() || info.dlpi_phnum == 0 {
                return 0;
            }
            let page = *data.cast::<usize>();
            (
                info,
                std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into()),
                page,
            )
        };
        if !info.dlpi_name.is_null() {
            // SAFETY: `dlpi_name` is a NUL-terminated string owned by the dynamic linker.
            let name = unsafe { std::ffi::CStr::from_ptr(info.dlpi_name) }.to_bytes();
            if name.windows(b"linux-vdso".len()).any(|w| w == b"linux-vdso") {
                return 0;
            }
        }
        let base = info.dlpi_addr as usize;
        // SAFETY: `headers` belong to a live loaded DSO kept pinned by `dl_iterate_phdr`.
        if unsafe { has_text_relocations(base, headers) } {
            return 0;
        }

        let mut excluded: [(usize, usize); 16] = [(0, 0); 16];
        let mut excluded_count = 0usize;
        for header in headers {
            let is_writable_load = header.p_type == libc::PT_LOAD && (header.p_flags & libc::PF_W) != 0;
            let is_relro = header.p_type == libc::PT_GNU_RELRO;
            if (!is_writable_load && !is_relro) || header.p_memsz == 0 {
                continue;
            }
            let Some(seg_start) = base.checked_add(header.p_vaddr as usize) else {
                return 0;
            };
            let Some(seg_end) = seg_start.checked_add(header.p_memsz as usize) else {
                return 0;
            };
            let Some(ex_end) = align_up(seg_end, page) else {
                return 0;
            };
            if excluded_count >= excluded.len() {
                return 0;
            }
            excluded[excluded_count] = (align_down(seg_start, page), ex_end);
            excluded_count += 1;
        }

        for header in headers {
            if header.p_type != libc::PT_LOAD || (header.p_flags & libc::PF_W) != 0 || header.p_filesz == 0 {
                continue;
            }
            let Some(seg_start) = base.checked_add(header.p_vaddr as usize) else {
                continue;
            };
            let Some(seg_file_end) = seg_start.checked_add(header.p_filesz as usize) else {
                continue;
            };
            let Some(start) = align_up(seg_start, page) else {
                continue;
            };
            let end = align_down(seg_file_end, page);
            for_each_safe_range(start, end, &excluded[..excluded_count], |piece_start, piece_end| {
                // SAFETY: Immutable, file-backed, non-RELRO, non-TEXTREL mappings fault back from page cache on demand.
                unsafe {
                    libc::madvise(piece_start as *mut _, piece_end - piece_start, libc::MADV_DONTNEED);
                }
            });
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A process that uses the terminal while it is in the background stops everything in its group, so a helper that
    /// shared the browser's group could stop the browser.
    #[cfg(unix)]
    #[test]
    fn a_detached_process_has_a_session_of_its_own() {
        let mut command = Command::new("sleep");
        command.arg("30");
        detach_from_terminal(&mut command);
        let mut child = command.spawn().unwrap();
        let pid = child.id() as libc::pid_t;
        // SAFETY: Both calls only read what the kernel knows about a child that has not been reaped.
        let (session, group) = unsafe { (libc::getsid(pid), libc::getpgid(pid)) };
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!((session, group), (pid, pid));
    }

    #[test]
    fn frame_round_trip_with_json_and_binary() {
        let frame = Frame::request_with_binary(
            42,
            json!({ "op": "serve", "url": "chrome-extension://abc/icon.png" }),
            vec![1, 2, 3, 4, 255],
        );
        let mut buf = Vec::new();
        write_frame(&mut buf, &frame).unwrap();
        let mut cursor = io::Cursor::new(buf);
        let decoded = read_frame(&mut cursor).unwrap().unwrap();
        assert_eq!(decoded, frame);
        assert!(read_frame(&mut cursor).unwrap().is_none());
    }

    #[test]
    fn service_connection_sync_request_and_handshake() {
        let (a, b) = ipc_pair().unwrap();
        let server_conn = ServiceConnection::start(b, "test-service-server", |_| {}, || {}).unwrap();
        // Replace with an echoing server on a fresh pair.
        drop(server_conn);
        drop(a);

        let (client_sock, mut server_sock) = ipc_pair().unwrap();
        let server_thread = std::thread::spawn(move || {
            let req = read_frame(&mut server_sock).unwrap().unwrap();
            assert_eq!(req.op(), Some("hello"));
            let reply = Frame::response_ok(req.id, json!({ "service": "extension_server", "protocolVersion": 1 }));
            write_frame(&mut server_sock, &reply).unwrap();
        });

        let client = ServiceConnection::start(client_sock, "test-service-client", |_| {}, || {}).unwrap();
        let info = verify_service_handshake(&client, "extension_server", 1).unwrap();
        assert_eq!(info.service, "extension_server");
        assert_eq!(info.protocol_version, 1);
        server_thread.join().unwrap();
    }

    #[test]
    fn service_handshake_rejects_version_mismatch() {
        let (client_sock, mut server_sock) = ipc_pair().unwrap();
        let server_thread = std::thread::spawn(move || {
            let req = read_frame(&mut server_sock).unwrap().unwrap();
            let reply = Frame::response_ok(req.id, json!({ "service": "extension_server", "protocolVersion": 99 }));
            write_frame(&mut server_sock, &reply).unwrap();
        });

        let client = ServiceConnection::start(client_sock, "test-mismatch-client", |_| {}, || {}).unwrap();
        let err = verify_service_handshake(&client, "extension_server", 1).unwrap_err();
        assert!(err.to_string().contains("protocol version mismatch"));
        server_thread.join().unwrap();
    }

    #[test]
    fn authenticated_tcp_ipc_rejects_wrong_token_and_accepts_valid() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let token = generate_ipc_token();
        assert_eq!(token.len(), 32);

        let token_clone = token.clone();
        let addr_clone = addr.clone();
        let client_thread = std::thread::spawn(move || {
            // Wrong token probe should be ignored by server
            let mut bad = std::net::TcpStream::connect(&addr_clone).unwrap();
            let _ = bad.write_all(b"00000000000000000000000000000000");
            drop(bad);

            let mut good = connect_authenticated_tcp(&addr_clone, &token_clone).unwrap();
            write_frame(&mut good, &Frame::event(json!({ "op": "ping" }))).unwrap();
        });

        let mut server = accept_authenticated_tcp(&listener, &token, Duration::from_secs(5)).unwrap();
        let frame = read_frame(&mut server).unwrap().unwrap();
        assert_eq!(frame.op(), Some("ping"));
        client_thread.join().unwrap();
    }

    #[test]
    fn ipc_tokens_use_csprng_and_reject_empty_tokens() {
        let t1 = generate_ipc_token();
        let t2 = generate_ipc_token();
        assert_eq!(t1.len(), 32);
        assert_eq!(t2.len(), 32);
        assert_ne!(t1, t2);
        assert!(t1.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert!(constant_time_eq(t1.as_bytes(), t1.as_bytes()));
        assert!(!constant_time_eq(t1.as_bytes(), t2.as_bytes()));
        assert!(!constant_time_eq(b"abc", b"abcd"));

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        assert_eq!(
            accept_authenticated_tcp(&listener, "", Duration::from_millis(50))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidInput
        );
    }
}
