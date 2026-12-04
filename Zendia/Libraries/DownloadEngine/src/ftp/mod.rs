// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! FTP and FTPS downloads, shaped like HTTP so the planner and workers drive them unchanged.
//!
//! A download opens a control session (plain, `AUTH TLS` when the server offers it, or implicit TLS for `ftps://`),
//! logs in, and reads the file's size (`SIZE`) and date (`MDTM`). Every piece of the file is then one data connection
//! (`EPSV`/`PASV`, or `EPRT`/`PORT` in active mode) started at its offset with `REST` + `RETR`. The answer is presented
//! as an HTTP-like [`ResponseHead`] (206 with a `Content-Range` when the server can resume, 200 otherwise) and a body
//! reader, so single-stream, segmented and resumed downloads work exactly as they do over HTTP. Control sessions are
//! pooled per server and login, and reused by the next piece.

use crate::connect::{AsyncStream, Connector, TlsMode};
use crate::error::EngineError;
use crate::http1::{ContentRange, ResponseHead};
use percent_encoding::percent_decode_str;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use url::Url;
use zendia_download_protocol::{DownloadAuthSpec, DownloadErrorKind};

/// How long an idle control session stays in the pool.
const POOL_IDLE: Duration = Duration::from_secs(60);
/// Most idle control sessions kept per server and login.
const POOL_MAX_PER_KEY: usize = 16;

/// Whether `url` is FTP or FTPS.
pub fn is_ftp_url(url: &Url) -> bool {
    matches!(url.scheme(), "ftp" | "ftps" | "ftpes")
}

/// FTP settings for one download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FtpOptions {
    /// Passive mode (`EPSV`/`PASV`); active mode (`EPRT`/`PORT`) when `false`.
    pub passive: bool,
    /// The site login; anonymous when `None` and the URL carries no user.
    pub login: Option<DownloadAuthSpec>,
    /// Skip comparing the file's date before each piece (Settings: "ignore the date when resuming").
    pub ignore_modified: bool,
}

