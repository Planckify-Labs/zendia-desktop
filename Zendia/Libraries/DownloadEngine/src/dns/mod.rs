// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Name resolution (`System`, Custom Plain TCP, DNS-over-TLS, DNS-over-HTTPS, and built-in presets), local/hosts-file
//! routing, Happy Eyeballs (RFC 8305) dual-stack racing, and a short-TTL dead-address skip cache.

use crate::error::EngineError;
use crate::net::AdapterMonitor;
use crate::tls::TlsBundle;
use hickory_resolver::Resolver;
use hickory_resolver::config::{
    ConnectionConfig, LookupIpStrategy, NameServerConfig, ProtocolConfig, ResolveHosts, ResolverConfig, ResolverOpts,
};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::op::{Message, MessageType, OpCode, Query, ResponseCode};
use hickory_resolver::proto::rr::{Name, RecordType};
use hickory_resolver::proto::serialize::binary::{BinDecodable, BinEncodable};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;
use zendia_download_protocol::{DnsConfigSpec, DnsMode, DnsProviderPreset, DnsTransport};

/// Default stagger (`250 ms`) between starting the first candidate address and racing the next candidate in Happy Eyeballs.
pub const HAPPY_EYEBALLS_DELAY: Duration = Duration::from_millis(250);

/// Default TTL (`60 s`) during which an unreachable IP address is deprioritized so new worker connections skip it immediately.
pub const DEFAULT_DEAD_ADDR_TTL: Duration = Duration::from_secs(60);

/// Thread-safe short-lived cache of IP addresses that failed or stalled during TCP connection attempts.
#[derive(Clone)]
pub struct DeadAddressCache {
    ttl: Duration,
    entries: Arc<Mutex<HashMap<IpAddr, Instant>>>,
}

impl Default for DeadAddressCache {
    fn default() -> Self {
        Self::new(DEFAULT_DEAD_ADDR_TTL)
    }
}

impl DeadAddressCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn mark_dead(&self, ip: IpAddr) {
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        g.retain(|_, ts| now.duration_since(*ts) < self.ttl);
        g.insert(ip, now);
    }

    pub fn mark_alive(&self, ip: IpAddr) {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).remove(&ip);
    }

    pub fn is_dead(&self, ip: IpAddr) -> bool {
        let mut g = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&ts) = g.get(&ip) {
            if Instant::now().duration_since(ts) < self.ttl {
                return true;
            }
            g.remove(&ip);
        }
        false
    }

    /// Orders `ips` by RFC 8305 dual-stack interleaving (`AAAA`, `A`, `AAAA`, `A`, ...) with healthy addresses ahead
    /// of recently-dead addresses so new connections skip dead IPs without stalling.
    pub fn order_addresses(&self, ips: Vec<IpAddr>, prefer_ipv4: Option<bool>) -> (Vec<IpAddr>, usize) {
        let prefer_ipv4 = prefer_ipv4.unwrap_or(false);
        let (dead, healthy): (Vec<IpAddr>, Vec<IpAddr>) = ips.into_iter().partition(|ip| self.is_dead(*ip));
        let mut ordered = interleave_address_families(healthy, prefer_ipv4);
        let healthy_count = ordered.len();
        ordered.extend(interleave_address_families(dead, prefer_ipv4));
        (ordered, healthy_count)
    }
}

/// Interleaves IPv6 and IPv4 addresses (starting with IPv6 unless `prefer_ipv4` is set).
pub fn interleave_address_families(ips: Vec<IpAddr>, prefer_ipv4: bool) -> Vec<IpAddr> {
    let mut v6 = Vec::new();
    let mut v4 = Vec::new();
    for ip in ips {
        if ip.is_ipv6() {
            if !v6.contains(&ip) {
                v6.push(ip);
            }
        } else if !v4.contains(&ip) {
            v4.push(ip);
        }
    }
    let mut out = Vec::with_capacity(v6.len() + v4.len());
    let (first, second) = if prefer_ipv4 { (&v4, &v6) } else { (&v6, &v4) };
    let max_len = first.len().max(second.len());
    for idx in 0..max_len {
        if let Some(&a) = first.get(idx) {
            out.push(a);
        }
        if let Some(&b) = second.get(idx) {
            out.push(b);
        }
    }
    out
}

/// Returns whether `host` is a local or unqualified name that must always stay on the system resolver and `/etc/hosts`.
pub fn is_local_or_hosts_only_name(host: &str) -> bool {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if clean.is_empty() || clean.parse::<IpAddr>().is_ok() {
        return true;
    }
    if !clean.contains('.') {
        return true;
    }
    clean == "localhost"
        || clean.ends_with(".localhost")
        || clean.ends_with(".local")
        || clean.ends_with(".lan")
        || clean.ends_with(".home.arpa")
        || clean.ends_with(".internal")
}

