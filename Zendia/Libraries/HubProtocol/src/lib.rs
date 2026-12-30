/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The UI's end of its connection to the Hub, in Rust: the Hub's messages and the types they carry, starting the Hub,
//! and the connection that sends to it and hands on what it tells the UI.

#[macro_use]
extern crate zendia_print;

pub mod ipc_types;
pub mod location;

use libipc_rust::Attachment;
use libipc_rust::transport::Transport;
use libipc_rust::wire::{self, Decoder, EndpointMessage, SyncMessage};
use std::io;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Platform IPC handle passed to [`HubConnection::new`].
#[cfg(all(unix, not(target_vendor = "apple")))]
pub type HubSocket = UnixStream;
#[cfg(target_vendor = "apple")]
pub type HubSocket = Transport;
#[cfg(windows)]
pub type HubSocket = Transport;

pub use ipc_types::hub_client::Message as HubMessage;
pub use ipc_types::*;

/// Converts a standard [`std::fs::File`] into a wire [`libipc_rust::wire::File`] across Unix and Windows.
pub fn wire_file_from_std(file: std::fs::File) -> libipc_rust::wire::File {
    #[cfg(unix)]
    {
        libipc_rust::wire::File(file.into())
    }
    #[cfg(windows)]
    {
        let handle: std::os::windows::io::OwnedHandle = file.into();
        libipc_rust::wire::File(handle.into())
    }
}

