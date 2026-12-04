// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Versioned IPC messages exchanged between Zendia's browser core (in the UI process) and `zendia-download-server`.

pub mod archive;
pub mod debrid;
pub mod grabber;
pub mod torrent;
pub mod video;
pub mod volumes;

use serde::{Deserialize, Serialize};

/// Service identifier expected during `zendia_service::verify_service_handshake` for `zendia-download-server`.
pub const SERVICE_NAME: &str = "download_server";

/// Service identifier expected during `zendia_service::verify_service_handshake` for `zendia-torrent-server`.
pub const TORRENT_SERVICE_NAME: &str = "torrent_server";

/// Current wire protocol version spoken between the UI process and `zendia-download-server`.
pub const PROTOCOL_VERSION: u32 = 1;

/// High-level transfer mechanism for a download item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadKind {
    #[default]
    Http,
    Ftp,
    Video,
    Torrent,
    Page,
    Gallery,
    RemoteZip,
}

/// Hash algorithm used to verify a finished download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChecksumAlgorithm {
    Md5,
    Sha1,
    Sha256,
    Sha512,
    Crc32,
}

impl ChecksumAlgorithm {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Md5 => "md5",
            Self::Sha1 => "sha1",
            Self::Sha256 => "sha256",
            Self::Sha512 => "sha512",
            Self::Crc32 => "crc32",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Md5 => "MD5",
            Self::Sha1 => "SHA-1",
            Self::Sha256 => "SHA-256",
            Self::Sha512 => "SHA-512",
            Self::Crc32 => "CRC32",
        }
    }

    pub fn from_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "md5" | "md-5" => Some(Self::Md5),
            "sha1" | "sha-1" => Some(Self::Sha1),
            "sha256" | "sha-256" => Some(Self::Sha256),
            "sha512" | "sha-512" => Some(Self::Sha512),
            "crc32" | "crc-32" => Some(Self::Crc32),
            _ => None,
        }
    }
}

/// Expected digest attached to a download specification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExpectedChecksum {
    pub algorithm: ChecksumAlgorithm,
    pub hex: String,
}

/// Severity of a per-download diagnostic event log entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadLogLevel {
    #[default]
    Info,
    Warning,
    Error,
}

/// Structured diagnostic entry in a download's activity and retry log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadLogEntry {
    pub timestamp_unix: u64,
    #[serde(default)]
    pub level: DownloadLogLevel,
    pub message: String,
}

/// How the engine selects the destination file name inside `target_folder`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", content = "name", rename_all = "snake_case")]
pub enum FilenameChoice {
    /// Derive the file name from `Content-Disposition`, final URL path, and MIME type, deduplicating collisions.
    #[default]
    Choose,
    /// Use the caller-supplied file name (still sanitized unless `overwrite_existing` is set for Save As).
    Explicit(String),
}

/// Snapshot of a single byte range segment inside an active or paused download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentSnapshot {
    pub index: u32,
    pub start: u64,
    /// Inclusive end byte offset, or `None` when streaming an open-ended range or unknown length.
    pub end: Option<u64>,
    pub received: u64,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub worker_id: Option<u32>,
}

/// Optional per-site connection/header/behavior override rules.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteRuleSpec {
    #[serde(default)]
    pub max_connections: Option<u32>,
    #[serde(default)]
    pub user_agent_override: Option<String>,
    #[serde(default)]
    pub extra_headers: Vec<(String, String)>,
    #[serde(default)]
    pub browser_like: bool,
}

/// Optional per-download or site-rule proxy configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxySpec {
    /// Proxy URL (`http://`, `https://`, `socks4://`, `socks4a://`, `socks5://`, `socks5h://`, `pac+http://...`) or `"direct"`.
    pub url: String,
    /// Optional proxy login username (resolved at runtime, never persisted with credentials in plaintext).
    #[serde(default)]
    pub username: Option<String>,
    /// Optional proxy login password (resolved from keychain in memory only for active IPC).
    #[serde(default)]
    pub password: Option<String>,
}

/// Transient site authentication credentials (`HTTP Basic` / `FTP USER+PASS` / Bearer token) passed in memory to
/// `DownloadServer` for a single transfer and never written to `.zdl.json` or `downloads.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadAuthSpec {
    pub username: String,
    pub password: String,
}