/// Looks up exact hostname matches inside `/etc/hosts` (Unix) or Windows `drivers\etc\hosts`.
pub fn lookup_hosts_file(host: &str) -> Vec<IpAddr> {
    let clean = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if clean.is_empty() {
        return Vec::new();
    }
    #[cfg(unix)]
    let hosts_path = std::path::PathBuf::from("/etc/hosts");
    #[cfg(windows)]
    let hosts_path = {
        let sys_root = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"));
        sys_root.join(r"System32\drivers\etc\hosts")
    };
    #[cfg(not(any(unix, windows)))]
    return Vec::new();

    let Ok(contents) = std::fs::read_to_string(&hosts_path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for raw_line in contents.lines() {
        let without_comment = raw_line.split('#').next().unwrap_or("").trim();
        if without_comment.is_empty() {
            continue;
        }
        let mut tokens = without_comment.split_whitespace();
        let Some(ip_str) = tokens.next() else {
            continue;
        };
        let Ok(ip) = ip_str.parse::<IpAddr>() else {
            continue;
        };
        for alias in tokens {
            if alias.trim_end_matches('.').eq_ignore_ascii_case(clean) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

/// Pluggable DNS resolver supporting `System`, built-in presets, custom plain TCP, DoT, and DoH.
#[derive(Clone)]
pub struct DnsResolver {
    config: Arc<Mutex<DnsConfigSpec>>,
    tls_bundle: TlsBundle,
    adapter_monitor: AdapterMonitor,
}

impl DnsResolver {
    pub fn new(config: DnsConfigSpec, tls_bundle: TlsBundle, adapter_monitor: AdapterMonitor) -> Self {
        Self {
            config: Arc::new(Mutex::new(config)),
            tls_bundle,
            adapter_monitor,
        }
    }

    pub fn set_config(&self, config: DnsConfigSpec) {
        *self.config.lock().unwrap_or_else(|e| e.into_inner()) = config;
    }

    /// A resolver with its own `config`, sharing TLS roots and the adapter monitor with `self`.
    pub fn with_config(&self, config: DnsConfigSpec) -> Self {
        Self::new(config, self.tls_bundle.clone(), self.adapter_monitor.clone())
    }

    pub fn config(&self) -> DnsConfigSpec {
        self.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Resolves `host` into one or more IP addresses, honoring local/hosts-file bypass, bound network adapter, and
    /// `fallback_to_system` (while never falling back on `NXDOMAIN`).
    pub async fn resolve(
        &self,
        host: &str,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<Vec<IpAddr>, EngineError> {
        let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
        if clean.is_empty() {
            return Err(EngineError::dns("empty hostname"));
        }
        if let Ok(ip) = clean.parse::<IpAddr>() {
            return Ok(vec![ip]);
        }

        // Enforce kill switch before sending any DNS traffic if an adapter is bound.
        let bound_adapter = self.adapter_monitor.check_ready(override_interface)?;

        // Hosts-file entries always take precedence without touching external DNS.
        let hosts_hits = lookup_hosts_file(clean);
        if !hosts_hits.is_empty() {
            return filter_ips_for_adapter(hosts_hits, bound_adapter.as_ref(), clean);
        }

        let cfg = self.config();
        if matches!(cfg.mode, DnsMode::System) || is_local_or_hosts_only_name(clean) {
            let ips = resolve_via_system(clean, timeout).await?;
            return filter_ips_for_adapter(ips, bound_adapter.as_ref(), clean);
        }

        match self.resolve_custom(&cfg.mode, clean, override_interface, timeout).await {
            Ok((ips, _is_nxdomain)) if !ips.is_empty() => filter_ips_for_adapter(ips, bound_adapter.as_ref(), clean),
            Ok((_empty, true)) => Err(EngineError::dns(format!(
                "DNS server reported `{clean}` does not exist (NXDOMAIN)"
            ))),
            Ok((_empty, false)) => Err(EngineError::dns(format!("No IP addresses returned for `{clean}`"))),
            Err(CustomDnsFailure::Negative(msg)) => Err(EngineError::dns(msg)),
            Err(CustomDnsFailure::Transport(msg)) => {
                if cfg.fallback_to_system {
                    let ips = resolve_via_system(clean, timeout).await?;
                    filter_ips_for_adapter(ips, bound_adapter.as_ref(), clean)
                } else {
                    Err(EngineError::dns(msg))
                }
            }
            Err(CustomDnsFailure::Fatal(err)) => Err(err),
        }
    }

    async fn resolve_custom(
        &self,
        mode: &DnsMode,
        host: &str,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<(Vec<IpAddr>, bool), CustomDnsFailure> {
        match mode {
            DnsMode::System => {
                let ips = resolve_via_system(host, timeout)
                    .await
                    .map_err(|e| CustomDnsFailure::Transport(e.message))?;
                Ok((ips, false))
            }
            DnsMode::Preset { preset, transport } => {
                let (ips, tls_name, doh_url) = expand_preset(preset);
                match transport {
                    DnsTransport::DoT => {
                        let servers: Vec<String> =
                            ips.into_iter().map(|ip| SocketAddr::new(ip, 853).to_string()).collect();
                        self.resolve_hickory_tcp_or_dot(&servers, Some(&tls_name), host, override_interface, timeout)
                            .await
                    }
                    DnsTransport::DoH => {
                        let bootstrap: Vec<String> = ips.into_iter().map(|ip| ip.to_string()).collect();
                        self.resolve_doh(&doh_url, &bootstrap, host, override_interface, timeout)
                            .await
                    }
                }
            }
            DnsMode::CustomPlainTcp { servers } => {
                self.resolve_hickory_tcp_or_dot(servers, None, host, override_interface, timeout)
                    .await
            }
            DnsMode::DoT { servers, tls_name } => {
                self.resolve_hickory_tcp_or_dot(servers, Some(tls_name.as_str()), host, override_interface, timeout)
                    .await
            }
            DnsMode::DoH { url, bootstrap_ips } => {
                self.resolve_doh(url, bootstrap_ips, host, override_interface, timeout)
                    .await
            }
        }
    }

    async fn resolve_hickory_tcp_or_dot(
        &self,
        servers: &[String],
        tls_name: Option<&str>,
        host: &str,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<(Vec<IpAddr>, bool), CustomDnsFailure> {
        if servers.is_empty() {
            return Err(CustomDnsFailure::Transport(
                "No custom DNS server addresses configured".to_string(),
            ));
        }
        let default_port = if tls_name.is_some() { 853 } else { 53 };
        let mut ns_configs = Vec::new();
        for raw in servers {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let (ip, port) = parse_server_ip_port(trimmed, default_port)
                .ok_or_else(|| CustomDnsFailure::Transport(format!("Invalid DNS server address `{trimmed}`")))?;
            let bind_addr = match self
                .adapter_monitor
                .source_bind_addr_for(ip.is_ipv6(), override_interface)
            {
                Ok(addr) => addr,
                Err(_) => continue,
            };
            let protocol = match tls_name {
                Some(name) => ProtocolConfig::Tls {
                    server_name: Arc::from(if name.trim().is_empty() {
                        ip.to_string()
                    } else {
                        name.trim().to_string()
                    }),
                },
                None => ProtocolConfig::Tcp,
            };
            let mut conn = ConnectionConfig::new(protocol);
            conn.port = port;
            conn.bind_addr = bind_addr;
            ns_configs.push(NameServerConfig::new(ip, true, vec![conn]));
        }

        if ns_configs.is_empty() {
            return Err(CustomDnsFailure::Transport(
                "No custom DNS server matched the bound network adapter's IP family".to_string(),
            ));
        }

        let resolver_cfg = ResolverConfig::from_name_servers(ns_configs);
        let mut opts = ResolverOpts::default();
        opts.timeout = timeout.min(Duration::from_secs(5));
        opts.attempts = 1;
        opts.use_hosts_file = ResolveHosts::Never;
        opts.ip_strategy = LookupIpStrategy::Ipv4AndIpv6;

        let resolver = Resolver::builder_with_config(resolver_cfg, TokioRuntimeProvider::default())
            .with_options(opts)
            .with_tls_config((*self.tls_bundle.client_config).clone())
            .build()
            .map_err(|e| CustomDnsFailure::Transport(format!("Could not set up the DNS resolver: {e}")))?;

        let fqdn = format!("{}.", host.trim_end_matches('.'));
        match tokio::time::timeout(timeout, resolver.lookup_ip(fqdn)).await {
            Ok(Ok(lookup)) => Ok((lookup.iter().collect(), false)),
            Ok(Err(err)) => {
                if err.is_nx_domain() || err.is_no_records_found() {
                    Err(CustomDnsFailure::Negative(format!(
                        "DNS lookup for `{host}` returned no records ({err})"
                    )))
                } else {
                    Err(CustomDnsFailure::Transport(format!(
                        "Configured DNS server could not be reached for `{host}`: {err}"
                    )))
                }
            }
            Err(_) => Err(CustomDnsFailure::Transport(format!(
                "Configured DNS server timed out resolving `{host}`"
            ))),
        }
    }

    async fn resolve_doh(
        &self,
        doh_url_raw: &str,
        bootstrap_ips: &[String],
        host: &str,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<(Vec<IpAddr>, bool), CustomDnsFailure> {
        let doh_url = Url::parse(doh_url_raw.trim())
            .map_err(|e| CustomDnsFailure::Transport(format!("Invalid DoH URL `{doh_url_raw}`: {e}")))?;
        let doh_host = doh_url
            .host_str()
            .ok_or_else(|| CustomDnsFailure::Transport(format!("DoH URL `{doh_url}` missing host")))?;
        let use_tls = match doh_url.scheme() {
            "https" => true,
            "http" => false,
            other => {
                return Err(CustomDnsFailure::Transport(format!(
                    "Unsupported DoH URL scheme `{other}`"
                )));
            }
        };
        let port = doh_url
            .port_or_known_default()
            .unwrap_or(if use_tls { 443 } else { 80 });
        let mut path_and_query = if doh_url.path().is_empty() {
            "/dns-query".to_string()
        } else {
            doh_url.path().to_string()
        };
        if let Some(q) = doh_url.query() {
            path_and_query.push('?');
            path_and_query.push_str(q);
        }

        // Resolve bootstrap IPs for the DoH endpoint itself (from `bootstrap_ips`, IP literal, `/etc/hosts`, or OS DNS).
        let mut target_ips: Vec<IpAddr> = bootstrap_ips
            .iter()
            .filter_map(|s| s.trim().parse::<IpAddr>().ok())
            .collect();
        if target_ips.is_empty() {
            if let Ok(ip) = doh_host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
                target_ips.push(ip);
            } else {
                target_ips = lookup_hosts_file(doh_host);
                if target_ips.is_empty() {
                    target_ips = resolve_via_system(doh_host, timeout).await.map_err(|e| {
                        CustomDnsFailure::Transport(format!("Failed to bootstrap DoH host `{doh_host}`: {}", e.message))
                    })?;
                }
            }
        }

        // First try `hickory-resolver` HTTP/2 DoH when speaking `https://` on standard or custom port if supported;
        // also support RFC 8484 HTTP/1.1 `POST application/dns-message` over our bound `AdapterMonitor` + `TlsBundle`
        // so both HTTP/2 public DoH providers and HTTP/1.1 DoH responders (including `DownloadLab` and bound adapters) succeed!
        if use_tls {
            let mut ns_configs = Vec::new();
            for &ip in &target_ips {
                if let Ok(bind_addr) = self
                    .adapter_monitor
                    .source_bind_addr_for(ip.is_ipv6(), override_interface)
                {
                    let mut conn = ConnectionConfig::https(
                        Arc::from(doh_host.trim_start_matches('[').trim_end_matches(']')),
                        Some(Arc::from(path_and_query.as_str())),
                    );
                    conn.port = port;
                    conn.bind_addr = bind_addr;
                    ns_configs.push(NameServerConfig::new(ip, true, vec![conn]));
                }
            }
            if !ns_configs.is_empty() {
                let mut opts = ResolverOpts::default();
                opts.timeout = timeout.min(Duration::from_secs(4));
                opts.attempts = 1;
                opts.use_hosts_file = ResolveHosts::Never;
                opts.ip_strategy = LookupIpStrategy::Ipv4AndIpv6;

                let resolver = Resolver::builder_with_config(
                    ResolverConfig::from_name_servers(ns_configs),
                    TokioRuntimeProvider::default(),
                )
                .with_options(opts)
                .with_tls_config((*self.tls_bundle.client_config).clone())
                .build()
                .map_err(|e| CustomDnsFailure::Transport(format!("Could not set up the DoH resolver: {e}")))?;

                let fqdn = format!("{}.", host.trim_end_matches('.'));
                match tokio::time::timeout(timeout, resolver.lookup_ip(fqdn)).await {
                    Ok(Ok(lookup)) => return Ok((lookup.iter().collect(), false)),
                    Ok(Err(err)) if err.is_nx_domain() || err.is_no_records_found() => {
                        return Err(CustomDnsFailure::Negative(format!(
                            "DoH server reported `{host}` does not exist"
                        )));
                    }
                    _ => {
                        // Fall through to RFC 8484 HTTP/1.1 wire-format POST (e.g. HTTP/1.1-only DoH server or TLS diagnostic).
                    }
                }
            }
        }

        self.resolve_doh_http1_rfc8484(
            doh_host,
            port,
            &path_and_query,
            use_tls,
            &target_ips,
            host,
            override_interface,
            timeout,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn resolve_doh_http1_rfc8484(
        &self,
        doh_host: &str,
        port: u16,
        path_and_query: &str,
        use_tls: bool,
        target_ips: &[IpAddr],
        query_host: &str,
        override_interface: Option<&str>,
        timeout: Duration,
    ) -> Result<(Vec<IpAddr>, bool), CustomDnsFailure> {
        let mut last_err = "DoH server unreachable".to_string();
        for &ip in target_ips {
            let sock_addr = SocketAddr::new(ip, port);
            let tcp = match self
                .adapter_monitor
                .connect_tcp(sock_addr, override_interface, timeout)
                .await
            {
                Ok(s) => s,
                Err(err) => {
                    if err.kind == zendia_download_protocol::DownloadErrorKind::AdapterDisconnected {
                        return Err(CustomDnsFailure::Fatal(err));
                    }
                    last_err = err.message;
                    continue;
                }
            };

            let mut results = Vec::new();
            let mut saw_nxdomain = false;
            if use_tls {
                let mut tls_stream = match self.tls_bundle.upgrade_tls(doh_host, tcp, timeout).await {
                    Ok(s) => s,
                    Err(tls_err) => return Err(CustomDnsFailure::Fatal(tls_err)),
                };
                for qtype in [RecordType::A, RecordType::AAAA] {
                    match send_rfc8484_post(
                        &mut tls_stream,
                        doh_host,
                        port,
                        path_and_query,
                        query_host,
                        qtype,
                        timeout,
                    )
                    .await
                    {
                        Ok((ips, nx)) => {
                            saw_nxdomain |= nx;
                            for found in ips {
                                if !results.contains(&found) {
                                    results.push(found);
                                }
                            }
                        }
                        Err(e) => last_err = e,
                    }
                }
            } else {
                let mut plain_stream = tcp;
                for qtype in [RecordType::A, RecordType::AAAA] {
                    match send_rfc8484_post(
                        &mut plain_stream,
                        doh_host,
                        port,
                        path_and_query,
                        query_host,
                        qtype,
                        timeout,
                    )
                    .await
                    {
                        Ok((ips, nx)) => {
                            saw_nxdomain |= nx;
                            for found in ips {
                                if !results.contains(&found) {
                                    results.push(found);
                                }
                            }
                        }
                        Err(e) => last_err = e,
                    }
                }
            }

            if !results.is_empty() {
                return Ok((results, false));
            }
            if saw_nxdomain {
                return Err(CustomDnsFailure::Negative(format!(
                    "DoH server reported `{query_host}` does not exist (NXDOMAIN)"
                )));
            }
        }
        Err(CustomDnsFailure::Transport(format!(
            "DoH lookup for `{query_host}` failed: {last_err}"
        )))
    }
}

enum CustomDnsFailure {
    Negative(String),
    Transport(String),
    Fatal(EngineError),
}

async fn send_rfc8484_post<S>(
    stream: &mut S,
    doh_host: &str,
    port: u16,
    path_and_query: &str,
    query_host: &str,
    qtype: RecordType,
    timeout: Duration,
) -> Result<(Vec<IpAddr>, bool), String>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    let name = Name::from_str(&format!("{}.", query_host.trim_end_matches('.')))
        .map_err(|e| format!("invalid query domain `{query_host}`: {e}"))?;
    let mut msg = Message::new(0, MessageType::Query, OpCode::Query);
    msg.metadata.recursion_desired = true;
    msg.add_query(Query::query(name, qtype));
    let wire_req = msg.to_bytes().map_err(|e| format!("encode DNS query: {e}"))?;

    let host_hdr = if doh_host.contains(':') && !doh_host.starts_with('[') {
        format!("[{doh_host}]:{port}")
    } else {
        format!("{doh_host}:{port}")
    };
    let req_head = format!(
        "POST {path_and_query} HTTP/1.1\r\nHost: {host_hdr}\r\nContent-Type: application/dns-message\r\nAccept: application/dns-message\r\nContent-Length: {}\r\nConnection: keep-alive\r\n\r\n",
        wire_req.len()
    );

    tokio::time::timeout(timeout, async {
        stream.write_all(req_head.as_bytes()).await.map_err(|e| e.to_string())?;
        stream.write_all(&wire_req).await.map_err(|e| e.to_string())?;
        stream.flush().await.map_err(|e| e.to_string())?;

        let mut buf = Vec::with_capacity(2048);
        let head_end = loop {
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            if buf.len() > 16_384 {
                return Err("DoH response header too large".to_string());
            }
            let mut tmp = [0u8; 1024];
            let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("DoH connection closed before headers".to_string());
            }
            buf.extend_from_slice(&tmp[..n]);
        };

        let head_str = String::from_utf8_lossy(&buf[..head_end]);
        let mut lines = head_str.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let status: u16 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if status != 200 {
            return Err(format!("DoH HTTP {status}"));
        }
        let mut content_len = 0usize;
        for line in lines {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
        let body_start = head_end + 4;
        while buf.len() < body_start + content_len {
            let mut tmp = [0u8; 1024];
            let n = stream.read(&mut tmp).await.map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
        }
        let body = &buf[body_start..buf.len().min(body_start + content_len)];
        let parsed = Message::from_bytes(body).map_err(|e| format!("invalid DoH DNS message: {e}"))?;
        let is_nx = parsed.metadata.response_code == ResponseCode::NXDomain;
        let mut ips = Vec::new();
        for answer in &parsed.answers {
            if let Some(ip) = answer.data.ip_addr()
                && !ips.contains(&ip)
            {
                ips.push(ip);
            }
        }
        Ok((ips, is_nx))
    })
    .await
    .map_err(|_| "DoH HTTP request timed out".to_string())?
}

async fn resolve_via_system(host: &str, timeout: Duration) -> Result<Vec<IpAddr>, EngineError> {
    let addrs = match tokio::time::timeout(timeout, tokio::net::lookup_host((host, 0))).await {
        Ok(Ok(iter)) => iter.map(|sa| sa.ip()).collect::<Vec<_>>(),
        Ok(Err(err)) => return Err(EngineError::dns(format!("DNS lookup failed for `{host}`: {err}"))),
        Err(_) => return Err(EngineError::timeout(format!("DNS lookup timed out for `{host}`"))),
    };
    let mut dedup = Vec::with_capacity(addrs.len());
    for ip in addrs {
        if !dedup.contains(&ip) {
            dedup.push(ip);
        }
    }
    if dedup.is_empty() {
        return Err(EngineError::dns(format!("No addresses resolved for `{host}`")));
    }
    Ok(dedup)
}

fn filter_ips_for_adapter(
    ips: Vec<IpAddr>,
    bound_adapter: Option<&zendia_download_protocol::NetworkAdapterInfo>,
    host: &str,
) -> Result<Vec<IpAddr>, EngineError> {
    let Some(adapter) = bound_adapter else {
        return Ok(ips);
    };
    let has_v4 = !adapter.ipv4.is_empty();
    let has_v6 = !adapter.ipv6.is_empty();
    let filtered: Vec<IpAddr> = ips
        .into_iter()
        .filter(|ip| {
            if ip.is_loopback() && !adapter.is_loopback {
                true
            } else if ip.is_ipv4() {
                has_v4
            } else {
                has_v6
            }
        })
        .collect();
    if filtered.is_empty() {
        return Err(EngineError::new(
            zendia_download_protocol::DownloadErrorKind::AdapterDisconnected,
            format!(
                "Host `{host}` only resolved to address families unavailable on bound adapter `{}`",
                adapter.name
            ),
            false,
        ));
    }
    Ok(filtered)
}

fn expand_preset(preset: &DnsProviderPreset) -> (Vec<IpAddr>, String, String) {
    match preset {
        DnsProviderPreset::Cloudflare => (
            vec![
                IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
                IpAddr::V4(Ipv4Addr::new(1, 0, 0, 1)),
                IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
                IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1001)),
            ],
            "cloudflare-dns.com".to_string(),
            "https://cloudflare-dns.com/dns-query".to_string(),
        ),
        DnsProviderPreset::Google => (
            vec![
                IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
                IpAddr::V4(Ipv4Addr::new(8, 8, 4, 4)),
                IpAddr::V6(Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8888)),
                IpAddr::V6(Ipv6Addr::new(0x2001, 0x4860, 0x4860, 0, 0, 0, 0, 0x8844)),
            ],
            "dns.google".to_string(),
            "https://dns.google/dns-query".to_string(),
        ),
        DnsProviderPreset::Quad9 => (
            vec![
                IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)),
                IpAddr::V4(Ipv4Addr::new(149, 112, 112, 112)),
                IpAddr::V6(Ipv6Addr::new(0x2620, 0x00fe, 0, 0, 0, 0, 0, 0x00fe)),
                IpAddr::V6(Ipv6Addr::new(0x2620, 0x00fe, 0, 0, 0, 0, 0, 0x0009)),
            ],
            "dns.quad9.net".to_string(),
            "https://dns.quad9.net/dns-query".to_string(),
        ),
        DnsProviderPreset::AdGuard => (
            vec![
                IpAddr::V4(Ipv4Addr::new(94, 140, 14, 14)),
                IpAddr::V4(Ipv4Addr::new(94, 140, 15, 15)),
                IpAddr::V6(Ipv6Addr::new(0x2a10, 0x50c0, 0, 0, 0, 0, 0x0ad1, 0x00ff)),
                IpAddr::V6(Ipv6Addr::new(0x2a10, 0x50c0, 0, 0, 0, 0, 0x0ad2, 0x00ff)),
            ],
            "dns.adguard-dns.com".to_string(),
            "https://dns.adguard-dns.com/dns-query".to_string(),
        ),
        DnsProviderPreset::NextDns { config_id } => {
            let clean_id = config_id
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
                .collect::<String>();
            let (tls_name, doh_url) = if clean_id.is_empty() {
                (
                    "dns.nextdns.io".to_string(),
                    "https://dns.nextdns.io/dns-query".to_string(),
                )
            } else {
                (
                    format!("{clean_id}.dns.nextdns.io"),
                    format!("https://dns.nextdns.io/{clean_id}"),
                )
            };
            (
                vec![
                    IpAddr::V4(Ipv4Addr::new(45, 90, 28, 0)),
                    IpAddr::V4(Ipv4Addr::new(45, 90, 30, 0)),
                    IpAddr::V6(Ipv6Addr::new(0x2a07, 0xa8c0, 0, 0, 0, 0, 0, 0)),
                    IpAddr::V6(Ipv6Addr::new(0x2a07, 0xa8c1, 0, 0, 0, 0, 0, 0)),
                ],
                tls_name,
                doh_url,
            )
        }
    }
}

fn parse_server_ip_port(raw: &str, default_port: u16) -> Option<(IpAddr, u16)> {
    if let Ok(sa) = raw.parse::<SocketAddr>() {
        return Some((sa.ip(), sa.port()));
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Some((ip, default_port));
    }
    None
}

/// Races ordered candidate addresses using RFC 8305 Happy Eyeballs (`250 ms` stagger between candidates), recording
/// failed or stalled addresses in `dead_cache` so subsequent worker connections skip dead IPs immediately.
pub async fn happy_eyeballs_connect(
    ips: Vec<IpAddr>,
    port: u16,
    prefer_ipv4: Option<bool>,
    adapter_monitor: &AdapterMonitor,
    dead_cache: &DeadAddressCache,
    override_interface: Option<&str>,
    connect_timeout: Duration,
) -> Result<(TcpStream, IpAddr), EngineError> {
    let (ordered, healthy_count) = dead_cache.order_addresses(ips, prefer_ipv4);
    if ordered.is_empty() {
        return Err(EngineError::dns("no candidate IP addresses to connect"));
    }

    // Fast single-address path.
    if ordered.len() == 1 {
        let ip = ordered[0];
        match adapter_monitor
            .connect_tcp(SocketAddr::new(ip, port), override_interface, connect_timeout)
            .await
        {
            Ok(stream) => {
                dead_cache.mark_alive(ip);
                return Ok((stream, ip));
            }
            Err(err) => {
                if err.kind != zendia_download_protocol::DownloadErrorKind::AdapterDisconnected {
                    dead_cache.mark_dead(ip);
                }
                return Err(err);
            }
        }
    }

    // Race healthy candidates first with 250 ms Happy Eyeballs stagger; only try already-marked-dead candidates if all
    // healthy candidates fail.
    let first_batch_len = if healthy_count > 0 {
        healthy_count
    } else {
        ordered.len()
    };
    let first_err = match race_staggered_batch(
        &ordered[..first_batch_len],
        port,
        adapter_monitor,
        dead_cache,
        override_interface,
        connect_timeout,
    )
    .await
    {
        Ok(ok) => return Ok(ok),
        Err(err) => err,
    };

    if first_batch_len < ordered.len() {
        return race_staggered_batch(
            &ordered[first_batch_len..],
            port,
            adapter_monitor,
            dead_cache,
            override_interface,
            connect_timeout,
        )
        .await;
    }

    // Every address was tried: the error of those attempts (not a fresh dial of the first address, which on a
    // machine without IPv6 would only say that IPv6 is unreachable).
    Err(first_err)
}

async fn race_staggered_batch(
    batch: &[IpAddr],
    port: u16,
    adapter_monitor: &AdapterMonitor,
    dead_cache: &DeadAddressCache,
    override_interface: Option<&str>,
    connect_timeout: Duration,
) -> Result<(TcpStream, IpAddr), EngineError> {
    let mut set = tokio::task::JoinSet::new();
    let mut stalled_candidates: Vec<IpAddr> = Vec::new();
    let mut last_err: Option<EngineError> = None;

    let spawn_candidate = |set: &mut tokio::task::JoinSet<(IpAddr, Result<TcpStream, EngineError>)>, ip: IpAddr| {
        let mon = adapter_monitor.clone();
        let iface = override_interface.map(ToString::to_string);
        set.spawn(async move {
            let res = mon
                .connect_tcp(SocketAddr::new(ip, port), iface.as_deref(), connect_timeout)
                .await;
            (ip, res)
        });
    };

    let first_ip = batch[0];
    spawn_candidate(&mut set, first_ip);
    let mut next_idx = 1usize;

    loop {
        if next_idx < batch.len() {
            tokio::select! {
                joined = set.join_next() => {
                    match joined {
                        Some(Ok((ip, Ok(stream)))) => {
                            for stalled in stalled_candidates {
                                if stalled != ip {
                                    dead_cache.mark_dead(stalled);
                                }
                            }
                            dead_cache.mark_alive(ip);
                            set.abort_all();
                            return Ok((stream, ip));
                        }
                        Some(Ok((ip, Err(err)))) => {
                            if err.kind == zendia_download_protocol::DownloadErrorKind::AdapterDisconnected {
                                set.abort_all();
                                return Err(err);
                            }
                            dead_cache.mark_dead(ip);
                            last_err = Some(err);
                            spawn_candidate(&mut set, batch[next_idx]);
                            next_idx += 1;
                        }
                        Some(Err(_)) | None => {
                            spawn_candidate(&mut set, batch[next_idx]);
                            next_idx += 1;
                        }
                    }
                }
                _ = tokio::time::sleep(HAPPY_EYEBALLS_DELAY) => {
                    // Previous candidate did not answer within 250ms; remember it if a later candidate wins!
                    stalled_candidates.push(batch[next_idx - 1]);
                    spawn_candidate(&mut set, batch[next_idx]);
                    next_idx += 1;
                }
            }
        } else {
            match set.join_next().await {
                Some(Ok((ip, Ok(stream)))) => {
                    for stalled in stalled_candidates {
                        if stalled != ip {
                            dead_cache.mark_dead(stalled);
                        }
                    }
                    dead_cache.mark_alive(ip);
                    set.abort_all();
                    return Ok((stream, ip));
                }
                Some(Ok((ip, Err(err)))) => {
                    if err.kind == zendia_download_protocol::DownloadErrorKind::AdapterDisconnected {
                        set.abort_all();
                        return Err(err);
                    }
                    dead_cache.mark_dead(ip);
                    last_err = Some(err);
                }
                Some(Err(_)) => {}
                None => {
                    return Err(last_err.unwrap_or_else(|| EngineError::network("all candidate addresses failed")));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interleaves_dual_stack_and_deprioritizes_dead_addresses() {
        let cache = DeadAddressCache::new(Duration::from_secs(60));
        let v6_dead: IpAddr = "2001:db8::1".parse().unwrap();
        let v4_good: IpAddr = "203.0.113.10".parse().unwrap();
        let v6_good: IpAddr = "2001:db8::2".parse().unwrap();

        let (initial, healthy_cnt) = cache.order_addresses(vec![v6_dead, v6_good, v4_good], None);
        assert_eq!(healthy_cnt, 3);
        assert_eq!(initial, vec![v6_dead, v4_good, v6_good]);

        cache.mark_dead(v6_dead);
        let (after, healthy_after) = cache.order_addresses(vec![v6_dead, v6_good, v4_good], None);
        assert_eq!(healthy_after, 2);
        // Healthy v6_good and v4_good come first; dead v6_dead is pushed to the end!
        assert_eq!(after, vec![v6_good, v4_good, v6_dead]);
    }

    #[test]
    fn identifies_local_names_that_stay_on_system_dns() {
        assert!(is_local_or_hosts_only_name("localhost"));
        assert!(is_local_or_hosts_only_name("api.localhost"));
        assert!(is_local_or_hosts_only_name("intranet"));
        assert!(is_local_or_hosts_only_name("nas.local"));
        assert!(is_local_or_hosts_only_name("router.home.arpa"));
        assert!(is_local_or_hosts_only_name("svc.internal"));
        assert!(!is_local_or_hosts_only_name("github.com"));
        assert!(!is_local_or_hosts_only_name("releases.zendia.org"));
    }
}
