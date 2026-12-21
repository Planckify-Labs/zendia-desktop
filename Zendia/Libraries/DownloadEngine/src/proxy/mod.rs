// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Outbound proxy resolution (`None`, `System`, `Manual`, `PAC`, per-download/site-rule overrides) and wire protocol
//! handshakes (`HTTP CONNECT`, forward `HTTP`, `HTTPS CONNECT`, `SOCKS4`, `SOCKS4a`, and `SOCKS5` with RFC 1929 auth).

pub mod pac;

use crate::connect::{AsyncStream, ConnectedStream, ForwardHttpProxy, TlsMode};
use crate::dns::{DeadAddressCache, DnsResolver, happy_eyeballs_connect};
use crate::error::EngineError;
use crate::net::AdapterMonitor;
use crate::tls::TlsBundle;
use base64::Engine as _;
use pac::{PacCache, ProxyCandidate, evaluate_pac_script};
use percent_encoding::percent_decode_str;
use std::io::IoSlice;
use std::net::{IpAddr, Ipv4Addr};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use url::Url;
use zendia_download_protocol::{DownloadErrorKind, ManualProxySpec, ProxyMode, ProxyProtocol, ProxySpec};

/// Target protocol context used when selecting whether an HTTP or SOCKS proxy carries a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetScheme {
    Http,
    Https,
    Ftp,
}

/// Stream wrapper preserving any buffered bytes read past an HTTP `CONNECT` `\r\n\r\n` response header.
pub struct PrefixedStream<S> {
    prefix: Vec<u8>,
    pos: usize,
    inner: S,
}

impl<S> PrefixedStream<S> {
    pub fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self { prefix, pos: 0, inner }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.pos < self.prefix.len() {
            let avail = (self.prefix.len() - self.pos).min(buf.remaining());
            buf.put_slice(&self.prefix[self.pos..self.pos + avail]);
            self.pos += avail;
            if self.pos >= self.prefix.len() {
                self.prefix.clear();
                self.pos = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }
}

/// Shared proxy router holding global proxy settings and a PAC script cache.
#[derive(Clone)]
pub struct ProxyRouter {
    mode: Arc<Mutex<ProxyMode>>,
    manual: Arc<Mutex<ManualProxySpec>>,
    pac_cache: Arc<PacCache>,
}

impl Default for ProxyRouter {
    fn default() -> Self {
        Self::new(ProxyMode::None, ManualProxySpec::default())
    }
}

impl ProxyRouter {
    pub fn new(mode: ProxyMode, manual: ManualProxySpec) -> Self {
        Self {
            mode: Arc::new(Mutex::new(mode)),
            manual: Arc::new(Mutex::new(manual)),
            pac_cache: Arc::new(PacCache::default()),
        }
    }

    pub fn set_config(&self, mode: ProxyMode, manual: ManualProxySpec) {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner()) = mode;
        *self.manual.lock().unwrap_or_else(|e| e.into_inner()) = manual;
    }

    /// Returns whether the effective proxy for `scheme` + `host` is a SOCKS proxy (which forces FTP passive mode).
    pub fn uses_socks_for(&self, override_proxy: Option<&ProxySpec>, scheme: TargetScheme, host: &str) -> bool {
        if let Some(spec) = override_proxy {
            return parse_proxy_spec(spec)
                .into_iter()
                .any(|c| matches!(c, ProxyCandidate::Proxy { protocol, .. } if protocol.is_socks()));
        }
        let mode = self.mode.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match mode {
            ProxyMode::None => false,
            ProxyMode::Manual => {
                let man = self.manual.lock().unwrap_or_else(|e| e.into_inner()).clone();
                man.protocol.is_socks() && !matches_no_proxy(host, &man.no_proxy)
            }
            ProxyMode::System => resolve_env_proxy(scheme, host)
                .into_iter()
                .any(|c| matches!(c, ProxyCandidate::Proxy { protocol, .. } if protocol.is_socks())),
            ProxyMode::Pac { .. } => false,
        }
    }