impl Default for FtpOptions {
    fn default() -> Self {
        Self {
            passive: true,
            login: None,
            ignore_modified: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct PoolKey {
    scheme: String,
    host: String,
    port: u16,
    user: String,
}

struct PooledSession {
    session: FtpSession,
    idle_since: Instant,
}

fn pool() -> &'static Mutex<HashMap<PoolKey, Vec<PooledSession>>> {
    static POOL: OnceLock<Mutex<HashMap<PoolKey, Vec<PooledSession>>>> = OnceLock::new();
    POOL.get_or_init(|| Mutex::new(HashMap::new()))
}

fn take_pooled(key: &PoolKey) -> Option<FtpSession> {
    let mut guard = pool().lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.get_mut(key)?;
    while let Some(entry) = list.pop() {
        if entry.idle_since.elapsed() < POOL_IDLE {
            return Some(entry.session);
        }
    }
    None
}

fn return_to_pool(session: FtpSession) {
    let key = session.key.clone();
    let mut guard = pool().lock().unwrap_or_else(|e| e.into_inner());
    let list = guard.entry(key).or_default();
    list.retain(|e| e.idle_since.elapsed() < POOL_IDLE);
    if list.len() < POOL_MAX_PER_KEY {
        list.push(PooledSession {
            session,
            idle_since: Instant::now(),
        });
    }
}

/// One logged-in control connection.
struct FtpSession {
    key: PoolKey,
    stream: Box<dyn AsyncStream>,
    buf: Vec<u8>,
    /// Data connections are TLS-protected (`PROT P`).
    protected: bool,
    remote_ip: Option<IpAddr>,
    timeout: Duration,
}

/// The parts of an FTP address a session needs.
struct FtpTarget {
    key: PoolKey,
    password: String,
    path: String,
    implicit_tls: bool,
    require_tls: bool,
}

impl FtpTarget {
    fn from_url(url: &Url, login: Option<&DownloadAuthSpec>) -> Result<Self, EngineError> {
        Self::from_url_for(url, login, false)
    }

    /// Like [`Self::from_url`]; with `folder`, the address names a folder (to list) rather than a file.
    fn from_url_for(url: &Url, login: Option<&DownloadAuthSpec>, folder: bool) -> Result<Self, EngineError> {
        let host = url
            .host_str()
            .ok_or_else(|| EngineError::protocol(format!("FTP address has no host: `{url}`")))?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_string();
        let implicit_tls = url.scheme() == "ftps";
        let port = url.port().unwrap_or(if implicit_tls { 990 } else { 21 });
        let url_user = percent_decode_str(url.username()).decode_utf8_lossy().to_string();
        let url_pass = url
            .password()
            .map(|p| percent_decode_str(p).decode_utf8_lossy().to_string());
        let (user, password) = match login.filter(|l| !l.username.is_empty()) {
            Some(l) => (l.username.clone(), l.password.clone()),
            None if !url_user.is_empty() => (url_user, url_pass.unwrap_or_default()),
            None => ("anonymous".to_string(), "anonymous@".to_string()),
        };
        let path = percent_decode_str(url.path()).decode_utf8_lossy().to_string();
        if !folder && (path.is_empty() || path.ends_with('/')) {
            return Err(EngineError::protocol(format!(
                "FTP address `{url}` names a folder, not a file"
            )));
        }
        if path.contains(['\r', '\n']) {
            return Err(EngineError::protocol("FTP path contains a line break"));
        }
        Ok(Self {
            key: PoolKey {
                scheme: url.scheme().to_string(),
                host,
                port,
                user,
            },
            password,
            path,
            implicit_tls,
            require_tls: url.scheme() == "ftpes",
        })
    }
}

impl FtpSession {
    async fn open(connector: &dyn Connector, target: &FtpTarget, timeout: Duration) -> Result<Self, EngineError> {
        let tls_mode = if target.implicit_tls {
            TlsMode::Tls
        } else {
            TlsMode::Plain
        };
        let connected = connector.connect(&target.key.host, target.key.port, tls_mode).await?;
        let mut session = FtpSession {
            key: target.key.clone(),
            stream: connected.stream,
            buf: Vec::with_capacity(1024),
            protected: false,
            remote_ip: connected.remote_addr,
            timeout,
        };
        let (code, text) = session.read_reply().await?;
        if code != 220 {
            return Err(reply_error(code, &text, "The FTP server refused the connection"));
        }

        let mut secure = target.implicit_tls;
        if !secure {
            let (code, text) = session.command("AUTH TLS").await?;
            if code == 234 {
                let plain = std::mem::replace(&mut session.stream, Box::new(tokio::io::duplex(1).0));
                session.stream = connector.upgrade_tls(&target.key.host, plain).await?;
                secure = true;
            } else if target.require_tls {
                return Err(EngineError::new(
                    DownloadErrorKind::Tls,
                    format!("The FTP server does not offer TLS ({code} {text})"),
                    false,
                ));
            }
        }

        let (code, text) = session.command(&format!("USER {}", target.key.user)).await?;
        match code {
            230 => {}
            331 | 332 => {
                let (code, text) = session.command(&format!("PASS {}", target.password)).await?;
                if !(200..300).contains(&code) {
                    return Err(login_error(code, &text));
                }
            }
            _ => return Err(login_error(code, &text)),
        }

        if secure {
            let _ = session.command("PBSZ 0").await?;
            let (code, _) = session.command("PROT P").await?;
            session.protected = code == 200;
        }
        let (code, text) = session.command("TYPE I").await?;
        if code != 200 {
            return Err(reply_error(code, &text, "The FTP server refused binary mode"));
        }
        let _ = session.command("OPTS UTF8 ON").await;
        Ok(session)
    }

    async fn command(&mut self, line: &str) -> Result<(u16, String), EngineError> {
        let mut bytes = line.as_bytes().to_vec();
        bytes.extend_from_slice(b"\r\n");
        tokio::time::timeout(self.timeout, async {
            self.stream
                .write_all(&bytes)
                .await
                .map_err(|e| EngineError::io("sending an FTP command", &e))?;
            self.stream
                .flush()
                .await
                .map_err(|e| EngineError::io("sending an FTP command", &e))
        })
        .await
        .map_err(|_| EngineError::timeout("The FTP server stopped answering"))??;
        self.read_reply().await
    }

    /// Reads one reply, joining the lines of a multi-line one (`123-...` up to `123 ...`).
    async fn read_reply(&mut self) -> Result<(u16, String), EngineError> {
        let mut text = String::new();
        let mut first_code: Option<u16> = None;
        loop {
            let line = self.read_line().await?;
            let code = line.get(..3).and_then(|c| c.parse::<u16>().ok());
            let is_last = match (first_code, code) {
                (None, Some(c)) => {
                    first_code = Some(c);
                    line.as_bytes().get(3) != Some(&b'-')
                }
                (Some(fc), Some(c)) => c == fc && line.as_bytes().get(3) == Some(&b' '),
                _ => false,
            };
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line.get(4..).unwrap_or("").trim_end());
            if is_last {
                return Ok((first_code.unwrap_or(0), text));
            }
            if first_code.is_none() {
                return Err(EngineError::protocol(format!(
                    "The FTP server sent a garbled reply: `{line}`"
                )));
            }
        }
    }

    async fn read_line(&mut self) -> Result<String, EngineError> {
        loop {
            if let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=pos).collect();
                return Ok(String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_string());
            }
            if self.buf.len() > 64 * 1024 {
                return Err(EngineError::protocol("The FTP server sent an overlong reply line"));
            }
            let mut tmp = [0u8; 1024];
            let n = tokio::time::timeout(self.timeout, self.stream.read(&mut tmp))
                .await
                .map_err(|_| EngineError::timeout("The FTP server stopped answering"))?
                .map_err(|e| EngineError::io("reading an FTP reply", &e))?;
            if n == 0 {
                return Err(EngineError::network("The FTP server closed the control connection"));
            }
            self.buf.extend_from_slice(&tmp[..n]);
        }
    }

    async fn size(&mut self, path: &str) -> Result<Option<u64>, EngineError> {
        let (code, text) = self.command(&format!("SIZE {path}")).await?;
        if code == 550 {
            return Err(not_found(&text));
        }
        Ok((code == 213).then(|| text.trim().parse::<u64>().ok()).flatten())
    }

    async fn mdtm(&mut self, path: &str) -> Result<Option<u64>, EngineError> {
        let (code, text) = self.command(&format!("MDTM {path}")).await?;
        Ok((code == 213).then(|| parse_mdtm(&text)).flatten())
    }

    /// Opens a data connection and starts sending `path` from `offset`. Returns the data stream and whether the
    /// server accepted the offset.
    async fn retrieve(
        &mut self,
        connector: &dyn Connector,
        options: &FtpOptions,
        path: &str,
        offset: u64,
        ask_rest: bool,
    ) -> Result<(Box<dyn AsyncStream>, bool), EngineError> {
        enum Pending {
            Connected(Box<dyn AsyncStream>),
            Listening(tokio::net::TcpListener),
        }

        let pending = if options.passive {
            Pending::Connected(self.open_passive(connector).await?)
        } else {
            Pending::Listening(self.open_active().await?)
        };

        let mut rest_ok = false;
        if ask_rest || offset > 0 {
            let (code, text) = self.command(&format!("REST {offset}")).await?;
            rest_ok = code == 350;
            if offset > 0 && !rest_ok {
                return Err(EngineError::range_rejected(format!(
                    "The FTP server cannot start a file part way ({code} {text})"
                )));
            }
        }

        let (code, text) = self.command(&format!("RETR {path}")).await?;
        if code == 550 {
            return Err(not_found(&text));
        }
        if code != 125 && code != 150 {
            return Err(reply_error(code, &text, "The FTP server refused to send the file"));
        }

        let raw: Box<dyn AsyncStream> = match pending {
            Pending::Connected(s) => s,
            Pending::Listening(listener) => {
                let (tcp, _) = tokio::time::timeout(self.timeout, listener.accept())
                    .await
                    .map_err(|_| EngineError::timeout("The FTP server never connected back (active mode)"))?
                    .map_err(|e| EngineError::io("accepting the FTP data connection", &e))?;
                Box::new(tcp)
            }
        };
        let data = if self.protected {
            connector.upgrade_tls(&self.key.host, raw).await?
        } else {
            raw
        };
        Ok((data, rest_ok))
    }

    /// Runs a listing command (`MLSD` or `LIST`) and reads its data, at most `max_bytes`. `None` when the server does
    /// not know the command.
    async fn listing(
        &mut self,
        connector: &dyn Connector,
        options: &FtpOptions,
        command: &str,
        max_bytes: usize,
    ) -> Result<Option<String>, EngineError> {
        enum Pending {
            Connected(Box<dyn AsyncStream>),
            Listening(tokio::net::TcpListener),
        }
        let pending = if options.passive {
            Pending::Connected(self.open_passive(connector).await?)
        } else {
            Pending::Listening(self.open_active().await?)
        };
        let (code, text) = self.command(command).await?;
        if (500..=504).contains(&code) {
            return Ok(None);
        }
        if code == 550 {
            return Err(not_found(&text));
        }
        if code != 125 && code != 150 {
            return Err(reply_error(code, &text, "The FTP server refused to list the folder"));
        }
        let raw: Box<dyn AsyncStream> = match pending {
            Pending::Connected(s) => s,
            Pending::Listening(listener) => {
                let (tcp, _) = tokio::time::timeout(self.timeout, listener.accept())
                    .await
                    .map_err(|_| EngineError::timeout("The FTP server never connected back (active mode)"))?
                    .map_err(|e| EngineError::io("accepting the FTP data connection", &e))?;
                Box::new(tcp)
            }
        };
        let mut data = if self.protected {
            connector.upgrade_tls(&self.key.host, raw).await?
        } else {
            raw
        };
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let n = tokio::time::timeout(self.timeout, data.read(&mut buf))
                .await
                .map_err(|_| EngineError::timeout("The FTP folder listing stalled"))?
                .map_err(|e| EngineError::io("reading an FTP folder listing", &e))?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n]);
            if out.len() > max_bytes {
                return Err(EngineError::protocol("The FTP folder listing is too large"));
            }
        }
        let _ = data.shutdown().await;
        let (code, text) = self.read_reply().await?;
        if code != 226 && code != 250 {
            return Err(reply_error(code, &text, "The FTP folder listing failed"));
        }
        Ok(Some(String::from_utf8_lossy(&out).into_owned()))
    }

    /// Passive mode: `EPSV`, then `PASV`. The data connection always goes to the control connection's host, since
    /// servers behind NAT often advertise an address that cannot be reached.
    async fn open_passive(&mut self, connector: &dyn Connector) -> Result<Box<dyn AsyncStream>, EngineError> {
        let (code, text) = self.command("EPSV").await?;
        let port = if code == 229 {
            parse_epsv(&text)
        } else {
            let (code, text) = self.command("PASV").await?;
            if code != 227 {
                return Err(reply_error(code, &text, "The FTP server refused passive mode"));
            }
            parse_pasv(&text).map(|(_, port)| port)
        }
        .ok_or_else(|| EngineError::protocol(format!("Could not read the FTP data port from `{text}`")))?;
        let host = self.key.host.clone();
        Ok(connector.connect(&host, port, TlsMode::Plain).await?.stream)
    }

    /// Active mode: listen on the address that routes to the server and tell it with `EPRT` (or `PORT`).
    async fn open_active(&mut self) -> Result<tokio::net::TcpListener, EngineError> {
        let local_ip = self
            .remote_ip
            .and_then(local_ip_towards)
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let listener = tokio::net::TcpListener::bind(SocketAddr::new(local_ip, 0))
            .await
            .map_err(|e| EngineError::io("opening a port for FTP active mode", &e))?;
        let addr = listener
            .local_addr()
            .map_err(|e| EngineError::io("opening a port for FTP active mode", &e))?;
        let family = if addr.is_ipv6() { 2 } else { 1 };
        let (code, _) = self
            .command(&format!("EPRT |{family}|{}|{}|", addr.ip(), addr.port()))
            .await?;
        if code != 200 {
            let IpAddr::V4(v4) = addr.ip() else {
                return Err(EngineError::protocol("The FTP server refused EPRT for an IPv6 address"));
            };
            let o = v4.octets();
            let (code, text) = self
                .command(&format!(
                    "PORT {},{},{},{},{},{}",
                    o[0],
                    o[1],
                    o[2],
                    o[3],
                    addr.port() >> 8,
                    addr.port() & 0xff
                ))
                .await?;
            if code != 200 {
                return Err(reply_error(code, &text, "The FTP server refused active mode"));
            }
        }
        Ok(listener)
    }
}

