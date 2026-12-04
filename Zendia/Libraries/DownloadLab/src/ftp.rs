// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A small FTP and FTPS server for engine tests: plain, explicit `AUTH TLS` and implicit TLS; passive (`EPSV`,
//! `PASV`) and active (`EPRT`, `PORT`) data; `SIZE`, `MDTM`, `REST`, `RETR`, `MLSD`, `LIST`, `NLST`; a command log;
//! and faults (data dropped after N bytes, `REST` refused, a changed file date, a session limit).

use crate::virtual_stream_byte;
use rustls::ServerConfig;
use rustls_pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio_rustls::TlsAcceptor;

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// How the server speaks TLS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FtpTls {
    /// Plain FTP; `AUTH TLS` is refused.
    None,
    /// Plain greeting, `AUTH TLS` offered.
    Explicit,
    /// TLS from the first byte (`ftps://`).
    Implicit,
}

/// A file the server offers.
#[derive(Clone, Debug)]
pub enum FtpFile {
    Bytes(Vec<u8>),
    /// `len` bytes of the lab's deterministic stream (`virtual_stream_byte`).
    Generated {
        len: u64,
        xor_mask: u8,
    },
}

impl FtpFile {
    fn len(&self) -> u64 {
        match self {
            Self::Bytes(b) => b.len() as u64,
            Self::Generated { len, .. } => *len,
        }
    }

    fn fill(&self, offset: u64, out: &mut [u8]) {
        match self {
            Self::Bytes(b) => {
                let start = offset as usize;
                out.copy_from_slice(&b[start..start + out.len()]);
            }
            Self::Generated { xor_mask, .. } => {
                for (i, byte) in out.iter_mut().enumerate() {
                    *byte = virtual_stream_byte(offset + i as u64, *xor_mask);
                }
            }
        }
    }
}

/// Faults and limits, changeable while the server runs.
#[derive(Clone, Debug, Default)]
pub struct FtpFaults {
    /// Close each data connection after this many bytes.
    pub drop_data_after: Option<u64>,
    /// Answer `REST` with 502.
    pub no_rest: bool,
    /// Refuse logins past this many simultaneous sessions (421).
    pub max_sessions: Option<usize>,
    /// Throttle each data connection to roughly this many bytes per second.
    pub bytes_per_sec: Option<u64>,
    /// Answer `MLSD` with 502, as old servers do.
    pub no_mlsd: bool,
}

struct Shared {
    tls: FtpTls,
    acceptor: Option<TlsAcceptor>,
    users: Vec<(String, String)>,
    allow_anonymous: bool,
    files: Mutex<BTreeMap<String, FtpFile>>,
    mtime: AtomicU64,
    faults: Mutex<FtpFaults>,
    log: Mutex<Vec<String>>,
    sessions: AtomicUsize,
    retr_count: AtomicUsize,
}