    /// Resolves the ordered failover list of [`ProxyCandidate`]s for `(scheme, host, port)`.
    #[allow(clippy::too_many_arguments)]
    pub async fn candidates_for(
        &self,
        override_proxy: Option<&ProxySpec>,
        scheme: TargetScheme,
        host: &str,
        port: u16,
        dns: &DnsResolver,
        dead_cache: &DeadAddressCache,
        adapter_monitor: &AdapterMonitor,
        tls_bundle: &TlsBundle,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<Vec<ProxyCandidate>, EngineError> {
        let target_url = synthesize_url(scheme, host, port);

        if let Some(spec) = override_proxy {
            let trimmed = spec.url.trim();
            if let Some(pac_url) = trimmed.strip_prefix("pac+").or_else(|| trimmed.strip_prefix("pac:")) {
                return self
                    .resolve_pac_candidates(
                        pac_url,
                        &target_url,
                        scheme,
                        host,
                        dns,
                        dead_cache,
                        adapter_monitor,
                        tls_bundle,
                        override_interface,
                        timeout,
                    )
                    .await;
            }
            let parsed = parse_proxy_spec(spec);
            return Ok(filter_candidates_for_scheme(parsed, scheme));
        }

        let mode = self.mode.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match mode {
            ProxyMode::None => Ok(vec![ProxyCandidate::Direct]),
            ProxyMode::Manual => {
                let man = self.manual.lock().unwrap_or_else(|e| e.into_inner()).clone();
                if man.host.trim().is_empty() || matches_no_proxy(host, &man.no_proxy) {
                    return Ok(vec![ProxyCandidate::Direct]);
                }
                if !man.protocol.is_socks() {
                    match scheme {
                        TargetScheme::Ftp => return Ok(vec![ProxyCandidate::Direct]),
                        TargetScheme::Http if !man.for_http => return Ok(vec![ProxyCandidate::Direct]),
                        TargetScheme::Https if !man.for_https => return Ok(vec![ProxyCandidate::Direct]),
                        _ => {}
                    }
                }
                Ok(vec![ProxyCandidate::Proxy {
                    protocol: man.protocol,
                    host: man.host.trim().to_string(),
                    port: man.port,
                    username: man.username.filter(|s| !s.is_empty()),
                    password: man.password.filter(|s| !s.is_empty()),
                    resolve_dns_through_proxy: man.resolve_dns_through_proxy,
                }])
            }
            ProxyMode::System => {
                let sys = resolve_system_proxy(&target_url, scheme, host).await;
                Ok(filter_candidates_for_scheme(sys, scheme))
            }
            ProxyMode::Pac { pac_url } => {
                self.resolve_pac_candidates(
                    &pac_url,
                    &target_url,
                    scheme,
                    host,
                    dns,
                    dead_cache,
                    adapter_monitor,
                    tls_bundle,
                    override_interface,
                    timeout,
                )
                .await
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_pac_candidates(
        &self,
        pac_url: &str,
        target_url: &str,
        scheme: TargetScheme,
        host: &str,
        dns: &DnsResolver,
        dead_cache: &DeadAddressCache,
        adapter_monitor: &AdapterMonitor,
        tls_bundle: &TlsBundle,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<Vec<ProxyCandidate>, EngineError> {
        let pac_trimmed = pac_url.trim();
        let script = if let Some(cached) = self.pac_cache.get_fresh(pac_trimmed) {
            cached
        } else {
            match fetch_pac_script(
                pac_trimmed,
                dns,
                dead_cache,
                adapter_monitor,
                tls_bundle,
                override_interface,
                timeout,
            )
            .await
            {
                Ok(text) => {
                    self.pac_cache.insert(pac_trimmed.to_string(), text.clone());
                    text
                }
                Err(_) => {
                    // Per spec: if a PAC script cannot be fetched yet, fall back to system proxy settings.
                    let sys = resolve_system_proxy(target_url, scheme, host).await;
                    return Ok(filter_candidates_for_scheme(sys, scheme));
                }
            }
        };

        let evaluated = evaluate_pac_script(&script, target_url, host)?;
        Ok(filter_candidates_for_scheme(evaluated, scheme))
    }
}

fn filter_candidates_for_scheme(candidates: Vec<ProxyCandidate>, scheme: TargetScheme) -> Vec<ProxyCandidate> {
    if scheme != TargetScheme::Ftp {
        return if candidates.is_empty() {
            vec![ProxyCandidate::Direct]
        } else {
            candidates
        };
    }
    // FTP never uses HTTP/HTTPS proxies; SOCKS proxies and DIRECT are retained, falling back to DIRECT if only HTTP was listed.
    let mut kept: Vec<ProxyCandidate> = candidates
        .into_iter()
        .filter(|c| match c {
            ProxyCandidate::Direct => true,
            ProxyCandidate::Proxy { protocol, .. } => protocol.is_socks(),
        })
        .collect();
    if kept.is_empty() {
        kept.push(ProxyCandidate::Direct);
    }
    kept
}

fn synthesize_url(scheme: TargetScheme, host: &str, port: u16) -> String {
    let bracketed = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    let (sch, def_port) = match scheme {
        TargetScheme::Http => ("http", 80),
        TargetScheme::Https => ("https", 443),
        TargetScheme::Ftp => ("ftp", 21),
    };
    if port == def_port {
        format!("{sch}://{bracketed}/")
    } else {
        format!("{sch}://{bracketed}:{port}/")
    }
}

/// Parses a `ProxySpec` (`"direct"`, `"socks5h://user:pass@host:1080"`, `"http://host:8080"`, `"host:8080"`, etc.).
pub fn parse_proxy_spec(spec: &ProxySpec) -> Vec<ProxyCandidate> {
    let raw = spec.url.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("direct") || raw.eq_ignore_ascii_case("none") {
        return vec![ProxyCandidate::Direct];
    }
    if let Some(cand) = parse_single_proxy_url(raw, spec.username.as_deref(), spec.password.as_deref()) {
        vec![cand]
    } else {
        vec![ProxyCandidate::Direct]
    }
}

pub fn parse_single_proxy_url(
    raw: &str,
    explicit_user: Option<&str>,
    explicit_pass: Option<&str>,
) -> Option<ProxyCandidate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("direct") || trimmed.eq_ignore_ascii_case("direct://") {
        return Some(ProxyCandidate::Direct);
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = Url::parse(&with_scheme).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    let (protocol, resolve_dns_through_proxy, def_port) = match scheme.as_str() {
        "http" => (ProxyProtocol::Http, true, 8080),
        "https" => (ProxyProtocol::Https, true, 443),
        "socks5" => (ProxyProtocol::Socks5, false, 1080),
        "socks5h" | "socks" => (ProxyProtocol::Socks5, true, 1080),
        "socks4" => (ProxyProtocol::Socks4, false, 1080),
        "socks4a" => (ProxyProtocol::Socks4a, true, 1080),
        "direct" => return Some(ProxyCandidate::Direct),
        _ => return None,
    };
    let host = parsed
        .host_str()?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let port = parsed.port().unwrap_or(def_port);

    let url_user =
        (!parsed.username().is_empty()).then(|| percent_decode_str(parsed.username()).decode_utf8_lossy().into_owned());
    let url_pass = parsed
        .password()
        .map(|p| percent_decode_str(p).decode_utf8_lossy().into_owned());

    let username = explicit_user
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(url_user);
    let password = explicit_pass
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(url_pass);

    Some(ProxyCandidate::Proxy {
        protocol,
        host,
        port,
        username,
        password,
        resolve_dns_through_proxy,
    })
}

fn matches_no_proxy(host: &str, entries: &[String]) -> bool {
    let clean_host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    if clean_host.is_empty() {
        return false;
    }
    for raw in entries {
        for part in raw.split([',', ' ']) {
            let pat = part.trim().to_ascii_lowercase();
            if pat.is_empty() {
                continue;
            }
            if pat == "*" {
                return true;
            }
            let pat_no_port = pat.split(':').next().unwrap_or(&pat);
            let dom = pat_no_port.trim_start_matches('.');
            if clean_host == dom || clean_host.ends_with(&format!(".{dom}")) {
                return true;
            }
        }
    }
    false
}

fn resolve_env_proxy(scheme: TargetScheme, host: &str) -> Vec<ProxyCandidate> {
    let no_proxy_val = std::env::var("NO_PROXY")
        .ok()
        .or_else(|| std::env::var("no_proxy").ok())
        .unwrap_or_default();
    if !no_proxy_val.is_empty() && matches_no_proxy(host, &[no_proxy_val]) {
        return vec![ProxyCandidate::Direct];
    }

    let lookup_var = |upper: &str, lower: &str| {
        std::env::var(upper)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var(lower).ok().filter(|s| !s.trim().is_empty()))
    };

    let raw = match scheme {
        TargetScheme::Https => {
            lookup_var("HTTPS_PROXY", "https_proxy").or_else(|| lookup_var("ALL_PROXY", "all_proxy"))
        }
        TargetScheme::Http => lookup_var("HTTP_PROXY", "http_proxy").or_else(|| lookup_var("ALL_PROXY", "all_proxy")),
        TargetScheme::Ftp => lookup_var("ALL_PROXY", "all_proxy"),
    };

    if let Some(url_str) = raw
        && let Some(cand) = parse_single_proxy_url(&url_str, None, None)
    {
        return vec![cand];
    }
    vec![ProxyCandidate::Direct]
}

async fn resolve_system_proxy(target_url: &str, scheme: TargetScheme, host: &str) -> Vec<ProxyCandidate> {
    let env_cands = resolve_env_proxy(scheme, host);
    if env_cands.iter().any(|c| !matches!(c, ProxyCandidate::Direct)) {
        return env_cands;
    }

    #[cfg(target_os = "linux")]
    if let Some(portal_cands) = lookup_freedesktop_portal_proxy(target_url).await {
        return portal_cands;
    }

    #[cfg(target_os = "windows")]
    if let Some(win_cands) = lookup_windows_system_proxy(target_url, scheme, host) {
        return win_cands;
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let _ = target_url;

    vec![ProxyCandidate::Direct]
}

#[cfg(target_os = "windows")]
fn lookup_windows_system_proxy(target_url: &str, scheme: TargetScheme, host: &str) -> Option<Vec<ProxyCandidate>> {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_NO_PROXY, WINHTTP_AUTOPROXY_AUTO_DETECT, WINHTTP_AUTOPROXY_CONFIG_URL,
        WINHTTP_AUTOPROXY_OPTIONS, WINHTTP_AUTO_DETECT_TYPE_DHCP, WINHTTP_AUTO_DETECT_TYPE_DNS_A,
        WINHTTP_CURRENT_USER_IE_PROXY_CONFIG, WINHTTP_PROXY_INFO, WinHttpCloseHandle,
        WinHttpGetIEProxyConfigForCurrentUser, WinHttpGetProxyForUrl, WinHttpOpen,
    };

    unsafe fn pwstr_to_string(ptr: *mut u16) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while unsafe { *ptr.add(len) } != 0 {
            len += 1;
        }
        let s = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) });
        (!s.trim().is_empty()).then_some(s)
    }