/// Reads one FTP file as a body: `remaining` bytes when it is a piece, to the end otherwise.
pub struct FtpBodyReader {
    data: Option<Box<dyn AsyncStream>>,
    remaining: Option<u64>,
    reached_eof: bool,
    session: Option<FtpSession>,
}

impl FtpBodyReader {
    pub async fn read_chunk(&mut self, out: &mut [u8]) -> Result<usize, EngineError> {
        if self.remaining == Some(0) {
            return Ok(0);
        }
        let Some(data) = self.data.as_mut() else {
            return Ok(0);
        };
        let want = match self.remaining {
            Some(r) => (r.min(out.len() as u64)) as usize,
            None => out.len(),
        };
        let n = data
            .read(&mut out[..want])
            .await
            .map_err(|e| EngineError::io("reading FTP data", &e))?;
        if n == 0 {
            self.reached_eof = true;
            if self.remaining.is_some_and(|r| r > 0) {
                return Err(EngineError::network("The FTP data connection closed early"));
            }
            return Ok(0);
        }
        if let Some(r) = self.remaining.as_mut() {
            *r -= n as u64;
        }
        Ok(n)
    }

    /// Closes the data connection, reads the server's closing reply and puts the control session back in the pool.
    pub async fn finish(mut self) {
        let stopped_early = !self.reached_eof;
        if let Some(mut data) = self.data.take() {
            let _ = data.shutdown().await;
        }
        let Some(mut session) = self.session.take() else {
            return;
        };
        let quick = session.timeout.min(Duration::from_secs(5));
        let saved = session.timeout;
        session.timeout = quick;
        let mut ok = false;
        // A finished transfer ends with 226; one we stopped early usually ends with 426 (and sometimes a 226 after).
        for _ in 0..2 {
            match session.read_reply().await {
                Ok((226 | 250, _)) => {
                    ok = true;
                    break;
                }
                Ok((code, _)) if stopped_early && (400..500).contains(&code) => {
                    ok = true;
                    if session.buf.is_empty() {
                        break;
                    }
                }
                _ => break,
            }
        }
        session.timeout = saved;
        if ok {
            return_to_pool(session);
        }
    }
}