/// A running lab FTP server on `127.0.0.1`.
pub struct FtpLabServer {
    addr: SocketAddr,
    shared: Arc<Shared>,
    cert_der: Option<CertificateDer<'static>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl FtpLabServer {
    /// Starts a server. `users` are accepted logins; anonymous logins work when `allow_anonymous` is set.
    pub async fn start(tls: FtpTls, users: Vec<(String, String)>, allow_anonymous: bool) -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let (acceptor, cert_der) = if tls == FtpTls::None {
            (None, None)
        } else {
            let (acceptor, cert) = make_acceptor()?;
            (Some(acceptor), Some(cert))
        };
        let shared = Arc::new(Shared {
            tls,
            acceptor,
            users,
            allow_anonymous,
            files: Mutex::new(BTreeMap::new()),
            // 2024-05-01 12:00:00 UTC.
            mtime: AtomicU64::new(1_714_564_800),
            faults: Mutex::new(FtpFaults::default()),
            log: Mutex::new(Vec::new()),
            sessions: AtomicUsize::new(0),
            retr_count: AtomicUsize::new(0),
        });
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();
        let task_shared = Arc::clone(&shared);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => break,
                    accepted = listener.accept() => {
                        let Ok((stream, _)) = accepted else { break };
                        let shared = Arc::clone(&task_shared);
                        tokio::spawn(async move {
                            let _ = serve_session(stream, shared).await;
                        });
                    }
                }
            }
        });
        Ok(Self {
            addr,
            shared,
            cert_der,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// `ftp://127.0.0.1:<port><path>` (or `ftps://` for implicit TLS).
    pub fn url(&self, path: &str) -> String {
        let scheme = if self.shared.tls == FtpTls::Implicit {
            "ftps"
        } else {
            "ftp"
        };
        format!("{scheme}://127.0.0.1:{}{path}", self.addr.port())
    }

    /// The server's self-signed certificate, for the client to trust.
    pub fn certificate(&self) -> Option<CertificateDer<'static>> {
        self.cert_der.clone()
    }

    pub fn add_file(&self, path: &str, file: FtpFile) {
        self.shared
            .files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), file);
    }

    /// Sets the date every file reports through `MDTM` and listings.
    pub fn set_mtime(&self, unix: u64) {
        self.shared.mtime.store(unix, Ordering::SeqCst);
    }

    pub fn set_faults(&self, faults: FtpFaults) {
        *self.shared.faults.lock().unwrap_or_else(|e| e.into_inner()) = faults;
    }

    /// Every command received, oldest first (`PASS` arguments are hidden).
    pub fn commands(&self) -> Vec<String> {
        self.shared.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// How many `RETR` commands started a transfer.
    pub fn retr_count(&self) -> usize {
        self.shared.retr_count.load(Ordering::SeqCst)
    }

    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for FtpLabServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn make_acceptor() -> std::io::Result<(TlsAcceptor, CertificateDer<'static>)> {
    let to_io = |e: rcgen::Error| std::io::Error::other(e.to_string());
    let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).map_err(to_io)?;
    params
        .subject_alt_names
        .push(rcgen::SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    let key = rcgen::KeyPair::generate().map_err(to_io)?;
    let cert = params.self_signed(&key).map_err(to_io)?;
    let cert_der = CertificateDer::from(cert.der().to_vec());
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| std::io::Error::other(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(vec![cert_der.clone()], key_der)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok((TlsAcceptor::from(Arc::new(config)), cert_der))
}

enum DataPlan {
    None,
    Passive(TcpListener),
    Active(SocketAddr),
}

struct SessionGuard(Arc<Shared>);

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.0.sessions.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn serve_session(tcp: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    shared.sessions.fetch_add(1, Ordering::SeqCst);
    let _guard = SessionGuard(Arc::clone(&shared));
    let mut stream: Box<dyn Stream> = match (&shared.acceptor, shared.tls) {
        (Some(acceptor), FtpTls::Implicit) => Box::new(acceptor.accept(tcp).await?),
        _ => Box::new(tcp),
    };
    let over_limit = {
        let faults = shared.faults.lock().unwrap_or_else(|e| e.into_inner());
        faults
            .max_sessions
            .is_some_and(|max| shared.sessions.load(Ordering::SeqCst) > max)
    };
    if over_limit {
        reply(&mut stream, "421 Too many connections").await?;
        return Ok(());
    }
    reply(&mut stream, "220 Zendia lab FTP ready").await?;

    let mut buf: Vec<u8> = Vec::new();
    let mut user: Option<String> = None;
    let mut logged_in = false;
    let mut protected = false;
    let mut rest: u64 = 0;
    let mut data = DataPlan::None;

    loop {
        let Some(line) = read_line(&mut stream, &mut buf).await? else {
            return Ok(());
        };
        let (cmd, arg) = match line.split_once(' ') {
            Some((c, a)) => (c.to_ascii_uppercase(), a.to_string()),
            None => (line.to_ascii_uppercase(), String::new()),
        };
        shared
            .log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(if cmd == "PASS" {
                "PASS ****".to_string()
            } else {
                line.clone()
            });

        match cmd.as_str() {
            "AUTH" => {
                if shared.tls == FtpTls::Explicit && arg.eq_ignore_ascii_case("TLS") {
                    reply(&mut stream, "234 AUTH TLS ok").await?;
                    let acceptor = shared.acceptor.clone().expect("explicit TLS has an acceptor");
                    stream = Box::new(acceptor.accept(stream).await?);
                    buf.clear();
                } else {
                    reply(&mut stream, "502 TLS not available").await?;
                }
            }
            "PBSZ" => reply(&mut stream, "200 PBSZ=0").await?,
            "PROT" => {
                protected = arg.eq_ignore_ascii_case("P");
                reply(&mut stream, "200 Protection set").await?;
            }
            "USER" => {
                user = Some(arg);
                reply(&mut stream, "331 Password please").await?;
            }
            "PASS" => {
                let name = user.clone().unwrap_or_default();
                let ok = (shared.allow_anonymous && (name == "anonymous" || name == "ftp"))
                    || shared.users.iter().any(|(u, p)| *u == name && *p == arg);
                if ok {
                    logged_in = true;
                    reply(&mut stream, "230 Logged in").await?;
                } else {
                    reply(&mut stream, "530 Login incorrect").await?;
                }
            }
            "QUIT" => {
                reply(&mut stream, "221 Bye").await?;
                return Ok(());
            }
            "NOOP" => reply(&mut stream, "200 OK").await?,
            "SYST" => reply(&mut stream, "215 UNIX Type: L8").await?,
            "FEAT" => {
                reply(
                    &mut stream,
                    "211-Features:\r\n EPSV\r\n MDTM\r\n MLST type*;size*;modify*;\r\n REST STREAM\r\n SIZE\r\n UTF8\r\n211 End",
                )
                .await?
            }
            _ if !logged_in => reply(&mut stream, "530 Please log in").await?,
            "TYPE" => reply(&mut stream, "200 Binary").await?,
            "OPTS" => reply(&mut stream, "200 OK").await?,
            "PWD" => reply(&mut stream, "257 \"/\"").await?,
            "CWD" => reply(&mut stream, "250 OK").await?,
            "SIZE" => match file_len(&shared, &arg) {
                Some(len) => reply(&mut stream, &format!("213 {len}")).await?,
                None => reply(&mut stream, "550 No such file").await?,
            },
            "MDTM" => match file_len(&shared, &arg) {
                Some(_) => {
                    let stamp = mdtm_stamp(shared.mtime.load(Ordering::SeqCst));
                    reply(&mut stream, &format!("213 {stamp}")).await?;
                }
                None => reply(&mut stream, "550 No such file").await?,
            },
            "REST" => {
                let no_rest = shared.faults.lock().unwrap_or_else(|e| e.into_inner()).no_rest;
                match arg.trim().parse::<u64>() {
                    Ok(n) if !no_rest => {
                        rest = n;
                        reply(&mut stream, &format!("350 Restarting at {n}")).await?;
                    }
                    _ => reply(&mut stream, "502 REST not supported").await?,
                }
            }
            "EPSV" => {
                let listener = TcpListener::bind("127.0.0.1:0").await?;
                let port = listener.local_addr()?.port();
                data = DataPlan::Passive(listener);
                reply(&mut stream, &format!("229 Entering Extended Passive Mode (|||{port}|)")).await?;
            }
            "PASV" => {
                let listener = TcpListener::bind("127.0.0.1:0").await?;
                let port = listener.local_addr()?.port();
                data = DataPlan::Passive(listener);
                reply(
                    &mut stream,
                    &format!("227 Entering Passive Mode (127,0,0,1,{},{})", port >> 8, port & 0xff),
                )
                .await?;
            }
            "EPRT" => match parse_eprt(&arg) {
                Some(addr) => {
                    data = DataPlan::Active(addr);
                    reply(&mut stream, "200 EPRT ok").await?;
                }
                None => reply(&mut stream, "501 Bad EPRT").await?,
            },
            "PORT" => match parse_port(&arg) {
                Some(addr) => {
                    data = DataPlan::Active(addr);
                    reply(&mut stream, "200 PORT ok").await?;
                }
                None => reply(&mut stream, "501 Bad PORT").await?,
            },
            "RETR" => {
                let file = shared
                    .files
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&normalize(&arg))
                    .cloned();
                let Some(file) = file else {
                    reply(&mut stream, "550 No such file").await?;
                    continue;
                };
                let offset = std::mem::take(&mut rest).min(file.len());
                let plan = std::mem::replace(&mut data, DataPlan::None);
                reply(&mut stream, "150 Opening data connection").await?;
                shared.retr_count.fetch_add(1, Ordering::SeqCst);
                let Some(mut conn) = open_data(plan, protected, &shared).await? else {
                    reply(&mut stream, "425 Cannot open data connection").await?;
                    continue;
                };
                let faults = shared.faults.lock().unwrap_or_else(|e| e.into_inner()).clone();
                match send_file(&mut conn, &file, offset, &faults).await {
                    Ok(true) => {
                        let _ = conn.shutdown().await;
                        drop(conn);
                        reply(&mut stream, "226 Transfer complete").await?;
                    }
                    Ok(false) => {
                        drop(conn);
                        reply(&mut stream, "426 Connection closed; transfer aborted").await?;
                    }
                    Err(_) => {
                        drop(conn);
                        reply(&mut stream, "426 Connection closed; transfer aborted").await?;
                    }
                }
            }
            "MLSD" if shared.faults.lock().unwrap().no_mlsd => {
                reply(&mut stream, "502 Command not implemented").await?;
            }
            "MLSD" | "LIST" | "NLST" => {
                let plan = std::mem::replace(&mut data, DataPlan::None);
                let listing = list_dir(&shared, &arg, &cmd);
                reply(&mut stream, "150 Here comes the listing").await?;
                let Some(mut conn) = open_data(plan, protected, &shared).await? else {
                    reply(&mut stream, "425 Cannot open data connection").await?;
                    continue;
                };
                conn.write_all(listing.as_bytes()).await?;
                let _ = conn.shutdown().await;
                drop(conn);
                reply(&mut stream, "226 Listing sent").await?;
            }
            _ => reply(&mut stream, "502 Command not implemented").await?,
        }
    }
}

async fn open_data(plan: DataPlan, protected: bool, shared: &Shared) -> std::io::Result<Option<Box<dyn Stream>>> {
    let tcp = match plan {
        DataPlan::None => return Ok(None),
        DataPlan::Passive(listener) => {
            match tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept()).await {
                Ok(Ok((s, _))) => s,
                _ => return Ok(None),
            }
        }
        DataPlan::Active(addr) => match TcpStream::connect(addr).await {
            Ok(s) => s,
            Err(_) => return Ok(None),
        },
    };
    match (&shared.acceptor, protected) {
        (Some(acceptor), true) => Ok(Some(Box::new(acceptor.accept(tcp).await?))),
        _ => Ok(Some(Box::new(tcp))),
    }
}