    fn parse_winhttp_proxy_list(raw: &str, scheme: TargetScheme) -> Vec<ProxyCandidate> {
        let wanted = match scheme {
            TargetScheme::Https => "https",
            TargetScheme::Http => "http",
            TargetScheme::Ftp => "ftp",
        };
        let mut typed: Option<String> = None;
        let mut generic: Option<String> = None;
        let mut socks: Option<String> = None;

        for token in raw.split([';', ' ']).map(str::trim).filter(|s| !s.is_empty()) {
            if let Some((proto, addr)) = token.split_once('=') {
                let p = proto.trim().to_ascii_lowercase();
                if p == wanted {
                    typed = Some(format!("http://{}", addr.trim()));
                } else if p == "socks" {
                    socks = Some(format!("socks5://{}", addr.trim()));
                }
            } else if generic.is_none() {
                if token.contains("://") {
                    generic = Some(token.to_string());
                } else {
                    generic = Some(format!("http://{token}"));
                }
            }
        }
        let chosen = typed.or(generic).or(socks);
        chosen
            .and_then(|u| parse_single_proxy_url(&u, None, None))
            .map(|c| vec![c])
            .unwrap_or_default()
    }

    let mut ie_cfg: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { std::mem::zeroed() };
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut ie_cfg) } == 0 {
        return None;
    }

    let proxy_str = unsafe { pwstr_to_string(ie_cfg.lpszProxy) };
    let bypass_str = unsafe { pwstr_to_string(ie_cfg.lpszProxyBypass) };
    let auto_url_str = unsafe { pwstr_to_string(ie_cfg.lpszAutoConfigUrl) };
    let auto_detect = ie_cfg.fAutoDetect != 0;

    unsafe {
        if !ie_cfg.lpszProxy.is_null() {
            GlobalFree(ie_cfg.lpszProxy.cast());
        }
        if !ie_cfg.lpszProxyBypass.is_null() {
            GlobalFree(ie_cfg.lpszProxyBypass.cast());
        }
        if !ie_cfg.lpszAutoConfigUrl.is_null() {
            GlobalFree(ie_cfg.lpszAutoConfigUrl.cast());
        }
    }

    // 1. WPAD / PAC auto-proxy resolution if configured.
    if auto_detect || auto_url_str.is_some() {
        let ua: Vec<u16> = "Zendia/1.0\0".encode_utf16().collect();
        let session = unsafe {
            WinHttpOpen(
                ua.as_ptr(),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        };
        if !session.is_null() {
            let mut opts: WINHTTP_AUTOPROXY_OPTIONS = unsafe { std::mem::zeroed() };
            let auto_url_w: Option<Vec<u16>> = auto_url_str
                .as_deref()
                .map(|u| u.encode_utf16().chain(std::iter::once(0)).collect());
            if let Some(ref w) = auto_url_w {
                opts.dwFlags = WINHTTP_AUTOPROXY_CONFIG_URL;
                opts.lpszAutoConfigUrl = w.as_ptr();
            } else {
                opts.dwFlags = WINHTTP_AUTOPROXY_AUTO_DETECT;
                opts.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
            }
            opts.fAutoLogonIfChallenged = 1;
            let target_w: Vec<u16> = target_url.encode_utf16().chain(std::iter::once(0)).collect();
            let mut info: WINHTTP_PROXY_INFO = unsafe { std::mem::zeroed() };
            let ok = unsafe { WinHttpGetProxyForUrl(session, target_w.as_ptr(), &mut opts, &mut info) };
            unsafe { WinHttpCloseHandle(session) };
            if ok != 0 {
                let resolved = unsafe { pwstr_to_string(info.lpszProxy) };
                unsafe {
                    if !info.lpszProxy.is_null() {
                        GlobalFree(info.lpszProxy.cast());
                    }
                    if !info.lpszProxyBypass.is_null() {
                        GlobalFree(info.lpszProxyBypass.cast());
                    }
                }
                if let Some(raw) = resolved {
                    let cands = parse_winhttp_proxy_list(&raw, scheme);
                    if !cands.is_empty() {
                        return Some(cands);
                    }
                }
            }
        }
    }

    // 2. Manual Windows Internet Settings proxy.
    let raw_proxy = proxy_str?;
    if let Some(bypass) = bypass_str {
        let host_lower = host.to_ascii_lowercase();
        for rule in bypass.split([';', ' ']).map(str::trim).filter(|s| !s.is_empty()) {
            let r = rule.to_ascii_lowercase();
            if r == "<local>" && !host_lower.contains('.') {
                return Some(vec![ProxyCandidate::Direct]);
            }
            if r == host_lower
                || r.strip_prefix("*.").is_some_and(|suf| host_lower.ends_with(suf))
                || r.strip_prefix('.').is_some_and(|suf| host_lower.ends_with(suf))
            {
                return Some(vec![ProxyCandidate::Direct]);
            }
        }
    }
    let cands = parse_winhttp_proxy_list(&raw_proxy, scheme);
    (!cands.is_empty()).then_some(cands)
}

