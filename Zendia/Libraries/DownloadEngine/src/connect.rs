// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Outbound transport abstraction (`Connector`) and the full D2-net `SmartConnector` combining TLS roots + error
//! classification, custom DNS (TCP/DoT/DoH), Happy Eyeballs + dead-IP skip cache, network-adapter binding + VPN kill
//! switch, and HTTP/HTTPS/SOCKS4/SOCKS4a/SOCKS5/PAC proxy routing.

use crate::dns::{DeadAddressCache, DnsResolver};
use crate::error::EngineError;
use crate::net::AdapterMonitor;
use crate::proxy::{ProxyRouter, TargetScheme, dial_candidate};
use crate::tls::TlsBundle;
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec, NetworkConfigSpec, ProxySpec};

/// Bidirectional async byte stream returned by a [`Connector`].
pub trait AsyncStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncStream for T {}

/// Whether a transport connection negotiates TLS before protocol framing begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsMode {
    Plain,
    Tls,
}

/// Optional metadata when `ConnectedStream` is talking directly to a forward-only HTTP proxy without `CONNECT`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForwardHttpProxy {
    pub proxy_authorization: Option<String>,
}

/// Established TCP or TLS stream together with the answering remote IP address (used for D3 Geo-IP).
pub struct ConnectedStream {
    pub stream: Box<dyn AsyncStream>,
    pub remote_addr: Option<IpAddr>,
    pub http_proxy_forward: Option<ForwardHttpProxy>,
}

/// Pluggable connection dialer shared across probe, HTTP/1.1 workers, and FTP control/data workers.
pub trait Connector: Send + Sync {
    fn connect<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        tls: TlsMode,
    ) -> Pin<Box<dyn Future<Output = Result<ConnectedStream, EngineError>> + Send + 'a>>;

    /// Starts TLS on an already open stream to `host` (FTP's `AUTH TLS` and its protected data connections).
    fn upgrade_tls<'a>(&'a self, host: &'a str, stream: Box<dyn AsyncStream>) -> UpgradeFuture<'a> {
        Box::pin(async move {
            let tls = TlsBundle::shared_system_and_mozilla()
                .upgrade_tls(host, stream, Duration::from_secs(15))
                .await?;
            Ok(Box::new(tls) as Box<dyn AsyncStream>)
        })
    }
}

/// What [`Connector::upgrade_tls`] returns.
pub type UpgradeFuture<'a> = Pin<Box<dyn Future<Output = Result<Box<dyn AsyncStream>, EngineError>> + Send + 'a>>;

/// Full D2-net transport connector (`TokioRustlsConnector` is retained as a type alias / compatible constructor).
#[derive(Clone)]
pub struct SmartConnector {
    tls_bundle: TlsBundle,
    dns: DnsResolver,
    dead_cache: DeadAddressCache,
    adapter_monitor: AdapterMonitor,
    proxy_router: ProxyRouter,
    connect_timeout: Duration,
    override_proxy: Option<ProxySpec>,
    override_interface: Option<String>,
    prefer_ipv4: Option<bool>,
    is_ftp: bool,
}

/// Type alias preserving D0/D1 API compatibility while upgrading every default connector to the full D2-net stack.
pub type TokioRustlsConnector = SmartConnector;

impl Default for SmartConnector {
    fn default() -> Self {
        Self::new(Duration::from_secs(15))
    }
}

impl SmartConnector {
    pub fn new(connect_timeout: Duration) -> Self {
        let tls_bundle = TlsBundle::shared_system_and_mozilla();
        let adapter_monitor = AdapterMonitor::default();
        let dns = DnsResolver::new(Default::default(), tls_bundle.clone(), adapter_monitor.clone());
        let dead_cache = DeadAddressCache::default();
        let proxy_router = ProxyRouter::default();
        Self {
            tls_bundle,
            dns,
            dead_cache,
            adapter_monitor,
            proxy_router,
            connect_timeout,
            override_proxy: None,
            override_interface: None,
            prefer_ipv4: None,
            is_ftp: false,
        }
    }

    /// Builds a `SmartConnector` from shared D2-net subsystems (used by `DownloadServer` and `DownloadLab` tests).
    pub fn from_parts(
        tls_bundle: TlsBundle,
        dns: DnsResolver,
        dead_cache: DeadAddressCache,
        adapter_monitor: AdapterMonitor,
        proxy_router: ProxyRouter,
        connect_timeout: Duration,
    ) -> Self {
        Self {
            tls_bundle,
            dns,
            dead_cache,
            adapter_monitor,
            proxy_router,
            connect_timeout,
            override_proxy: None,
            override_interface: None,
            prefer_ipv4: None,
            is_ftp: false,
        }
    }

    /// Applies global [`NetworkConfigSpec`] updates live without losing the dead-IP or PAC caches.
    pub fn apply_network_config(&self, cfg: &NetworkConfigSpec) {
        self.adapter_monitor
            .set_binding(cfg.bound_interface.clone(), cfg.kill_switch);
        self.dns.set_config(cfg.dns.clone());
        self.proxy_router
            .set_config(cfg.proxy_mode.clone(), cfg.manual_proxy.clone());
    }