/// Sends `file` from `offset`. `Ok(false)` when a fault cut it short or the client went away.
async fn send_file(
    conn: &mut Box<dyn Stream>,
    file: &FtpFile,
    offset: u64,
    faults: &FtpFaults,
) -> std::io::Result<bool> {
    let total = file.len();
    let mut pos = offset;
    let mut sent: u64 = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    let started = std::time::Instant::now();
    while pos < total {
        let mut n = ((total - pos) as usize).min(chunk.len());
        if let Some(limit) = faults.drop_data_after {
            if sent >= limit {
                return Ok(false);
            }
            n = n.min((limit - sent) as usize);
        }
        if let Some(rate) = faults.bytes_per_sec {
            n = n.min((rate / 20).max(1024) as usize);
        }
        file.fill(pos, &mut chunk[..n]);
        if conn.write_all(&chunk[..n]).await.is_err() {
            return Ok(false);
        }
        pos += n as u64;
        sent += n as u64;
        if let Some(rate) = faults.bytes_per_sec {
            let due = std::time::Duration::from_secs_f64(sent as f64 / rate as f64);
            let elapsed = started.elapsed();
            if due > elapsed {
                tokio::time::sleep(due - elapsed).await;
            }
        }
    }
    Ok(true)
}

fn normalize(path: &str) -> String {
    let p = path.trim();
    if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    }
}