/// Global proxy selection mode configured in Settings -> Downloads -> Proxy & DNS.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ProxyMode {
    /// Connect directly without consulting environment or system proxy settings.
    #[default]
    None,
    /// Use OS/session proxy settings (`HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY`/`NO_PROXY` and portal resolver).
    System,
    /// Use the explicit proxy configured in [`ManualProxySpec`].
    Manual,
    /// Fetch and evaluate a Proxy Auto-Configuration (`FindProxyForURL`) script.
    Pac { pac_url: String },
}

/// Wire protocol spoken by a manual proxy server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyProtocol {
    #[default]
    Http,
    Https,
    Socks4,
    Socks4a,
    Socks5,
}

impl ProxyProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks4 => "socks4",
            Self::Socks4a => "socks4a",
            Self::Socks5 => "socks5",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
            Self::Socks4 => "SOCKS4",
            Self::Socks4a => "SOCKS4a",
            Self::Socks5 => "SOCKS5",
        }
    }

    pub fn is_socks(self) -> bool {
        matches!(self, Self::Socks4 | Self::Socks4a | Self::Socks5)
    }

    pub fn from_name(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "http" => Some(Self::Http),
            "https" => Some(Self::Https),
            "socks4" => Some(Self::Socks4),
            "socks4a" => Some(Self::Socks4a),
            "socks5" | "socks5h" | "socks" => Some(Self::Socks5),
            _ => None,
        }
    }
}

/// Manual proxy server configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualProxySpec {
    #[serde(default)]
    pub protocol: ProxyProtocol,
    #[serde(default)]
    pub host: String,
    #[serde(default = "default_proxy_port")]
    pub port: u16,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default = "default_true_bool")]
    pub resolve_dns_through_proxy: bool,
    #[serde(default = "default_true_bool")]
    pub for_http: bool,
    #[serde(default = "default_true_bool")]
    pub for_https: bool,
    #[serde(default)]
    pub no_proxy: Vec<String>,
}

fn default_proxy_port() -> u16 {
    1080
}

fn default_true_bool() -> bool {
    true
}

impl Default for ManualProxySpec {
    fn default() -> Self {
        Self {
            protocol: ProxyProtocol::Socks5,
            host: "127.0.0.1".to_string(),
            port: 1080,
            username: None,
            password: None,
            resolve_dns_through_proxy: true,
            for_http: true,
            for_https: true,
            no_proxy: Vec::new(),
        }
    }
}

/// Encrypted transport choice for built-in DNS presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DnsTransport {
    #[default]
    DoH,
    DoT,
}

/// Built-in encrypted DNS provider presets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "provider", rename_all = "snake_case")]
pub enum DnsProviderPreset {
    Cloudflare,
    Google,
    Quad9,
    AdGuard,
    NextDns {
        #[serde(default)]
        config_id: String,
    },
}

/// Name resolution strategy used by `DownloadServer`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DnsMode {
    #[default]
    System,
    Preset {
        preset: DnsProviderPreset,
        #[serde(default)]
        transport: DnsTransport,
    },
    CustomPlainTcp {
        #[serde(default)]
        servers: Vec<String>,
    },
    DoT {
        #[serde(default)]
        servers: Vec<String>,
        #[serde(default)]
        tls_name: String,
    },
    DoH {
        url: String,
        #[serde(default)]
        bootstrap_ips: Vec<String>,
    },
}

/// DNS configuration applied to outbound connections in `DownloadServer`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsConfigSpec {
    #[serde(default)]
    pub mode: DnsMode,
    /// Whether unreachable custom DNS servers may fall back to the OS resolver (`NXDOMAIN` never falls back).
    #[serde(default)]
    pub fallback_to_system: bool,
}

/// Complete network, proxy, DNS, FTP, and adapter configuration pushed from `BrowserCore` to `DownloadServer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkConfigSpec {
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub manual_proxy: ManualProxySpec,
    #[serde(default = "default_true_bool")]
    pub ftp_passive: bool,
    #[serde(default)]
    pub dns: DnsConfigSpec,
    #[serde(default)]
    pub bound_interface: Option<String>,
    #[serde(default = "default_true_bool")]
    pub kill_switch: bool,
    #[serde(default = "default_eight_u32")]
    pub default_connections: u32,
    #[serde(default = "default_four_u32")]
    pub max_auto_retries: u32,
    #[serde(default = "default_ten_u64")]
    pub stall_timeout_secs: u64,
    #[serde(default)]
    pub ignore_mtime_on_resume: bool,
    /// When a site's bot check refuses the engine, fetch the file once through Ladybird with the page's cookies.
    #[serde(default = "default_true_bool")]
    pub browser_retry: bool,
}