#[cfg(target_os = "linux")]
async fn lookup_freedesktop_portal_proxy(target_url: &str) -> Option<Vec<ProxyCandidate>> {
    // Only consult session D-Bus if `DBUS_SESSION_BUS_ADDRESS` is present, bounded by a 250 ms timeout so headless Xvfb
    // environments never stall waiting for D-Bus activation.
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS")?;
    let url_owned = target_url.to_string();
    let res = tokio::time::timeout(Duration::from_millis(250), async move {
        let conn = zbus::Connection::session().await.ok()?;
        let reply = conn
            .call_method(
                Some("org.freedesktop.portal.Desktop"),
                "/org/freedesktop/portal/desktop",
                Some("org.freedesktop.portal.ProxyResolver"),
                "Lookup",
                &(url_owned.as_str(),),
            )
            .await
            .ok()?;
        let proxies: Vec<String> = reply.body().deserialize().ok()?;
        let mut out = Vec::new();
        for p in proxies {
            if let Some(cand) = parse_single_proxy_url(&p, None, None) {
                out.push(cand);
            }
        }
        (!out.is_empty()).then_some(out)
    })
    .await;
    res.ok().flatten()
}

async fn fetch_pac_script(
    pac_url: &str,
    dns: &DnsResolver,
    dead_cache: &DeadAddressCache,
    adapter_monitor: &AdapterMonitor,
    tls_bundle: &TlsBundle,
    override_interface: Option<&str>,
    timeout: Duration,
) -> Result<String, EngineError> {
    if let Some(rest) = pac_url.strip_prefix("data:") {
        let (meta, body) = rest
            .split_once(',')
            .ok_or_else(|| EngineError::protocol("invalid data: PAC URL"))?;
        if meta.to_ascii_lowercase().ends_with(";base64") {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(body.trim())
                .map_err(|e| EngineError::protocol(format!("invalid base64 PAC script: {e}")))?;
            return Ok(String::from_utf8_lossy(&decoded).into_owned());
        }
        let decoded = percent_decode_str(body).decode_utf8_lossy().into_owned();
        return Ok(decoded);
    }

    let parsed = Url::parse(pac_url).map_err(|e| EngineError::protocol(format!("invalid PAC URL `{pac_url}`: {e}")))?;
    if parsed.scheme() == "file" {
        let path = parsed
            .to_file_path()
            .map_err(|_| EngineError::protocol(format!("invalid file PAC path `{pac_url}`")))?;
        return tokio::fs::read_to_string(&path)
            .await
            .map_err(|e| EngineError::io("reading PAC script file", &e));
    }

    let use_tls = match parsed.scheme() {
        "http" => false,
        "https" => true,
        other => return Err(EngineError::protocol(format!("unsupported PAC scheme `{other}`"))),
    };
    let host = parsed
        .host_str()
        .ok_or_else(|| EngineError::protocol("PAC URL missing host"))?;
    let port = parsed.port_or_known_default().unwrap_or(if use_tls { 443 } else { 80 });
    let mut path_q = if parsed.path().is_empty() {
        "/".to_string()
    } else {
        parsed.path().to_string()
    };
    if let Some(q) = parsed.query() {
        path_q.push('?');
        path_q.push_str(q);
    }

    let ips = dns.resolve(host, override_interface, timeout).await?;
    let (tcp, _ip) = happy_eyeballs_connect(
        ips,
        port,
        None,
        adapter_monitor,
        dead_cache,
        override_interface,
        timeout,
    )
    .await?;

    let stream: Box<dyn AsyncStream> = if use_tls {
        Box::new(tls_bundle.upgrade_tls(host, tcp, timeout).await?)
    } else {
        Box::new(tcp)
    };
    let mut conn = crate::http1::Http1Connection::new(ConnectedStream {
        stream,
        remote_addr: None,
        http_proxy_forward: None,
    });
    let head = conn
        .send_request("GET", &parsed, &[("Connection".to_string(), "close".to_string())])
        .await?;
    if head.status >= 400 {
        return Err(EngineError::protocol(format!(
            "PAC server returned HTTP {}",
            head.status
        )));
    }
    let mut reader = crate::http1::HttpBodyReader::new(conn, "GET", &head);
    let mut body = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = reader.read_chunk(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
        if body.len() > 1024 * 1024 {
            return Err(EngineError::protocol("PAC script exceeded 1 MiB limit"));
        }
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Connects to `(target_host, target_port)` through `candidate` (`Direct`, `HTTP`/`HTTPS`, `SOCKS4`/`4a`, `SOCKS5`),
/// performing optional target TLS handshake afterwards.
#[allow(clippy::too_many_arguments)]
pub async fn dial_candidate(
    candidate: &ProxyCandidate,
    target_host: &str,
    target_port: u16,
    target_tls: TlsMode,
    prefer_ipv4: Option<bool>,
    dns: &DnsResolver,
    dead_cache: &DeadAddressCache,
    adapter_monitor: &AdapterMonitor,
    tls_bundle: &TlsBundle,
    override_interface: Option<&str>,
    timeout: Duration,
) -> Result<ConnectedStream, EngineError> {
    match candidate {
        ProxyCandidate::Direct => {
            let ips = dns.resolve(target_host, override_interface, timeout).await?;
            let (tcp, remote_ip) = happy_eyeballs_connect(
                ips,
                target_port,
                prefer_ipv4,
                adapter_monitor,
                dead_cache,
                override_interface,
                timeout,
            )
            .await?;
            match target_tls {
                TlsMode::Plain => Ok(ConnectedStream {
                    stream: Box::new(tcp),
                    remote_addr: Some(remote_ip),
                    http_proxy_forward: None,
                }),
                TlsMode::Tls => {
                    let tls_stream = tls_bundle.upgrade_tls(target_host, tcp, timeout).await?;
                    Ok(ConnectedStream {
                        stream: Box::new(tls_stream),
                        remote_addr: Some(remote_ip),
                        http_proxy_forward: None,
                    })
                }
            }
        }
        ProxyCandidate::Proxy {
            protocol,
            host: proxy_host,
            port: proxy_port,
            username,
            password,
            resolve_dns_through_proxy,
        } => {
            let proxy_ips = dns
                .resolve(proxy_host, override_interface, timeout)
                .await
                .map_err(|e| {
                    if e.kind == DownloadErrorKind::AdapterDisconnected {
                        e
                    } else {
                        EngineError::new(
                            DownloadErrorKind::ProxyError,
                            format!("Cannot resolve proxy `{proxy_host}`: {}", e.message),
                            true,
                        )
                    }
                })?;
            let (proxy_tcp, proxy_ip) = happy_eyeballs_connect(
                proxy_ips.clone(),
                *proxy_port,
                None,
                adapter_monitor,
                dead_cache,
                override_interface,
                timeout,
            )
            .await
            .map_err(|e| {
                if e.kind == DownloadErrorKind::AdapterDisconnected {
                    e
                } else {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("Cannot reach proxy `{proxy_host}:{proxy_port}`: {}", e.message),
                        true,
                    )
                }
            })?;

            match protocol {
                ProxyProtocol::Http | ProxyProtocol::Https => {
                    let proxy_stream: Box<dyn AsyncStream> = if *protocol == ProxyProtocol::Https {
                        Box::new(tls_bundle.upgrade_tls(proxy_host, proxy_tcp, timeout).await?)
                    } else {
                        Box::new(proxy_tcp)
                    };
                    let auth_header = build_basic_auth_value(username.as_deref(), password.as_deref());
                    match negotiate_http_connect(
                        proxy_stream,
                        target_host,
                        target_port,
                        auth_header.as_deref(),
                        timeout,
                    )
                    .await
                    {
                        Ok(tunneled) => match target_tls {
                            TlsMode::Plain => Ok(ConnectedStream {
                                stream: tunneled,
                                remote_addr: Some(proxy_ip),
                                http_proxy_forward: None,
                            }),
                            TlsMode::Tls => {
                                let tls_stream = tls_bundle.upgrade_tls(target_host, tunneled, timeout).await?;
                                Ok(ConnectedStream {
                                    stream: Box::new(tls_stream),
                                    remote_addr: Some(proxy_ip),
                                    http_proxy_forward: None,
                                })
                            }
                        },
                        Err(ConnectTunnelOutcome::ForwardHttpOnly) if target_tls == TlsMode::Plain => {
                            // Reconnect to the HTTP forward proxy and use absolute-URI HTTP requests (`GET http://...`).
                            let (fwd_tcp, fwd_ip) = happy_eyeballs_connect(
                                proxy_ips,
                                *proxy_port,
                                None,
                                adapter_monitor,
                                dead_cache,
                                override_interface,
                                timeout,
                            )
                            .await?;
                            let fwd_stream: Box<dyn AsyncStream> = if *protocol == ProxyProtocol::Https {
                                Box::new(tls_bundle.upgrade_tls(proxy_host, fwd_tcp, timeout).await?)
                            } else {
                                Box::new(fwd_tcp)
                            };
                            Ok(ConnectedStream {
                                stream: fwd_stream,
                                remote_addr: Some(fwd_ip),
                                http_proxy_forward: Some(ForwardHttpProxy {
                                    proxy_authorization: auth_header,
                                }),
                            })
                        }
                        Err(ConnectTunnelOutcome::Fatal(err)) => Err(err),
                        Err(ConnectTunnelOutcome::ForwardHttpOnly) => Err(EngineError::new(
                            DownloadErrorKind::ProxyError,
                            format!("HTTP proxy `{proxy_host}:{proxy_port}` rejected CONNECT tunnel"),
                            false,
                        )),
                    }
                }
                ProxyProtocol::Socks5 => {
                    let tunneled = negotiate_socks5(
                        proxy_tcp,
                        target_host,
                        target_port,
                        username.as_deref(),
                        password.as_deref(),
                        *resolve_dns_through_proxy,
                        prefer_ipv4,
                        dns,
                        override_interface,
                        timeout,
                    )
                    .await?;
                    match target_tls {
                        TlsMode::Plain => Ok(ConnectedStream {
                            stream: Box::new(tunneled),
                            remote_addr: Some(proxy_ip),
                            http_proxy_forward: None,
                        }),
                        TlsMode::Tls => {
                            let tls_stream = tls_bundle.upgrade_tls(target_host, tunneled, timeout).await?;
                            Ok(ConnectedStream {
                                stream: Box::new(tls_stream),
                                remote_addr: Some(proxy_ip),
                                http_proxy_forward: None,
                            })
                        }
                    }
                }
                ProxyProtocol::Socks4 | ProxyProtocol::Socks4a => {
                    let remote_dns = *protocol == ProxyProtocol::Socks4a || *resolve_dns_through_proxy;
                    let tunneled = negotiate_socks4(
                        proxy_tcp,
                        target_host,
                        target_port,
                        username.as_deref(),
                        remote_dns,
                        dns,
                        override_interface,
                        timeout,
                    )
                    .await?;
                    match target_tls {
                        TlsMode::Plain => Ok(ConnectedStream {
                            stream: Box::new(tunneled),
                            remote_addr: Some(proxy_ip),
                            http_proxy_forward: None,
                        }),
                        TlsMode::Tls => {
                            let tls_stream = tls_bundle.upgrade_tls(target_host, tunneled, timeout).await?;
                            Ok(ConnectedStream {
                                stream: Box::new(tls_stream),
                                remote_addr: Some(proxy_ip),
                                http_proxy_forward: None,
                            })
                        }
                    }
                }
            }
        }
    }
}

enum ConnectTunnelOutcome {
    ForwardHttpOnly,
    Fatal(EngineError),
}

fn build_basic_auth_value(username: Option<&str>, password: Option<&str>) -> Option<String> {
    let user = username.filter(|s| !s.is_empty())?;
    let pass = password.unwrap_or("");
    let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    Some(format!("Basic {encoded}"))
}

async fn negotiate_http_connect(
    mut stream: Box<dyn AsyncStream>,
    target_host: &str,
    target_port: u16,
    proxy_auth: Option<&str>,
    timeout: Duration,
) -> Result<Box<dyn AsyncStream>, ConnectTunnelOutcome> {
    let authority = if target_host.contains(':') && !target_host.starts_with('[') {
        format!("[{target_host}]:{target_port}")
    } else {
        format!("{target_host}:{target_port}")
    };
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nProxy-Connection: keep-alive\r\n");
    if let Some(auth) = proxy_auth {
        req.push_str(&format!("Proxy-Authorization: {auth}\r\n"));
    }
    req.push_str("\r\n");

    let res = tokio::time::timeout(timeout, async {
        stream.write_all(req.as_bytes()).await.map_err(|e| {
            ConnectTunnelOutcome::Fatal(EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("Proxy write failed: {e}"),
                true,
            ))
        })?;
        stream.flush().await.map_err(|e| {
            ConnectTunnelOutcome::Fatal(EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("Proxy flush failed: {e}"),
                true,
            ))
        })?;

        let mut buf = Vec::with_capacity(1024);
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if buf.len() > 16_384 {
                return Err(ConnectTunnelOutcome::Fatal(EngineError::new(
                    DownloadErrorKind::ProxyError,
                    "Proxy CONNECT response header exceeded 16 KiB",
                    false,
                )));
            }
            let mut tmp = [0u8; 1024];
            let n = stream.read(&mut tmp).await.map_err(|e| {
                ConnectTunnelOutcome::Fatal(EngineError::new(
                    DownloadErrorKind::ProxyError,
                    format!("Proxy CONNECT read failed: {e}"),
                    true,
                ))
            })?;
            if n == 0 {
                return Err(ConnectTunnelOutcome::Fatal(EngineError::new(
                    DownloadErrorKind::ProxyError,
                    "Proxy closed connection during CONNECT handshake",
                    true,
                )));
            }
            buf.extend_from_slice(&tmp[..n]);
        };

        let head_text = String::from_utf8_lossy(&buf[..head_end]);
        let status_line = head_text.lines().next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);

        match status {
            200 => {
                let leftover = buf[head_end + 4..].to_vec();
                if leftover.is_empty() {
                    Ok(stream)
                } else {
                    Ok(Box::new(PrefixedStream::new(leftover, stream)) as Box<dyn AsyncStream>)
                }
            }
            407 => Err(ConnectTunnelOutcome::Fatal(EngineError::new(
                DownloadErrorKind::AuthRequired,
                "Proxy authentication required or credentials rejected (HTTP 407)",
                false,
            ))),
            405 | 501 => Err(ConnectTunnelOutcome::ForwardHttpOnly),
            other => Err(ConnectTunnelOutcome::Fatal(EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("HTTP proxy rejected CONNECT to `{authority}` with status {other}"),
                false,
            ))),
        }
    })
    .await;

    match res {
        Ok(inner) => inner,
        Err(_) => Err(ConnectTunnelOutcome::Fatal(EngineError::timeout(format!(
            "HTTP proxy CONNECT to `{authority}` timed out"
        )))),
    }
}