/// What a probe learned about an FTP file.
pub struct FtpOpened {
    pub head: ResponseHead,
    pub reader: FtpBodyReader,
    pub remote_ip: Option<IpAddr>,
}

/// Opens `url` from `offset` to the end (a probe or a single-stream download) and describes it as an HTTP answer.
pub async fn open_file(
    connector: &dyn Connector,
    options: &FtpOptions,
    url: &Url,
    offset: u64,
    timeout: Duration,
) -> Result<FtpOpened, EngineError> {
    let target = FtpTarget::from_url(url, options.login.as_ref())?;
    let mut session = match take_pooled(&target.key) {
        Some(s) => s,
        None => FtpSession::open(connector, &target, timeout).await?,
    };
    let size = session.size(&target.path).await?;
    let modified = session.mdtm(&target.path).await?;
    let (data, rest_ok) = session.retrieve(connector, options, &target.path, offset, true).await?;
    let remote_ip = session.remote_ip;

    let mut head = synthetic_head(size, modified, offset, None, rest_ok);
    head.mime_type = None;
    let remaining = size.map(|s| s.saturating_sub(offset));
    Ok(FtpOpened {
        head,
        reader: FtpBodyReader {
            data: Some(data),
            remaining,
            reached_eof: false,
            session: Some(session),
        },
        remote_ip,
    })
}