fn default_eight_u32() -> u32 {
    8
}

fn default_four_u32() -> u32 {
    4
}

fn default_ten_u64() -> u64 {
    10
}

impl Default for NetworkConfigSpec {
    fn default() -> Self {
        Self {
            proxy_mode: ProxyMode::None,
            manual_proxy: ManualProxySpec::default(),
            ftp_passive: true,
            dns: DnsConfigSpec::default(),
            bound_interface: None,
            kill_switch: true,
            default_connections: 8,
            max_auto_retries: 4,
            stall_timeout_secs: 10,
            ignore_mtime_on_resume: false,
            browser_retry: true,
        }
    }
}

/// Snapshot of a local OS network interface reported by `DownloadServer`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkAdapterInfo {
    pub name: String,
    #[serde(default)]
    pub ipv4: Vec<String>,
    #[serde(default)]
    pub ipv6: Vec<String>,
    #[serde(default)]
    pub is_up: bool,
    #[serde(default)]
    pub is_loopback: bool,
}

/// Learned per-host `(auto)` connection limit reported by `DownloadServer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LearnedHostCapInfo {
    pub host: String,
    pub limit: u32,
    pub expires_at_unix: u64,
}

/// Diagnostic connectivity test requested from Settings -> Downloads -> Proxy & DNS.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NetworkTestKind {
    Dns {
        config: Box<DnsConfigSpec>,
        #[serde(default)]
        bound_interface: Option<String>,
        #[serde(default)]
        test_host: Option<String>,
    },
    Proxy {
        config: Box<NetworkConfigSpec>,
        #[serde(default)]
        test_url: Option<String>,
    },
}

/// Full specification needed by `zendia-download-server` to probe or transfer a download.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DownloadSpec {
    pub url: String,
    #[serde(default = "default_http_method")]
    pub method: String,
    #[serde(default)]
    pub referrer: Option<String>,
    #[serde(default)]
    pub cookie_header: Option<String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub extra_headers: Vec<(String, String)>,
    pub target_folder: String,
    #[serde(default)]
    pub filename: FilenameChoice,
    #[serde(default)]
    pub overwrite_existing: bool,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    #[serde(default)]
    pub speed_limit_bytes_per_sec: Option<u64>,
    #[serde(default)]
    pub checksum: Option<ExpectedChecksum>,
    #[serde(default)]
    pub kind: DownloadKind,
    #[serde(default)]
    pub is_private: bool,
    #[serde(default = "default_preserve_server_mtime")]
    pub preserve_server_mtime: bool,
    #[serde(default)]
    pub restart_from_scratch: bool,
    #[serde(default)]
    pub site_rules: Option<SiteRuleSpec>,
    #[serde(default)]
    pub proxy: Option<ProxySpec>,
    #[serde(default)]
    pub network_adapter: Option<String>,
    /// The secret of the debrid account this download goes through (given only with the download that needs it).
    #[serde(default)]
    pub debrid_token: Option<String>,
    /// The debrid service of that account (`real-debrid`, `alldebrid`, `premiumize`, `torbox`, `mega-debrid`).
    #[serde(default)]
    pub debrid_service: Option<String>,
    /// The address to record as the file's origin when `url` is not the one the person gave (an unlocked link).
    #[serde(default)]
    pub origin_url: Option<String>,
    #[serde(default)]
    pub auth: Option<DownloadAuthSpec>,
    #[serde(default)]
    pub ftp_passive: Option<bool>,
    #[serde(default)]
    pub ignore_mtime_on_resume: bool,
    #[serde(default)]
    pub browser_like: bool,
    /// Record on the finished file where it came from (Linux `user.xdg.origin.url` and `user.xdg.referrer.url`).
    #[serde(default)]
    pub mark_origin: bool,
}

fn default_http_method() -> String {
    "GET".to_string()
}

fn default_max_connections() -> u32 {
    1
}

fn default_preserve_server_mtime() -> bool {
    true
}