fn file_len(shared: &Shared, path: &str) -> Option<u64> {
    shared
        .files
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&normalize(path))
        .map(FtpFile::len)
}

/// Lists the files and folders directly inside `dir`.
fn list_dir(shared: &Shared, arg: &str, cmd: &str) -> String {
    let dir_arg = arg.split_whitespace().find(|a| !a.starts_with('-')).unwrap_or("/");
    let mut dir = normalize(dir_arg);
    if !dir.ends_with('/') {
        dir.push('/');
    }
    let stamp = mdtm_stamp(shared.mtime.load(Ordering::SeqCst));
    let files = shared.files.lock().unwrap_or_else(|e| e.into_inner());
    let mut entries: BTreeMap<String, Option<u64>> = BTreeMap::new();
    for (path, file) in files.iter() {
        let Some(rest) = path.strip_prefix(&dir) else {
            continue;
        };
        match rest.split_once('/') {
            Some((folder, _)) => {
                entries.entry(folder.to_string()).or_insert(None);
            }
            None => {
                entries.insert(rest.to_string(), Some(file.len()));
            }
        }
    }
    let mut out = String::new();
    for (name, size) in entries {
        match (cmd, size) {
            ("MLSD", Some(len)) => out.push_str(&format!("type=file;size={len};modify={stamp}; {name}\r\n")),
            ("MLSD", None) => out.push_str(&format!("type=dir;modify={stamp}; {name}\r\n")),
            ("LIST", Some(len)) => out.push_str(&format!("-rw-r--r-- 1 ftp ftp {len:>12} May 01 12:00 {name}\r\n")),
            ("LIST", None) => out.push_str(&format!("drwxr-xr-x 2 ftp ftp {:>12} May 01 12:00 {name}\r\n", 4096)),
            _ => out.push_str(&format!("{name}\r\n")),
        }
    }
    out
}