/// How a folder listing came: machine-readable `MLSD`, or `LIST` (as `ls -l` or DOS `dir` prints it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListingFormat {
    Mlsd,
    List,
}

/// Lists the folder at `url` (its path should end with `/`), at most `max_bytes` of listing.
pub async fn list_dir(
    connector: &dyn Connector,
    options: &FtpOptions,
    url: &Url,
    timeout: Duration,
    max_bytes: usize,
) -> Result<(String, ListingFormat), EngineError> {
    let target = FtpTarget::from_url_for(url, options.login.as_ref(), true)?;
    let mut session = match take_pooled(&target.key) {
        Some(s) => s,
        None => FtpSession::open(connector, &target, timeout).await?,
    };
    let path = if target.path.is_empty() {
        "/".to_string()
    } else {
        target.path.clone()
    };
    let result = match session
        .listing(connector, options, &format!("MLSD {path}"), max_bytes)
        .await?
    {
        Some(text) => (text, ListingFormat::Mlsd),
        None => match session
            .listing(connector, options, &format!("LIST {path}"), max_bytes)
            .await?
        {
            Some(text) => (text, ListingFormat::List),
            None => return Err(EngineError::protocol("The FTP server lists no folders")),
        },
    };
    return_to_pool(session);
    Ok(result)
}