#[allow(clippy::too_many_arguments)]
async fn negotiate_socks5<S>(
    mut stream: S,
    target_host: &str,
    target_port: u16,
    username: Option<&str>,
    password: Option<&str>,
    resolve_dns_through_proxy: bool,
    prefer_ipv4: Option<bool>,
    dns: &DnsResolver,
    override_interface: Option<&str>,
    timeout: Duration,
) -> Result<S, EngineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let clean_host = target_host.trim().trim_start_matches('[').trim_end_matches(']');
    let literal_ip = clean_host.parse::<IpAddr>().ok();
    let target_ip_when_local = if literal_ip.is_some() {
        literal_ip
    } else if !resolve_dns_through_proxy {
        let mut ips = dns.resolve(clean_host, override_interface, timeout).await?;
        if let Some(pref_v4) = prefer_ipv4 {
            ips.sort_by_key(|ip| ip.is_ipv4() != pref_v4);
        }
        Some(
            *ips.first()
                .ok_or_else(|| EngineError::dns(format!("No IP for `{clean_host}`")))?,
        )
    } else {
        None
    };

    tokio::time::timeout(timeout, async {
        let has_creds = username.is_some_and(|u| !u.is_empty());
        let greeting: &[u8] = if has_creds {
            &[0x05, 0x02, 0x00, 0x02]
        } else {
            &[0x05, 0x01, 0x00]
        };
        stream.write_all(greeting).await.map_err(|e| {
            EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS5 greeting write failed: {e}"),
                true,
            )
        })?;
        stream.flush().await.ok();

        let mut choice = [0u8; 2];
        stream.read_exact(&mut choice).await.map_err(|e| {
            EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS5 greeting read failed: {e}"),
                true,
            )
        })?;
        if choice[0] != 0x05 {
            return Err(EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("Invalid SOCKS5 version byte `0x{:02x}`", choice[0]),
                false,
            ));
        }
        match choice[1] {
            0x00 => {}
            0x02 => {
                let user = username.unwrap_or("").as_bytes();
                let pass = password.unwrap_or("").as_bytes();
                if user.len() > 255 || pass.len() > 255 {
                    return Err(EngineError::new(
                        DownloadErrorKind::ProxyError,
                        "SOCKS5 username or password exceeds 255 bytes",
                        false,
                    ));
                }
                let mut auth_pkt = Vec::with_capacity(3 + user.len() + pass.len());
                auth_pkt.push(0x01);
                auth_pkt.push(user.len() as u8);
                auth_pkt.extend_from_slice(user);
                auth_pkt.push(pass.len() as u8);
                auth_pkt.extend_from_slice(pass);
                stream.write_all(&auth_pkt).await.map_err(|e| {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("SOCKS5 auth write failed: {e}"),
                        true,
                    )
                })?;
                stream.flush().await.ok();

                let mut auth_reply = [0u8; 2];
                stream.read_exact(&mut auth_reply).await.map_err(|e| {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("SOCKS5 auth read failed: {e}"),
                        true,
                    )
                })?;
                if auth_reply[1] != 0x00 {
                    return Err(EngineError::new(
                        DownloadErrorKind::AuthRequired,
                        "SOCKS5 proxy rejected username or password",
                        false,
                    ));
                }
            }
            0xFF => {
                return Err(EngineError::new(
                    DownloadErrorKind::AuthRequired,
                    "SOCKS5 proxy requires an authentication method not provided",
                    false,
                ));
            }
            other => {
                return Err(EngineError::new(
                    DownloadErrorKind::ProxyError,
                    format!("Unsupported SOCKS5 auth method `0x{other:02x}`"),
                    false,
                ));
            }
        }

        let mut req = Vec::with_capacity(6 + clean_host.len());
        req.extend_from_slice(&[0x05, 0x01, 0x00]);
        match target_ip_when_local {
            Some(IpAddr::V4(v4)) => {
                req.push(0x01);
                req.extend_from_slice(&v4.octets());
            }
            Some(IpAddr::V6(v6)) => {
                req.push(0x04);
                req.extend_from_slice(&v6.octets());
            }
            None => {
                let dom_bytes = clean_host.as_bytes();
                if dom_bytes.len() > 255 {
                    return Err(EngineError::protocol("SOCKS5 domain name exceeds 255 bytes"));
                }
                req.push(0x03);
                req.push(dom_bytes.len() as u8);
                req.extend_from_slice(dom_bytes);
            }
        }
        req.extend_from_slice(&target_port.to_be_bytes());
        stream.write_all(&req).await.map_err(|e| {
            EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS5 CONNECT write failed: {e}"),
                true,
            )
        })?;
        stream.flush().await.ok();

        let mut head = [0u8; 4];
        stream.read_exact(&mut head).await.map_err(|e| {
            EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS5 CONNECT reply failed: {e}"),
                true,
            )
        })?;
        if head[1] != 0x00 {
            let reason = match head[1] {
                0x01 => "general SOCKS server failure",
                0x02 => "connection not allowed by ruleset",
                0x03 => "network unreachable",
                0x04 => "host unreachable",
                0x05 => "connection refused by destination host",
                0x06 => "TTL expired",
                0x07 => "command not supported",
                0x08 => "address type not supported",
                _ => "unknown SOCKS5 error",
            };
            return Err(EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS5 proxy could not connect to `{clean_host}:{target_port}` ({reason})"),
                head[1] == 0x01 || head[1] == 0x05,
            ));
        }

        // Drain BND.ADDR + BND.PORT.
        match head[3] {
            0x01 => {
                let mut rest = [0u8; 4 + 2];
                stream.read_exact(&mut rest).await.map_err(|e| {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("SOCKS5 reply drain failed: {e}"),
                        true,
                    )
                })?;
            }
            0x04 => {
                let mut rest = [0u8; 16 + 2];
                stream.read_exact(&mut rest).await.map_err(|e| {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("SOCKS5 reply drain failed: {e}"),
                        true,
                    )
                })?;
            }
            0x03 => {
                let mut len_b = [0u8; 1];
                stream.read_exact(&mut len_b).await.map_err(|e| {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("SOCKS5 reply drain failed: {e}"),
                        true,
                    )
                })?;
                let mut rest = vec![0u8; (len_b[0] as usize) + 2];
                stream.read_exact(&mut rest).await.map_err(|e| {
                    EngineError::new(
                        DownloadErrorKind::ProxyError,
                        format!("SOCKS5 reply drain failed: {e}"),
                        true,
                    )
                })?;
            }
            other => {
                return Err(EngineError::new(
                    DownloadErrorKind::ProxyError,
                    format!("Unknown SOCKS5 reply ATYP `0x{other:02x}`"),
                    false,
                ));
            }
        }

        Ok(stream)
    })
    .await
    .map_err(|_| EngineError::timeout(format!("SOCKS5 handshake to `{clean_host}:{target_port}` timed out")))?
}