impl DownloadSpec {
    /// Builds a standard HTTP GET download specification into `target_folder`.
    pub fn new(url: impl Into<String>, target_folder: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            method: default_http_method(),
            referrer: None,
            cookie_header: None,
            user_agent: None,
            extra_headers: Vec::new(),
            target_folder: target_folder.into(),
            filename: FilenameChoice::Choose,
            overwrite_existing: false,
            max_connections: 1,
            speed_limit_bytes_per_sec: None,
            checksum: None,
            kind: DownloadKind::Http,
            is_private: false,
            preserve_server_mtime: true,
            restart_from_scratch: false,
            site_rules: None,
            proxy: None,
            network_adapter: None,
            debrid_token: None,
            debrid_service: None,
            origin_url: None,
            auth: None,
            ftp_passive: None,
            ignore_mtime_on_resume: false,
            browser_like: false,
            mark_origin: false,
        }
    }

    pub fn with_max_connections(mut self, max_connections: u32) -> Self {
        self.max_connections = max_connections.max(1);
        self
    }
}

/// Actionable error category reported by the download engine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "detail", rename_all = "snake_case")]
pub enum DownloadErrorKind {
    Network,
    ConnectionFailed,
    Dns,
    Tls,
    TlsUntrustedIssuer,
    TlsExpired,
    TlsNameMismatch,
    TlsNoSystemRoots,
    AdapterDisconnected,
    ProxyError,
    AuthRequired,
    Timeout,
    Refused,
    ConnectionRefused,
    ServerError,
    HttpStatus { code: u16 },
    NotFound,
    Forbidden,
    ExpiredLink,
    LinkExpired,
    HtmlErrorPage,
    BotCheck,
    FileChanged,
    RangeRejected,
    DiskFull,
    FileTooLargeForFs,
    FilesystemLimit,
    PermissionDenied,
    Damaged,
    ChecksumMismatch,
    Cancelled,
    Protocol,
    Other,
}

impl DownloadErrorKind {
    /// Human-readable short summary of the error category.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Network | Self::ConnectionFailed => "Connection interrupted",
            Self::Dns => "Server address not found",
            Self::Tls => "Certificate or TLS error",
            Self::TlsUntrustedIssuer => "Certificate issuer is not trusted",
            Self::TlsExpired => "Server certificate has expired",
            Self::TlsNameMismatch => "Certificate does not match server name",
            Self::TlsNoSystemRoots => "No root CA certificates found on system",
            Self::AdapterDisconnected => "Bound network adapter is disconnected",
            Self::ProxyError => "Proxy connection failed",
            Self::AuthRequired => "Authentication required",
            Self::Timeout => "Connection timed out",
            Self::Refused | Self::ConnectionRefused => "Connection refused by server",
            Self::ServerError | Self::HttpStatus { .. } => "Server error",
            Self::NotFound => "File not found (404)",
            Self::Forbidden => "Access denied (403)",
            Self::ExpiredLink | Self::LinkExpired => "Download link expired",
            Self::HtmlErrorPage => "Server sent a web page instead of the file",
            Self::BotCheck => "Site requires browser verification",
            Self::FileChanged => "File changed on server",
            Self::RangeRejected => "Server rejected byte range",
            Self::DiskFull => "Not enough disk space",
            Self::FileTooLargeForFs | Self::FilesystemLimit => "File exceeds filesystem size limit",
            Self::PermissionDenied => "Permission denied writing file",
            Self::Damaged | Self::ChecksumMismatch => "Damaged (checksum mismatch)",
            Self::Cancelled => "Canceled",
            Self::Protocol => "Protocol error",
            Self::Other => "Download error",
        }
    }
}

/// Lifecycle state transitions reported by `zendia-download-server`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DownloadLifecycleState {
    Queued,
    Probing,
    InProgress,
    Paused,
    Verifying,
    WaitingToRetry { retry_at_unix: u64, attempt: u32 },
    Completed,
    Cancelled,
    Failed,
    Damaged { reason: String },
}