/// Opens bytes `start..=end` of `url` for one worker. When `expected_modified` is set, the file's date must still
/// match it, or the file changed on the server.
pub async fn open_range(
    connector: &dyn Connector,
    options: &FtpOptions,
    url: &Url,
    start: u64,
    end_inclusive: u64,
    expected_modified: Option<&str>,
    timeout: Duration,
) -> Result<(ResponseHead, FtpBodyReader), EngineError> {
    let target = FtpTarget::from_url(url, options.login.as_ref())?;
    let mut session = match take_pooled(&target.key) {
        Some(s) => s,
        None => FtpSession::open(connector, &target, timeout).await?,
    };
    let mut modified = None;
    if let Some(expected) = expected_modified {
        modified = session.mdtm(&target.path).await?;
        if let Some(now) = modified
            && format_http_date(now) != expected
        {
            return Err(EngineError::new(
                DownloadErrorKind::FileChanged,
                "The file changed on the FTP server since the download started",
                false,
            ));
        }
    }
    let (data, _) = session
        .retrieve(connector, options, &target.path, start, start > 0)
        .await?;
    let len = end_inclusive.saturating_sub(start) + 1;
    let head = synthetic_head(None, modified, start, Some(end_inclusive), true);
    Ok((
        head,
        FtpBodyReader {
            data: Some(data),
            remaining: Some(len),
            reached_eof: false,
            session: Some(session),
        },
    ))
}

fn synthetic_head(
    size: Option<u64>,
    modified_unix: Option<u64>,
    offset: u64,
    end_inclusive: Option<u64>,
    rest_ok: bool,
) -> ResponseHead {
    let ranged = rest_ok && (size.is_some() || end_inclusive.is_some());
    let content_range = if ranged {
        let end = end_inclusive.or(size.map(|s| s.saturating_sub(1))).unwrap_or(0);
        Some(ContentRange {
            start: offset,
            end,
            total: size,
        })
    } else {
        None
    };
    let content_length = match (&content_range, size) {
        (Some(cr), _) => Some(cr.end.saturating_sub(cr.start) + 1),
        (None, Some(s)) => Some(s.saturating_sub(offset)),
        (None, None) => None,
    };
    ResponseHead {
        status: if ranged { 206 } else { 200 },
        headers: Vec::new(),
        content_length,
        chunked: false,
        accepts_ranges: rest_ok,
        accepts_ranges_none: !rest_ok,
        raw_content_range: content_range.as_ref().map(|cr| {
            format!(
                "bytes {}-{}/{}",
                cr.start,
                cr.end,
                cr.total.map_or("*".to_string(), |t| t.to_string())
            )
        }),
        content_range,
        etag: None,
        last_modified: modified_unix.map(format_http_date),
        content_disposition: None,
        mime_type: None,
        location: None,
        retry_after_secs: None,
        connection_close: true,
    }
}

fn reply_error(code: u16, text: &str, what: &str) -> EngineError {
    let retryable = (400..500).contains(&code);
    let kind = if retryable {
        DownloadErrorKind::ServerError
    } else {
        DownloadErrorKind::Protocol
    };
    EngineError::new(
        kind,
        format!("{what} ({code} {})", text.lines().next().unwrap_or("")),
        retryable,
    )
}

fn login_error(code: u16, text: &str) -> EngineError {
    if code == 421 {
        return EngineError::new(
            DownloadErrorKind::Refused,
            format!("The FTP server has too many connections ({code} {text})"),
            true,
        );
    }
    EngineError::new(
        DownloadErrorKind::AuthRequired,
        format!(
            "The FTP server did not accept the login ({code} {}). Check the site login.",
            text.lines().next().unwrap_or("")
        ),
        false,
    )
}

fn not_found(text: &str) -> EngineError {
    EngineError::new(
        DownloadErrorKind::NotFound,
        format!(
            "The file is not on the FTP server (550 {})",
            text.lines().next().unwrap_or("")
        ),
        false,
    )
}

/// `229 Entering Extended Passive Mode (|||6446|)`.
fn parse_epsv(text: &str) -> Option<u16> {
    let open = text.find('(')?;
    let close = text[open..].find(')')? + open;
    let inner = &text[open + 1..close];
    let delim = inner.chars().next()?;
    inner.split(delim).nth(3)?.parse().ok()
}