#[allow(clippy::too_many_arguments)]
async fn negotiate_socks4<S>(
    mut stream: S,
    target_host: &str,
    target_port: u16,
    userid: Option<&str>,
    socks4a_remote_dns: bool,
    dns: &DnsResolver,
    override_interface: Option<&str>,
    timeout: Duration,
) -> Result<S, EngineError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let clean_host = target_host.trim().trim_start_matches('[').trim_end_matches(']');
    let (dst_ip, append_domain): (Ipv4Addr, Option<&str>) = if let Ok(v4) = clean_host.parse::<Ipv4Addr>() {
        (v4, None)
    } else if clean_host.parse::<IpAddr>().is_ok() {
        return Err(EngineError::new(
            DownloadErrorKind::ProxyError,
            "SOCKS4 does not support IPv6 target addresses (use SOCKS5)",
            false,
        ));
    } else if socks4a_remote_dns {
        (Ipv4Addr::new(0, 0, 0, 1), Some(clean_host))
    } else {
        let ips = dns.resolve(clean_host, override_interface, timeout).await?;
        let v4 = ips
            .into_iter()
            .find_map(|ip| match ip {
                IpAddr::V4(v4) => Some(v4),
                IpAddr::V6(_) => None,
            })
            .ok_or_else(|| {
                EngineError::new(
                    DownloadErrorKind::ProxyError,
                    format!("SOCKS4 requires an IPv4 address for `{clean_host}`"),
                    false,
                )
            })?;
        (v4, None)
    };

    tokio::time::timeout(timeout, async {
        let uid = userid.unwrap_or("").as_bytes();
        let mut pkt = Vec::with_capacity(9 + uid.len() + clean_host.len() + 1);
        pkt.push(0x04);
        pkt.push(0x01);
        pkt.extend_from_slice(&target_port.to_be_bytes());
        pkt.extend_from_slice(&dst_ip.octets());
        pkt.extend_from_slice(uid);
        pkt.push(0x00);
        if let Some(dom) = append_domain {
            pkt.extend_from_slice(dom.as_bytes());
            pkt.push(0x00);
        }

        stream.write_all(&pkt).await.map_err(|e| {
            EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS4 request write failed: {e}"),
                true,
            )
        })?;
        stream.flush().await.ok();

        let mut reply = [0u8; 8];
        stream.read_exact(&mut reply).await.map_err(|e| {
            EngineError::new(
                DownloadErrorKind::ProxyError,
                format!("SOCKS4 reply read failed: {e}"),
                true,
            )
        })?;
        if reply[1] != 0x5A {
            return Err(EngineError::new(
                DownloadErrorKind::ProxyError,
                format!(
                    "SOCKS4 proxy rejected connection to `{clean_host}:{target_port}` (code 0x{:02x})",
                    reply[1]
                ),
                false,
            ));
        }
        Ok(stream)
    })
    .await
    .map_err(|_| EngineError::timeout(format!("SOCKS4 handshake to `{clean_host}:{target_port}` timed out")))?
}