/// Commands sent from the UI process (`DownloadAdapter`) to `zendia-download-server`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CoreToServer {
    Start {
        id: u64,
        spec: Box<DownloadSpec>,
    },
    Pause {
        id: u64,
    },
    Resume {
        id: u64,
        #[serde(default)]
        spec: Option<Box<DownloadSpec>>,
    },
    Cancel {
        id: u64,
    },
    Remove {
        id: u64,
        #[serde(default)]
        delete_file: bool,
    },
    StopKeep {
        id: u64,
    },
    Verify {
        id: u64,
        algorithm: ChecksumAlgorithm,
        #[serde(default)]
        expected: Option<String>,
    },
    SetLimits {
        global_bytes_per_sec: Option<u64>,
        #[serde(default)]
        per_download: Vec<(u64, Option<u64>)>,
    },
    UpdateOptions {
        id: u64,
        #[serde(default)]
        max_connections: Option<u32>,
        #[serde(default)]
        speed_limit: Option<Option<u64>>,
        #[serde(default)]
        headers: Option<Vec<(String, String)>>,
    },
    Probe {
        request_id: u64,
        spec: Box<DownloadSpec>,
    },
    SetNetworkConfig {
        config: Box<NetworkConfigSpec>,
    },
    RefreshNetworkAdapters,
    TestNetwork {
        request_id: u64,
        kind: NetworkTestKind,
    },
    ClearLearnedHostLimit {
        #[serde(default)]
        host: Option<String>,
    },
    /// Tests a finished archive; the answer is `ArchiveTested`.
    TestArchive {
        id: u64,
        job: Box<archive::ArchiveJob>,
    },
    /// Extracts a finished archive; progress comes as `ExtractProgress`, then `Extracted` or `ArchiveFailed`.
    ExtractArchive {
        id: u64,
        job: Box<archive::ArchiveJob>,
    },
    /// Stops a test or extraction of download `id`.
    CancelArchive {
        id: u64,
    },
    /// Downloads again only the byte ranges of a finished file that a test found damaged, then tests it again.
    RepairRanges {
        id: u64,
        spec: Box<DownloadSpec>,
        path: String,
        ranges: Vec<(u64, u64)>,
        /// The ETag or Last-Modified the file was downloaded with; a server answering for a changed file is refused.
        #[serde(default)]
        validator: Option<String>,
    },
    /// Expands an address into the files it stands for (a folder, a site set); the answer is `Expanded` or
    /// `ExpandFailed`.
    Expand {
        request_id: u64,
        spec: Box<DownloadSpec>,
        #[serde(default)]
        limits: grabber::ExpandLimits,
    },
    /// Looks a link up (name, size, online); the answer is `LookedUp` or `LookUpFailed`.
    LookUp {
        request_id: u64,
        spec: Box<DownloadSpec>,
    },
    /// Lists the entries of a ZIP on a server; the answer is `RemoteZipListed` or `ExpandFailed`.
    ListRemoteZip {
        request_id: u64,
        spec: Box<DownloadSpec>,
    },
    /// Downloads and extracts some entries of a ZIP on a server; progress as for `ExtractArchive`.
    FetchRemoteZip {
        id: u64,
        spec: Box<DownloadSpec>,
        indexes: Vec<usize>,
        dest: String,
        #[serde(default)]
        passwords: Vec<String>,
    },
    /// Turns the Click'n'Load listener on 127.0.0.1:9666 on or off.
    SetClickNLoad {
        enabled: bool,
    },
    /// Reports the helper programs (`Helpers`), with the person's own copies (`own`: name and path).
    HelpersStatus {
        #[serde(default)]
        own: Vec<(String, String)>,
    },
    /// Installs a helper: the pinned version, or for yt-dlp a newer signed release.
    InstallHelper {
        name: String,
        #[serde(default)]
        version: Option<String>,
    },
    RollBackHelper {
        name: String,
    },
    /// Asks yt-dlp's releases for a newer version (`HelperUpdate`).
    CheckHelperUpdates,
    /// Resolves a video or playlist address with yt-dlp.
    ResolveVideo {
        request_id: u64,
        url: String,
        #[serde(default)]
        cookies: Vec<video::job::CookieSpec>,
        #[serde(default)]
        options: Box<video::options::VideoOptions>,
        #[serde(default)]
        flat: bool,
    },
    /// Downloads a video; progress and the end come as for any download (`Progress`, `Finished`, `Failed`).
    StartVideo {
        id: u64,
        job: Box<video::job::VideoJob>,
    },
    /// Checks a debrid account (its state and the hosts it unlocks): answered with `DebridChecked`.
    DebridCheck {
        request_id: u64,
        service: String,
        secret: String,
    },
    /// Starts a sign-in by a code typed on the service's page: `DebridDeviceCode`, then `DebridSigned` or
    /// `DebridSignInFailed` (the server asks the service until the person has typed it, or the code expires).
    DebridDeviceStart {
        request_id: u64,
        service: String,
    },
    DebridDeviceCancel {
        request_id: u64,
    },
    /// Signs in with a user name and password (Mega-Debrid): `DebridSigned` or `DebridSignInFailed`.
    DebridPasswordSignIn {
        request_id: u64,
        service: String,
        login: String,
        password: String,
    },
    /// Sends a torrent to a debrid account, then downloads its files when the service has them.
    StartDebridTorrent {
        id: u64,
        job: Box<debrid::DebridTorrentJob>,
    },
    /// Asks gallery-dl, offline, whether one of its extractors reads `url`: answered with `GalleryChecked`.
    CheckGallery {
        request_id: u64,
        url: String,
    },
    /// Downloads a gallery's pictures into a folder of its own; a later run fetches only the new ones.
    StartGallery {
        id: u64,
        job: Box<video::job::GalleryJob>,
    },
    Shutdown,
}