/// `227 Entering Passive Mode (h1,h2,h3,h4,p1,p2)`.
fn parse_pasv(text: &str) -> Option<(Ipv4Addr, u16)> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let nums: Vec<u16> = text[start..]
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .take(6)
        .filter_map(|s| s.parse().ok())
        .collect();
    if nums.len() != 6 || nums.iter().any(|&n| n > 255) {
        return None;
    }
    let ip = Ipv4Addr::new(nums[0] as u8, nums[1] as u8, nums[2] as u8, nums[3] as u8);
    Some((ip, nums[4] * 256 + nums[5]))
}

/// `MDTM` answers `YYYYMMDDHHMMSS[.sss]` in UTC.
fn parse_mdtm(text: &str) -> Option<u64> {
    let digits = text.trim().split('.').next()?;
    if digits.len() != 14 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |r: std::ops::Range<usize>| digits[r].parse::<i64>().ok();
    let (y, mo, d, h, mi, s) = (n(0..4)?, n(4..6)?, n(6..8)?, n(8..10)?, n(10..12)?, n(12..14)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    u64::try_from(days * 86_400 + h * 3600 + mi * 60 + s).ok()
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// An IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`) for `unix` seconds.
pub fn format_http_date(unix: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let secs = unix as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        DAYS[days.rem_euclid(7) as usize],
        d,
        MONTHS[(m - 1) as usize],
        y,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// The local address the system would use to reach `remote` (no packet is sent).
fn local_ip_towards(remote: IpAddr) -> Option<IpAddr> {
    let bind: SocketAddr = if remote.is_ipv6() {
        "[::]:0".parse().ok()?
    } else {
        "0.0.0.0:0".parse().ok()?
    };
    let socket = std::net::UdpSocket::bind(bind).ok()?;
    socket.connect(SocketAddr::new(remote, 9)).ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fault::parse_http_date_unix;

    #[test]
    fn parses_passive_replies() {
        assert_eq!(parse_epsv("Entering Extended Passive Mode (|||6446|)"), Some(6446));
        assert_eq!(
            parse_pasv("Entering Passive Mode (192,168,1,20,19,137)."),
            Some((Ipv4Addr::new(192, 168, 1, 20), 19 * 256 + 137))
        );
        assert_eq!(parse_pasv("Entering Passive Mode (1,2,3)"), None);
    }

    #[test]
    fn mdtm_round_trips_through_http_dates() {
        let unix = parse_mdtm("19941106084937").unwrap();
        assert_eq!(format_http_date(unix), "Sun, 06 Nov 1994 08:49:37 GMT");
        assert_eq!(parse_http_date_unix(&format_http_date(unix)), Some(unix));
        assert_eq!(
            parse_mdtm("20240229235959.123").map(format_http_date).as_deref(),
            Some("Thu, 29 Feb 2024 23:59:59 GMT")
        );
        assert_eq!(parse_mdtm("2024"), None);
    }

    #[test]
    fn heads_describe_ranges_like_http() {
        let full = synthetic_head(Some(1000), None, 0, None, true);
        assert_eq!(full.status, 206);
        assert_eq!(full.content_length, Some(1000));
        assert_eq!(full.content_range.unwrap().total, Some(1000));
        let piece = synthetic_head(None, None, 100, Some(199), true);
        assert_eq!(piece.content_length, Some(100));
        let single = synthetic_head(Some(1000), None, 0, None, false);
        assert_eq!(single.status, 200);
        assert!(single.accepts_ranges_none);
        assert_eq!(single.content_length, Some(1000));
    }

    #[test]
    fn targets_take_logins_from_settings_then_the_address() {
        let url = Url::parse("ftp://alice:s%40cret@files.example.org/pub/a%20b.iso").unwrap();
        let t = FtpTarget::from_url(&url, None).unwrap();
        assert_eq!(
            (t.key.user.as_str(), t.password.as_str(), t.path.as_str()),
            ("alice", "s@cret", "/pub/a b.iso")
        );
        let login = DownloadAuthSpec {
            username: "bob".to_string(),
            password: "pw".to_string(),
        };
        let t = FtpTarget::from_url(&url, Some(&login)).unwrap();
        assert_eq!(t.key.user, "bob");
        let anon = FtpTarget::from_url(&Url::parse("ftps://h/x.bin").unwrap(), None).unwrap();
        assert_eq!(
            (anon.key.user.as_str(), anon.key.port, anon.implicit_tls),
            ("anonymous", 990, true)
        );
        assert!(FtpTarget::from_url(&Url::parse("ftp://h/dir/").unwrap(), None).is_err());
    }
}