/// What the reader thread hands to the UI.
pub enum Incoming {
    Message(Box<HubMessage>),
    /// The Hub closed the connection, or sent something it must not. Either way, it is gone for the UI.
    Disconnected,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Encode(wire::EncodeError),
    Decode(wire::DecodeError),
    Disconnected,
    UnexpectedResponse { expected: i32, got: i32 },
    HubNotFound,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(f, "{error}"),
            Self::Encode(error) => write!(f, "could not encode a message: {error:?}"),
            Self::Decode(error) => write!(f, "could not decode a message: {error:?}"),
            Self::Disconnected => write!(f, "the Hub is gone"),
            Self::UnexpectedResponse { expected, got } => {
                write!(f, "the Hub answered with message {got}, not {expected}")
            }
            Self::HubNotFound => write!(f, "unable to find the Hub"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<wire::EncodeError> for Error {
    fn from(error: wire::EncodeError) -> Self {
        Self::Encode(error)
    }
}

impl From<wire::DecodeError> for Error {
    fn from(error: wire::DecodeError) -> Self {
        Self::Decode(error)
    }
}

type RawMessage = (Vec<u8>, Vec<Attachment>);

/// How long the UI waits for the Hub to answer a synchronous message before it takes the Hub to be stuck.
const SYNC_RESPONSE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct HubConnection {
    transport: Arc<Transport>,
    // NB: The UI sends synchronous messages from one thread, one at a time, so one answer at most is ever awaited.
    // The `usize` tracks timed-out in-flight responses whose late replies must be skipped in FIFO order so they
    // never desynchronize a subsequent `send_sync` caller.
    responses: Mutex<(Receiver<RawMessage>, usize)>,
    /// A second handle on the socket, so `shutdown` can end the connection while the transport is still shared.
    #[cfg(all(unix, not(target_vendor = "apple")))]
    shutdown_handle: Option<UnixStream>,
}

impl HubConnection {
    /// Starts reading what the Hub sends on a thread of its own. Each message the UI handles goes to `on_message`,
    /// which must hand it to the UI thread, and the answers to synchronous messages go to whoever awaits them.
    pub fn new(socket: HubSocket, on_message: impl Fn(Incoming) + Send + 'static) -> Result<Arc<Self>, Error> {
        #[cfg(all(unix, not(target_vendor = "apple")))]
        let (transport, shutdown_handle) = {
            let shutdown_handle = socket.try_clone().ok();
            let transport = Arc::new(Transport::new(socket.into())?);
            (transport, shutdown_handle)
        };
        #[cfg(not(all(unix, not(target_vendor = "apple"))))]
        let transport = Arc::new(socket);
        let (response_sender, responses) = mpsc::channel();
        let connection = Arc::new(Self {
            transport: Arc::clone(&transport),
            responses: Mutex::new((responses, 0)),
            #[cfg(all(unix, not(target_vendor = "apple")))]
            shutdown_handle,
        });
        std::thread::Builder::new()
            .name("Hub reader".to_string())
            .spawn(move || read_messages(&transport, &response_sender, &on_message))?;
        Ok(connection)
    }

    pub fn post<M: EndpointMessage>(&self, message: M) -> Result<(), Error> {
        let (bytes, attachments) = message.encode_message()?;
        self.transport.post_message(bytes, attachments).map_err(|error| {
            if error.kind() == io::ErrorKind::NotConnected {
                Error::Disconnected
            } else {
                Error::Io(error)
            }
        })
    }

    /// Ends the connection: the Hub sees it close and exits. The UI calls this when it quits, since the connection
    /// itself lives as long as the process does.
    pub fn shutdown(&self) {
        #[cfg(all(unix, not(target_vendor = "apple")))]
        if let Some(socket) = &self.shutdown_handle {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
        #[cfg(not(all(unix, not(target_vendor = "apple"))))]
        self.transport.close();
    }

    /// Sends a message and logs why it could not, for the many messages whose sender has nothing else to do then.
    pub fn post_or_log<M: EndpointMessage>(&self, message: M) {
        if let Err(error) = self.post(message) {
            eprintln!("zendia: Unable to send message {} to the Hub: {error}", M::MESSAGE_ID);
        }
    }

    pub fn send_sync<M: SyncMessage>(&self, message: M) -> Result<M::Response, Error> {
        let mut guard = self.responses.lock().unwrap_or_else(|error| error.into_inner());
        let (ref responses, ref mut stale_pending) = *guard;
        // Drain late answers that already arrived for previously timed-out calls.
        while responses.try_recv().is_ok() {
            *stale_pending = stale_pending.saturating_sub(1);
        }
        self.post(message)?;
        let deadline = std::time::Instant::now() + SYNC_RESPONSE_TIMEOUT;
        let (bytes, attachments) = loop {
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                *stale_pending = stale_pending.saturating_add(1);
                return Err(Error::Disconnected);
            }
            match responses.recv_timeout(remaining) {
                Ok(response) => {
                    if *stale_pending > 0 {
                        *stale_pending -= 1;
                        continue;
                    }
                    break response;
                }
                Err(RecvTimeoutError::Timeout) => {
                    *stale_pending = stale_pending.saturating_add(1);
                    return Err(Error::Disconnected);
                }
                Err(RecvTimeoutError::Disconnected) => return Err(Error::Disconnected),
            }
        };
        let mut decoder = Decoder::new(&bytes, attachments);
        let (_, id) = wire::decode_message_header(&mut decoder)?;
        let expected = <M::Response as EndpointMessage>::MESSAGE_ID;
        if id != expected {
            return Err(Error::UnexpectedResponse { expected, got: id });
        }
        Ok(decoder.decode()?)
    }
}

fn read_messages(transport: &Transport, responses: &Sender<RawMessage>, on_message: &impl Fn(Incoming)) {
    while let Some(received) = transport.receive() {
        let (bytes, attachments) = received.into_parts();
        let bytes: Vec<u8> = AsRef::<[u8]>::as_ref(&bytes).to_vec();
        let magic = match wire::decode_message_header(&mut Decoder::new(&bytes, Vec::new())) {
            Ok((magic, _)) => magic,
            Err(error) => {
                eprintln!("zendia: The Hub sent a message without a header: {error:?}");
                break;
            }
        };
        if magic == ipc_types::hub_server::ENDPOINT_MAGIC {
            let _ = responses.send((bytes, attachments));
            continue;
        }
        match HubMessage::decode(&bytes, attachments) {
            Ok(Some(message)) => on_message(Incoming::Message(Box::new(message))),
            // NB: The Hub tells the UI more than this UI does anything with yet.
            Ok(None) => {}
            Err(error) => {
                let id = wire::decode_message_header(&mut Decoder::new(&bytes, Vec::new()))
                    .map(|(_, id)| id)
                    .unwrap_or_default();
                eprintln!("zendia: Unable to decode message {id} from the Hub: {error:?}");
                break;
            }
        }
    }
    on_message(Incoming::Disconnected);
}

/// Finds the Hub among the helper processes of the build or installation this executable belongs to.
pub fn find_hub_executable() -> Result<PathBuf, Error> {
    if let Some(path) = std::env::var_os("LADYBIRD_HUB") {
        return Ok(PathBuf::from(path));
    }
    let executable = std::env::current_exe()?;
    let mut candidates = Vec::new();
    // NB: Ladybird names its helper processes `ladybird-*` since December 2026; `Hub` is the name before that.
    let names: &[&str] = if cfg!(windows) {
        &["ladybird-hub.exe", "Hub.exe", "ladybird-hub", "Hub"]
    } else {
        &["ladybird-hub", "Hub"]
    };
    if let Some(dir) = executable.parent() {
        for name in names {
            candidates.push(dir.join(name));
        }
    }
    for directory in executable.ancestors().skip(1) {
        for name in names {
            candidates.push(directory.join("libexec").join(name));
            candidates.push(directory.join("Build/release/libexec").join(name));
            candidates.push(directory.join("Build/release/bin").join(name));
        }
    }
    candidates
        .into_iter()
        .find(|candidate| is_executable(candidate))
        .ok_or(Error::HubNotFound)
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.metadata().map(|metadata| metadata.is_file()).unwrap_or(false)
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn decode_hex(hex: &str) -> Option<Vec<u8>> {
    let bytes = hex.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Encodes a [`WebView_SessionHistorySnapshot`] into a lossless lowercase hex string suitable for persisting in
/// `session.json`.
pub fn encode_session_history_snapshot_hex(snapshot: &WebView_SessionHistorySnapshot) -> Result<String, Error> {
    use wire::Encode as _;
    let mut encoder = wire::Encoder::new();
    snapshot.encode(&mut encoder)?;
    let (bytes, _attachments) = encoder.finish();
    Ok(encode_hex(&bytes))
}

/// Decodes a [`WebView_SessionHistorySnapshot`] previously encoded with [`encode_session_history_snapshot_hex`].
pub fn decode_session_history_snapshot_hex(hex: &str) -> Result<WebView_SessionHistorySnapshot, Error> {
    use wire::Decode as _;
    let bytes = decode_hex(hex).ok_or(Error::Decode(wire::DecodeError::UnexpectedEnd))?;
    let mut decoder = Decoder::new(&bytes, std::iter::empty());
    let snapshot = WebView_SessionHistorySnapshot::decode(&mut decoder)?;
    Ok(snapshot)
}

/// Starts the Hub, which takes over the socket it is given as its connection to the UI.
pub fn spawn_hub(hub: &Path, arguments: &[String], ui_info: Hub_UIInfo) -> Result<(Child, HubSocket), Error> {
    spawn_hub_with_env(hub, arguments, ui_info, &[])
}

/// Starts the Hub with additional environment overrides (e.g. per-profile `XDG_{CONFIG,DATA,CACHE}_HOME`) while
/// leaving the UI process's own environment untouched.
pub fn spawn_hub_with_env(
    hub: &Path,
    arguments: &[String],
    ui_info: Hub_UIInfo,
    extra_env: &[(&str, PathBuf)],
) -> Result<(Child, HubSocket), Error> {
    let mut encoder = wire::Encoder::new();
    encoder.encode_owned(ui_info)?;
    let (ui_info_bytes, _) = encoder.finish();

    #[cfg(all(unix, not(target_vendor = "apple")))]
    {
        let (ours, theirs) = UnixStream::pair()?;
        let their_fd = theirs.as_raw_fd();

        let mut command = Command::new(hub);
        command
            .args(arguments)
            .arg(format!("--ui-info={}", encode_hex(&ui_info_bytes)))
            .arg(format!("--ui-pid={}", std::process::id()))
            // NB: The Hub takes its connection to the UI from the table of handles it inherited
            //     (LibCore/InheritedHandles.h): `name:kind:value` entries.
            .env("INHERITED_HANDLES", format!("ipc:socket:{their_fd}"));
        for (key, value) in extra_env {
            command.env(key, value);
        }
        if let Some(lib_dir) = hub.parent().and_then(Path::parent).map(|prefix| prefix.join("lib"))
            && lib_dir.is_dir()
        {
            let lib_str = lib_dir.to_string_lossy();
            let next_ld = match std::env::var("LD_LIBRARY_PATH") {
                Ok(existing) if !existing.is_empty() => {
                    if existing.split(':').next() == Some(lib_str.as_ref()) {
                        existing
                    } else {
                        format!("{lib_str}:{existing}")
                    }
                }
                _ => lib_str.into_owned(),
            };
            command.env("LD_LIBRARY_PATH", next_ld);
        }
        zendia_service::detach_from_terminal(&mut command);
        // SAFETY: Between fork and exec, this only calls fcntl(), which is async-signal-safe.
        unsafe {
            command.pre_exec(move || {
                // NB: The Hub's end must outlive the exec, so it is the one descriptor that loses its close-on-exec flag.
                let flags = libc::fcntl(their_fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(their_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        drop(theirs);
        Ok((child, ours))
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        use windows_sys::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation};
        use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
        use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let (ours, theirs) = Transport::create_paired()?;
        let (broker_ours, broker_theirs) = libipc_rust::make_windows_duplex_pipe()?;
        let raw_ipc = theirs.descriptor.as_raw();
        let raw_broker = broker_theirs.as_raw();
        // SAFETY: Mark the child ends of both overlapped duplex pipes inheritable before spawning Hub.
        unsafe {
            if SetHandleInformation(raw_ipc as HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            if SetHandleInformation(raw_broker as HANDLE, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) == 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
        }
        libipc_rust::install_remote_handle_broker(broker_ours)?;
        let mut command = Command::new(hub);
        command
            .creation_flags(CREATE_NO_WINDOW)
            .args(arguments)
            .arg(format!("--ui-info={}", encode_hex(&ui_info_bytes)))
            .arg(format!("--ui-pid={}", std::process::id()))
            .env(
                "INHERITED_HANDLES",
                format!("ipc:overlapped:{raw_ipc};ui-handle-broker:overlapped:{raw_broker}"),
            );
        for (key, value) in extra_env {
            command.env(key, value);
        }
        // When launched as a GUI app (no attached console or redirected stderr), route Hub's stdout/stderr
        // (including all helper process logs via HelperOutputRelay) to `%LOCALAPPDATA%\zendia\logs\zendia.log`.
        let has_inherited_stderr = unsafe {
            let h = GetStdHandle(STD_ERROR_HANDLE);
            !h.is_null() && h != INVALID_HANDLE_VALUE && GetFileType(h) != FILE_TYPE_UNKNOWN
        };
        if !has_inherited_stderr
            && let Some(local_app_data) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())
        {
            let log_dir = PathBuf::from(local_app_data).join("zendia").join("logs");
            if std::fs::create_dir_all(&log_dir).is_ok() {
                let current_log = log_dir.join("zendia.log");
                keep_earlier_logs(&log_dir);
                if let Ok(log_file) = std::fs::File::create(&current_log) {
                    if let Ok(log_err) = log_file.try_clone() {
                        command.stdout(Stdio::from(log_file)).stderr(Stdio::from(log_err));
                    } else {
                        command.stderr(Stdio::from(log_file));
                    }
                }
            }
        }
        let child = command.spawn()?;
        drop(theirs);
        drop(broker_theirs);
        Ok((child, ours))
    }

    #[cfg(target_vendor = "apple")]
    {
        let (ours, _theirs) = Transport::create_paired()?;
        let mut command = Command::new(hub);
        command
            .args(arguments)
            .arg(format!("--ui-info={}", encode_hex(&ui_info_bytes)))
            .arg(format!("--ui-pid={}", std::process::id()));
        for (key, value) in extra_env {
            command.env(key, value);
        }
        zendia_service::detach_from_terminal(&mut command);
        let child = command.spawn()?;
        Ok((child, ours))
    }
}

/// How many logs of earlier starts are kept.
#[cfg(any(windows, test))]
const EARLIER_LOGS: usize = 5;

/// Moves `zendia.log` to `zendia.previous.log`, that one to `zendia.previous-2.log`, and so on. Every open profile is a
/// start of its own, so the log of a browser that still runs is among these.
#[cfg(any(windows, test))]
fn keep_earlier_logs(folder: &std::path::Path) {
    let log = |age: usize| {
        folder.join(match age {
            0 => "zendia.log".to_string(),
            1 => "zendia.previous.log".to_string(),
            _ => format!("zendia.previous-{age}.log"),
        })
    };
    for age in (0..EARLIER_LOGS).rev() {
        // There may be no log of that age yet, and that is fine.
        let _ = std::fs::rename(log(age), log(age + 1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_starts_leave_the_log_of_the_browser_that_runs() {
        let folder = std::env::temp_dir().join(format!("zendia-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for start in 0..8 {
            keep_earlier_logs(&folder);
            std::fs::write(folder.join("zendia.log"), start.to_string()).unwrap();
        }
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
        assert_eq!(read("zendia.log").as_deref(), Some("7"));
        assert_eq!(read("zendia.previous.log").as_deref(), Some("6"));
        assert_eq!(read("zendia.previous-5.log").as_deref(), Some("2"));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1 + EARLIER_LOGS);
        std::fs::remove_dir_all(&folder).unwrap();
    }
    use libipc_rust::wire::{ByteString, Utf8String, Utf16String};

    #[test]
    fn session_history_snapshot_round_trips_wire_hex() {
        let entry = Web_HTML_SessionHistoryEntryDescriptor {
            step: 1,
            url: URL_URL::from_serialization("http://127.0.0.1:8840/page-b"),
            document_state: Web_HTML_SessionHistoryDocumentStateDescriptor {
                id: Web_HTML_CrossProcessId {
                    namespace_id: 7,
                    local_id: 42,
                },
                history_policy_container: Web_HTML_HistoryPolicyContainer::Client(Web_HTML_DocumentStateClient::Tag),
                request_referrer: Web_Fetch_Infrastructure_RequestReferrerType::Url(URL_URL::from_serialization(
                    "http://127.0.0.1:8840/page-a",
                )),
                request_referrer_policy: Web_ReferrerPolicy_ReferrerPolicy::StrictOriginWhenCrossOrigin,
                initiator_origin: None,
                origin: Some(URL_Origin::Tuple(URL_OriginTuple {
                    scheme: Some(Utf8String::from("http")),
                    host: URL_Host::Ipv4(0x7f00_0001),
                    port: Some(8840),
                    domain: None,
                })),
                about_base_url: None,
                resource: Web_HTML_DocumentResource::Empty(AK_Empty),
                navigation_same_site_status: HTTP_Cookie_SameSiteStatus::SameSite,
                reload_pending: false,
                reload_bypasses_cache: false,
                ever_populated: true,
                user_agent_initiated: Web_HTML_UserAgentInitiated::No,
                navigable_target_name: Utf16String::from(""),
            },
            classic_history_api_state: Web_HTML_StorageSerializationRecord {
                data: ByteString(vec![1, 2, 3]),
            },
            navigation_api_state: Web_HTML_StorageSerializationRecord {
                data: ByteString(vec![]),
            },
            navigation_api_key: Utf16String::from("key-1"),
            navigation_api_id: Utf16String::from("id-1"),
            scroll_restoration_mode: Web_HTML_ScrollRestorationMode::Auto,
            scroll_position_data: Web_HTML_SessionHistoryEntryScrollPositionData {
                viewport_scroll_position: Some(Web_CSSPixelPoint { x: 0, y: 640 }),
            },
            directive_state_id: Web_HTML_CrossProcessId {
                namespace_id: 7,
                local_id: 43,
            },
            directive_state_value: None,
        };
        let snap = WebView_SessionHistorySnapshot {
            entries: vec![entry],
            used_steps: vec![0, 1],
            current_used_step_index: 1,
            document_states_holding_local_file_content: vec![],
        };
        let encoded = encode_session_history_snapshot_hex(&snap).expect("encode snapshot");
        let decoded = decode_session_history_snapshot_hex(&encoded).expect("decode snapshot");
        assert_eq!(decoded, snap);
    }
}