/// Asynchronous events streamed from `zendia-download-server` to the UI process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerToCore {
    Probed {
        #[serde(default)]
        id: Option<u64>,
        #[serde(default)]
        request_id: Option<u64>,
        final_url: String,
        filename: String,
        total_bytes: Option<u64>,
        accepts_ranges: bool,
        etag: Option<String>,
        last_modified: Option<String>,
        mime_type: Option<String>,
        server_ip: Option<String>,
        #[serde(default)]
        is_endless: bool,
        #[serde(default)]
        host_connection_limit: Option<u32>,
    },
    /// A probe for the add dialog failed.
    ProbeFailed {
        request_id: u64,
        kind: DownloadErrorKind,
        message: String,
    },
    Progress {
        id: u64,
        bytes_received: u64,
        total_bytes: Option<u64>,
        speed_bytes_per_sec: Option<u64>,
        #[serde(default)]
        average_speed_bytes_per_sec: Option<u64>,
        eta_secs: Option<u64>,
        active_connections: u32,
        #[serde(default)]
        segments: Vec<SegmentSnapshot>,
        #[serde(default)]
        is_endless: bool,
        #[serde(default)]
        host_connection_limit: Option<u32>,
    },
    StateChanged {
        id: u64,
        state: DownloadLifecycleState,
    },
    Log {
        id: u64,
        entry: DownloadLogEntry,
    },
    Finished {
        id: u64,
        target_path: String,
        filename: String,
        total_bytes: u64,
        #[serde(default)]
        digest: Option<(ChecksumAlgorithm, String)>,
    },
    Failed {
        id: u64,
        kind: DownloadErrorKind,
        message: String,
        retryable: bool,
        #[serde(default)]
        retry_at_unix: Option<u64>,
    },
    NetworkStatus {
        #[serde(default)]
        adapters: Vec<NetworkAdapterInfo>,
        #[serde(default)]
        bound_interface: Option<String>,
        #[serde(default = "default_true_bool")]
        bound_interface_up: bool,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        learned_hosts: Vec<LearnedHostCapInfo>,
    },
    NetworkTestResult {
        request_id: u64,
        #[serde(default)]
        is_dns: bool,
        ok: bool,
        #[serde(default)]
        latency_ms: Option<u64>,
        detail: String,
    },
    ArchiveTested {
        id: u64,
        /// Damaged entries with their byte ranges; empty when the archive is good.
        damaged: Vec<archive::DamagedRange>,
        /// The password that opened it, when one was needed.
        #[serde(default)]
        password: Option<String>,
    },
    ExtractProgress {
        id: u64,
        done_bytes: u64,
        total_bytes: Option<u64>,
        current: String,
    },
    Extracted {
        id: u64,
        result: Box<archive::ExtractResult>,
    },
    /// A test or extraction could not be done (`kind` is one of [`archive::FAILURE_KINDS`]).
    ArchiveFailed {
        id: u64,
        kind: String,
        message: String,
    },
    /// Ranges were fetched again; a fresh `ArchiveTested` follows.
    Repaired {
        id: u64,
        bytes: u64,
    },
    RepairFailed {
        id: u64,
        message: String,
    },
    Expanded {
        request_id: u64,
        title: String,
        files: Vec<grabber::GrabbedFile>,
        #[serde(default)]
        truncated: Option<String>,
    },
    ExpandFailed {
        request_id: u64,
        kind: DownloadErrorKind,
        message: String,
    },
    LookedUp {
        request_id: u64,
        filename: String,
        total_bytes: Option<u64>,
        final_url: String,
    },
    LookUpFailed {
        request_id: u64,
        kind: DownloadErrorKind,
        message: String,
    },
    RemoteZipListed {
        request_id: u64,
        entries: Vec<grabber::ZipListing>,
        total_bytes: u64,
    },
    /// A page sent a package to Click'n'Load; the person is asked before anything is added.
    ClickNLoadOffer {
        package: Box<grabber::ClickNLoadPackage>,
    },
    /// The Click'n'Load listener started or stopped (`error` when it could not listen).
    ClickNLoadStatus {
        listening: bool,
        #[serde(default)]
        error: Option<String>,
    },
    Helpers {
        helpers: Vec<video::job::HelperState>,
    },
    HelperProgress {
        name: String,
        done: u64,
        total: Option<u64>,
    },
    HelperInstalled {
        name: String,
        version: String,
    },
    HelperFailed {
        name: String,
        message: String,
    },
    HelperUpdate {
        name: String,
        latest: String,
    },
    VideoResolved {
        request_id: u64,
        info: Box<video::info::VideoInfo>,
    },
    VideoResolveFailed {
        request_id: u64,
        message: String,
    },
    /// How a video download is fetched (by Zendia's engine, or by yt-dlp and why), for the details popover.
    VideoRoute {
        id: u64,
        route: String,
    },
    DebridChecked {
        request_id: u64,
        info: Option<debrid::DebridAccountInfo>,
        hosts: Vec<String>,
        error: Option<String>,
    },
    DebridDeviceCode {
        request_id: u64,
        user_code: String,
        verification_url: String,
        expires_in_secs: u64,
    },
    /// The secret to keep (it goes to the keychain).
    DebridSigned {
        request_id: u64,
        secret: String,
    },
    DebridSignInFailed {
        request_id: u64,
        message: String,
    },
    /// A torrent's id at the service, kept with the row so a restart does not send it again.
    DebridRemoteId {
        id: u64,
        remote_id: String,
    },
    /// gallery-dl's answer to `CheckGallery`: the extractor that reads the address, or why none does.
    GalleryChecked {
        request_id: u64,
        extractor: Option<String>,
        message: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_algorithm_parsing_and_labels() {
        assert_eq!(ChecksumAlgorithm::from_name("md5"), Some(ChecksumAlgorithm::Md5));
        assert_eq!(ChecksumAlgorithm::from_name("SHA-1"), Some(ChecksumAlgorithm::Sha1));
        assert_eq!(ChecksumAlgorithm::from_name("sha256"), Some(ChecksumAlgorithm::Sha256));
        assert_eq!(ChecksumAlgorithm::from_name("SHA-512"), Some(ChecksumAlgorithm::Sha512));
        assert_eq!(ChecksumAlgorithm::from_name("crc-32"), Some(ChecksumAlgorithm::Crc32));
        assert_eq!(ChecksumAlgorithm::from_name("blake3"), None);
    }

    #[test]
    fn core_to_server_messages_round_trip_through_json() {
        let mut spec =
            DownloadSpec::new("https://example.org/archive.tar.gz", "/tmp/downloads").with_max_connections(8);
        spec.referrer = Some("https://example.org/releases".to_string());
        spec.cookie_header = Some("sid=abc123".to_string());
        spec.user_agent = Some("Zendia/0.1".to_string());
        spec.extra_headers = vec![("Accept".to_string(), "*/*".to_string())];
        spec.restart_from_scratch = true;
        spec.checksum = Some(ExpectedChecksum {
            algorithm: ChecksumAlgorithm::Sha256,
            hex: "deadbeef".to_string(),
        });

        let messages = vec![
            CoreToServer::Start {
                id: 7,
                spec: Box::new(spec.clone()),
            },
            CoreToServer::Pause { id: 7 },
            CoreToServer::Resume {
                id: 7,
                spec: Some(Box::new(spec.clone())),
            },
            CoreToServer::Cancel { id: 7 },
            CoreToServer::Remove {
                id: 7,
                delete_file: true,
            },
            CoreToServer::StopKeep { id: 7 },
            CoreToServer::Verify {
                id: 7,
                algorithm: ChecksumAlgorithm::Sha256,
                expected: Some("deadbeef".to_string()),
            },
            CoreToServer::SetLimits {
                global_bytes_per_sec: Some(5_000_000),
                per_download: vec![(7, Some(1_000_000))],
            },
            CoreToServer::UpdateOptions {
                id: 7,
                max_connections: Some(8),
                speed_limit: Some(Some(2_000_000)),
                headers: Some(vec![("X-Test".to_string(), "1".to_string())]),
            },
            CoreToServer::Probe {
                request_id: 99,
                spec: Box::new(spec),
            },
            CoreToServer::SetNetworkConfig {
                config: Box::new(NetworkConfigSpec {
                    proxy_mode: ProxyMode::Pac {
                        pac_url: "http://127.0.0.1:8080/proxy.pac".to_string(),
                    },
                    dns: DnsConfigSpec {
                        mode: DnsMode::Preset {
                            preset: DnsProviderPreset::Cloudflare,
                            transport: DnsTransport::DoH,
                        },
                        fallback_to_system: false,
                    },
                    bound_interface: Some("wg0".to_string()),
                    kill_switch: true,
                    ..NetworkConfigSpec::default()
                }),
            },
            CoreToServer::RefreshNetworkAdapters,
            CoreToServer::TestNetwork {
                request_id: 101,
                kind: NetworkTestKind::Dns {
                    config: Box::new(DnsConfigSpec::default()),
                    bound_interface: None,
                    test_host: Some("github.com".to_string()),
                },
            },
            CoreToServer::ClearLearnedHostLimit {
                host: Some("cdn.example.org".to_string()),
            },
            CoreToServer::Shutdown,
        ];

        for msg in messages {
            let encoded = serde_json::to_string(&msg).expect("serialize CoreToServer");
            let decoded: CoreToServer = serde_json::from_str(&encoded).expect("deserialize CoreToServer");
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn server_to_core_events_round_trip_through_json() {
        let events = vec![
            ServerToCore::Probed {
                id: Some(7),
                request_id: None,
                final_url: "https://cdn.example.org/archive.tar.gz".to_string(),
                filename: "archive.tar.gz".to_string(),
                total_bytes: Some(104_857_600),
                accepts_ranges: true,
                etag: Some("\"v1\"".to_string()),
                last_modified: Some("Wed, 01 Dec 2026 12:00:00 GMT".to_string()),
                mime_type: Some("application/gzip".to_string()),
                server_ip: Some("93.184.216.34".to_string()),
                is_endless: false,
                host_connection_limit: Some(4),
            },
            ServerToCore::Progress {
                id: 7,
                bytes_received: 52_428_800,
                total_bytes: Some(104_857_600),
                speed_bytes_per_sec: Some(10_485_760),
                average_speed_bytes_per_sec: Some(9_500_000),
                eta_secs: Some(5),
                active_connections: 4,
                segments: vec![SegmentSnapshot {
                    index: 0,
                    start: 0,
                    end: Some(104_857_599),
                    received: 52_428_800,
                    active: true,
                    worker_id: Some(0),
                }],
                is_endless: false,
                host_connection_limit: None,
            },
            ServerToCore::Log {
                id: 7,
                entry: DownloadLogEntry {
                    timestamp_unix: 1_800_000_005,
                    level: DownloadLogLevel::Warning,
                    message: "Host limited concurrent connections to 2".to_string(),
                },
            },
            ServerToCore::StateChanged {
                id: 7,
                state: DownloadLifecycleState::WaitingToRetry {
                    retry_at_unix: 1_800_000_010,
                    attempt: 2,
                },
            },
            ServerToCore::Finished {
                id: 7,
                target_path: "/tmp/downloads/archive.tar.gz".to_string(),
                filename: "archive.tar.gz".to_string(),
                total_bytes: 104_857_600,
                digest: Some((ChecksumAlgorithm::Sha256, "abcd".to_string())),
            },
            ServerToCore::Failed {
                id: 7,
                kind: DownloadErrorKind::FileChanged,
                message: "Remote file validator changed during resume".to_string(),
                retryable: false,
                retry_at_unix: None,
            },
            ServerToCore::NetworkStatus {
                adapters: vec![NetworkAdapterInfo {
                    name: "wg0".to_string(),
                    ipv4: vec!["10.8.0.2".to_string()],
                    ipv6: Vec::new(),
                    is_up: true,
                    is_loopback: false,
                }],
                bound_interface: Some("wg0".to_string()),
                bound_interface_up: true,
                reason: None,
                learned_hosts: vec![LearnedHostCapInfo {
                    host: "cdn.example.org".to_string(),
                    limit: 2,
                    expires_at_unix: 1_800_003_600,
                }],
            },
            ServerToCore::NetworkTestResult {
                request_id: 101,
                is_dns: true,
                ok: true,
                latency_ms: Some(18),
                detail: "Resolved github.com -> 140.82.121.3 in 18 ms".to_string(),
            },
        ];

        for ev in events {
            let encoded = serde_json::to_string(&ev).expect("serialize ServerToCore");
            let decoded: ServerToCore = serde_json::from_str(&encoded).expect("deserialize ServerToCore");
            assert_eq!(decoded, ev);
        }
    }
}