    /// An independent connector that uses `cfg` instead of the live settings (for Settings' "Test" buttons). It
    /// shares TLS roots and the adapter table but not the live DNS and proxy configuration.
    pub fn with_network_config(&self, cfg: &NetworkConfigSpec) -> Self {
        let mut c = self.clone();
        c.dns = self.dns.with_config(cfg.dns.clone());
        c.proxy_router = ProxyRouter::new(cfg.proxy_mode.clone(), cfg.manual_proxy.clone());
        c.override_interface = cfg.bound_interface.clone().filter(|s| !s.trim().is_empty());
        c
    }

    /// Returns a lightweight per-download clone honoring `spec.proxy`, `spec.network_adapter`, and FTP proxy rules.
    pub fn scoped_for_spec(&self, spec: &DownloadSpec, is_ftp: bool) -> Self {
        let mut c = self.clone();
        c.override_proxy = spec.proxy.clone();
        if let Some(ref iface) = spec.network_adapter
            && !iface.trim().is_empty()
        {
            c.override_interface = Some(iface.trim().to_string());
        }
        c.is_ftp = is_ftp;
        c
    }

    pub fn with_prefer_ipv4(&self, prefer_ipv4: Option<bool>) -> Self {
        let mut c = self.clone();
        c.prefer_ipv4 = prefer_ipv4;
        c
    }

    pub fn tls_bundle(&self) -> &TlsBundle {
        &self.tls_bundle
    }

    pub fn dns_resolver(&self) -> &DnsResolver {
        &self.dns
    }

    pub fn dead_address_cache(&self) -> &DeadAddressCache {
        &self.dead_cache
    }

    pub fn adapter_monitor(&self) -> &AdapterMonitor {
        &self.adapter_monitor
    }

    pub fn proxy_router(&self) -> &ProxyRouter {
        &self.proxy_router
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    pub fn uses_socks_for_host(&self, host: &str, tls: TlsMode) -> bool {
        let scheme = if self.is_ftp {
            TargetScheme::Ftp
        } else if tls == TlsMode::Tls {
            TargetScheme::Https
        } else {
            TargetScheme::Http
        };
        self.proxy_router
            .uses_socks_for(self.override_proxy.as_ref(), scheme, host)
    }
}

impl Connector for SmartConnector {
    fn upgrade_tls<'a>(&'a self, host: &'a str, stream: Box<dyn AsyncStream>) -> UpgradeFuture<'a> {
        Box::pin(async move {
            let tls = self.tls_bundle.upgrade_tls(host, stream, self.connect_timeout).await?;
            Ok(Box::new(tls) as Box<dyn AsyncStream>)
        })
    }

    fn connect<'a>(
        &'a self,
        host: &'a str,
        port: u16,
        tls: TlsMode,
    ) -> Pin<Box<dyn Future<Output = Result<ConnectedStream, EngineError>> + Send + 'a>> {
        Box::pin(async move {
            let trimmed_host = host.trim().trim_start_matches('[').trim_end_matches(']');
            let scheme = if self.is_ftp {
                TargetScheme::Ftp
            } else if tls == TlsMode::Tls {
                TargetScheme::Https
            } else {
                TargetScheme::Http
            };

            let candidates = self
                .proxy_router
                .candidates_for(
                    self.override_proxy.as_ref(),
                    scheme,
                    trimmed_host,
                    port,
                    &self.dns,
                    &self.dead_cache,
                    &self.adapter_monitor,
                    &self.tls_bundle,
                    self.override_interface.as_deref(),
                    self.connect_timeout,
                )
                .await?;

            let mut last_err: Option<EngineError> = None;
            let total_candidates = candidates.len();
            for (idx, candidate) in candidates.iter().enumerate() {
                match dial_candidate(
                    candidate,
                    trimmed_host,
                    port,
                    tls,
                    self.prefer_ipv4,
                    &self.dns,
                    &self.dead_cache,
                    &self.adapter_monitor,
                    &self.tls_bundle,
                    self.override_interface.as_deref(),
                    self.connect_timeout,
                )
                .await
                {
                    Ok(stream) => return Ok(stream),
                    Err(err) => {
                        // Never fail over past an explicit VPN kill-switch halt or certificate validation error or 407 auth failure!
                        let non_failover = matches!(
                            err.kind,
                            DownloadErrorKind::AdapterDisconnected
                                | DownloadErrorKind::TlsUntrustedIssuer
                                | DownloadErrorKind::TlsExpired
                                | DownloadErrorKind::TlsNameMismatch
                                | DownloadErrorKind::TlsNoSystemRoots
                                | DownloadErrorKind::Tls
                                | DownloadErrorKind::AuthRequired
                        );
                        if non_failover || idx + 1 >= total_candidates {
                            return Err(err);
                        }
                        last_err = Some(err);
                    }
                }
            }

            Err(last_err.unwrap_or_else(|| EngineError::network(format!("unable to connect to `{host}:{port}`"))))
        })
    }
}