// Re-export helper so callers in `proxy` don't leave dead_code warnings.
pub use pac::ProxyCandidate as ResolvedProxyCandidate;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proxy_urls_and_ftp_scheme_filtering() {
        let spec = ProxySpec {
            url: "socks5h://alice:s3cr3t@127.0.0.1:1080".to_string(),
            username: None,
            password: None,
        };
        let cands = parse_proxy_spec(&spec);
        assert_eq!(
            cands,
            vec![ProxyCandidate::Proxy {
                protocol: ProxyProtocol::Socks5,
                host: "127.0.0.1".to_string(),
                port: 1080,
                username: Some("alice".to_string()),
                password: Some("s3cr3t".to_string()),
                resolve_dns_through_proxy: true,
            }]
        );

        let http_only = vec![ProxyCandidate::Proxy {
            protocol: ProxyProtocol::Http,
            host: "127.0.0.1".to_string(),
            port: 8080,
            username: None,
            password: None,
            resolve_dns_through_proxy: true,
        }];
        // FTP must bypass HTTP-only proxies and connect directly!
        assert_eq!(
            filter_candidates_for_scheme(http_only, TargetScheme::Ftp),
            vec![ProxyCandidate::Direct]
        );
        let _ = pac::split_host_and_port("[::1]:8080", 80).unwrap();
    }
}