fn mdtm_stamp(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let rem = unix % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn parse_eprt(arg: &str) -> Option<SocketAddr> {
    let delim = arg.chars().next()?;
    let parts: Vec<&str> = arg.split(delim).collect();
    let ip: IpAddr = parts.get(2)?.parse().ok()?;
    let port: u16 = parts.get(3)?.parse().ok()?;
    Some(SocketAddr::new(ip, port))
}

fn parse_port(arg: &str) -> Option<SocketAddr> {
    let n: Vec<u16> = arg.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    if n.len() != 6 {
        return None;
    }
    let ip = Ipv4Addr::new(n[0] as u8, n[1] as u8, n[2] as u8, n[3] as u8);
    Some(SocketAddr::new(IpAddr::V4(ip), n[4] * 256 + n[5]))
}

async fn reply(stream: &mut Box<dyn Stream>, text: &str) -> std::io::Result<()> {
    // One write per reply: split writes meet Nagle and delayed ACKs and cost ~40 ms each.
    stream.write_all(format!("{text}\r\n").as_bytes()).await?;
    stream.flush().await
}

async fn read_line(stream: &mut Box<dyn Stream>, buf: &mut Vec<u8>) -> std::io::Result<Option<String>> {
    loop {
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = buf.drain(..=pos).collect();
            return Ok(Some(
                String::from_utf8_lossy(&line)
                    .trim_end_matches(['\r', '\n'])
                    .to_string(),
            ));
        }
        let mut tmp = [0u8; 1024];
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}
