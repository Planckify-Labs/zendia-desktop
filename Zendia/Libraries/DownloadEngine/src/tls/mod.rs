// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! `rustls` (`ring` provider) certificate trust store and actionable TLS error classification.
//!
//! Combines native OS trust anchors (`rustls-native-certs`) with Ladybird's Mozilla CA bundle (`cacert.pem`), supports
//! extra root certificates for deterministic `DownloadLab` HTTPS/FTPS/DoH tests, and inspects `rustls::Error` chains so
//! certificate failures report whether the certificate is untrusted/self-signed, expired, mismatched for the server
//! name, or missing system CA roots altogether.

use crate::error::EngineError;
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{CertificateError, ClientConfig, Error as RustlsError, RootCertStore};
use std::error::Error as StdError;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;
use zendia_download_protocol::DownloadErrorKind;

/// Shared `rustls` client configuration together with the count of loaded root certificates.
#[derive(Clone)]
pub struct TlsBundle {
    pub client_config: Arc<ClientConfig>,
    connector: TlsConnector,
    pub root_count: usize,
}

impl Default for TlsBundle {
    fn default() -> Self {
        Self::shared_system_and_mozilla()
    }
}

impl TlsBundle {
    /// Returns the process-wide default `TlsBundle` combining OS native roots and Ladybird's Mozilla `cacert.pem`.
    pub fn shared_system_and_mozilla() -> Self {
        static SHARED: OnceLock<TlsBundle> = OnceLock::new();
        SHARED
            .get_or_init(|| Self::from_roots(load_system_and_mozilla_roots()))
            .clone()
    }

    /// Builds a `TlsBundle` trusting the system + Mozilla roots plus `extra_roots` (used in `DownloadLab` tests).
    pub fn with_extra_roots(extra_roots: Vec<CertificateDer<'static>>) -> Self {
        let mut roots = load_system_and_mozilla_roots();
        for cert in extra_roots {
            let _ = roots.add(cert);
        }
        Self::from_roots(roots)
    }

    /// Builds a `TlsBundle` trusting ONLY the supplied `roots` (including an empty `RootCertStore` to test
    /// `TlsNoSystemRoots` handling on minimal systems lacking `ca-certificates`).
    pub fn from_roots(roots: RootCertStore) -> Self {
        let root_count = roots.len();
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let client_config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring supports TLS 1.2 and TLS 1.3")
            .with_root_certificates(roots)
            .with_no_client_auth();
        let arc_cfg = Arc::new(client_config);
        Self {
            connector: TlsConnector::from(Arc::clone(&arc_cfg)),
            client_config: arc_cfg,
            root_count,
        }
    }

    /// Builds an intentionally empty root store (`0` CA roots) for verifying `TlsNoSystemRoots` diagnostics.
    pub fn empty_roots() -> Self {
        Self::from_roots(RootCertStore::empty())
    }

    /// Performs a client TLS handshake over `stream` for `host`, classifying certificate failures into specific
    /// [`DownloadErrorKind`] variants.
    pub async fn upgrade_tls<S>(&self, host: &str, stream: S, timeout: Duration) -> Result<TlsStream<S>, EngineError>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        if self.root_count == 0 {
            return Err(EngineError::new(
                DownloadErrorKind::TlsNoSystemRoots,
                format!(
                    "Cannot verify TLS certificate for `{host}`: no trusted CA certificates were found on this system (install the `ca-certificates` package)"
                ),
                false,
            ));
        }

        let clean_host = host.trim().trim_start_matches('[').trim_end_matches(']');
        let server_name = ServerName::try_from(clean_host.to_string())
            .map_err(|e| EngineError::tls(format!("Invalid TLS server name `{clean_host}`: {e}")))?;

        match tokio::time::timeout(timeout, self.connector.connect(server_name, stream)).await {
            Ok(Ok(tls_stream)) => Ok(tls_stream),
            Ok(Err(io_err)) => Err(classify_tls_io_error(clean_host, self.root_count, &io_err)),
            Err(_) => Err(EngineError::timeout(format!(
                "TLS handshake timed out for `{clean_host}`"
            ))),
        }
    }
}

/// Loads OS trust store certificates via `rustls-native-certs`, supplemented by Ladybird's bundled Mozilla `cacert.pem`.
pub fn load_system_and_mozilla_roots() -> RootCertStore {
    let mut roots = RootCertStore::empty();

    let native = rustls_native_certs::load_native_certs();
    for cert in native.certs {
        let _ = roots.add(cert);
    }

    if let Some(pem_path) = find_ladybird_cacert_pem()
        && let Ok(file) = File::open(pem_path)
    {
        let mut reader = BufReader::new(file);
        for cert in rustls_pemfile::certs(&mut reader).flatten() {
            let _ = roots.add(cert);
        }
    }

    roots
}

/// Parses PEM-encoded certificate bytes into `CertificateDer<'static>` items.
pub fn parse_pem_certificates(pem_bytes: &[u8]) -> Result<Vec<CertificateDer<'static>>, EngineError> {
    let mut reader = BufReader::new(pem_bytes);
    let mut out = Vec::new();
    for item in rustls_pemfile::certs(&mut reader) {
        let cert = item.map_err(|e| EngineError::tls(format!("invalid PEM certificate: {e}")))?;
        out.push(cert);
    }
    Ok(out)
}

fn find_ladybird_cacert_pem() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1) {
            candidates.push(ancestor.join("Base/res/ladybird/cacert.pem"));
            candidates.push(ancestor.join("share/Lagom/cacert.pem"));
        }
    }
    candidates.push(PathBuf::from("Base/res/ladybird/cacert.pem"));
    candidates.push(PathBuf::from("../Base/res/ladybird/cacert.pem"));
    candidates.into_iter().find(|p| Path::is_file(p))
}

/// Inspects an `io::Error` produced by `tokio_rustls` and maps certificate failures to actionable [`EngineError`]s.
pub fn classify_tls_io_error(host: &str, root_count: usize, io_err: &std::io::Error) -> EngineError {
    if root_count == 0 {
        return EngineError::new(
            DownloadErrorKind::TlsNoSystemRoots,
            format!(
                "Cannot verify TLS certificate for `{host}`: no trusted CA certificates were found on this system (install the `ca-certificates` package)"
            ),
            false,
        );
    }

    let mut cur: Option<&(dyn StdError + 'static)> = Some(io_err);
    while let Some(err) = cur {
        if let Some(rustls_err) = err.downcast_ref::<RustlsError>() {
            return classify_rustls_error(host, rustls_err);
        }
        cur = err.source();
    }

    // Fallback string inspection if an intermediate wrapper formatted `rustls::Error` into an opaque `io::Error`.
    let text = io_err.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("unknownissuer") || lower.contains("unknown issuer") || lower.contains("self-signed") {
        return EngineError::new(
            DownloadErrorKind::TlsUntrustedIssuer,
            format!(
                "Certificate for `{host}` is not trusted (self-signed or issued by an unknown certificate authority)"
            ),
            false,
        );
    }
    if lower.contains("notvalidforname")
        || lower.contains("not valid for name")
        || lower.contains("certificate not valid for")
    {
        return EngineError::new(
            DownloadErrorKind::TlsNameMismatch,
            format!("Certificate presented by `{host}` is only valid for another domain name"),
            false,
        );
    }
    if lower.contains("expired") || lower.contains("notvalidyet") || lower.contains("not valid yet") {
        return EngineError::new(
            DownloadErrorKind::TlsExpired,
            format!("Certificate for `{host}` has expired or is not yet valid"),
            false,
        );
    }

    EngineError::tls(format!("TLS handshake failed for `{host}`: {io_err}"))
}

/// Maps a concrete [`rustls::Error`] onto a user-actionable [`EngineError`].
pub fn classify_rustls_error(host: &str, err: &RustlsError) -> EngineError {
    match err {
        RustlsError::InvalidCertificate(cert_err) => match cert_err {
            CertificateError::UnknownIssuer | CertificateError::BadSignature => EngineError::new(
                DownloadErrorKind::TlsUntrustedIssuer,
                format!(
                    "Certificate for `{host}` is not trusted (self-signed or issued by an unknown certificate authority)"
                ),
                false,
            ),
            CertificateError::Expired
            | CertificateError::ExpiredContext { .. }
            | CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. } => EngineError::new(
                DownloadErrorKind::TlsExpired,
                format!("Certificate for `{host}` has expired or is not yet valid"),
                false,
            ),
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. } => EngineError::new(
                DownloadErrorKind::TlsNameMismatch,
                format!("Certificate presented by `{host}` does not match the server name"),
                false,
            ),
            other => EngineError::tls(format!("Invalid certificate for `{host}`: {other:?}")),
        },
        RustlsError::NoCertificatesPresented => {
            EngineError::tls(format!("Server `{host}` did not present a TLS certificate"))
        }
        other => EngineError::tls(format!("TLS error connecting to `{host}`: {other}")),
    }
}
