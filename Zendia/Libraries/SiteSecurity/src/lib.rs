// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The TLS details Page Info's Security tab and the identity popup show for a site: protocol, cipher suite and key
//! size, who verified the certificate, Certificate Transparency, and the certificate chain for "View Certificate".
//!
//! The engine does not report the TLS state of a page's connection (`SitePanelParity.md`, SP-63), so this makes its
//! own handshake to the same host and port with the system's roots. The server answers it as it answered the page.
//! Verification is recorded, not enforced, so a broken setup can still be described. Answers are cached per host and
//! port for the process.

pub mod fetch;

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

/// What the handshake told about one certificate of the chain, for "View Certificate".
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CertificateSummary {
    pub subject: Vec<(String, String)>,
    pub issuer: Vec<(String, String)>,
    pub not_before_unix: i64,
    pub not_after_unix: i64,
    pub subject_alt_names: Vec<String>,
    pub public_key_algorithm: String,
    pub public_key_bits: usize,
    pub serial_number: String,
    pub signature_algorithm: String,
    pub version: u32,
    pub sha256_fingerprint: String,
    pub sha1_fingerprint: String,
}

impl CertificateSummary {
    fn attribute<'a>(list: &'a [(String, String)], name: &str) -> Option<&'a str> {
        list.iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn subject_common_name(&self) -> Option<&str> {
        Self::attribute(&self.subject, "Common Name")
    }

    pub fn subject_organization(&self) -> Option<&str> {
        Self::attribute(&self.subject, "Organization")
    }

    pub fn issuer_common_name(&self) -> Option<&str> {
        Self::attribute(&self.issuer, "Common Name")
    }

    pub fn issuer_organization(&self) -> Option<&str> {
        Self::attribute(&self.issuer, "Organization")
    }

    /// The issuer as one line, as Firefox's `issuerName` ("CN=…,O=…,C=…").
    pub fn issuer_name(&self) -> String {
        self.issuer
            .iter()
            .map(|(key, value)| format!("{}={value}", short_attribute_name(key)))
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// A site's TLS connection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsDetails {
    /// "TLS 1.3", "TLS 1.2".
    pub protocol: String,
    /// The IANA name, as Firefox shows it ("TLS_AES_128_GCM_SHA256").
    pub cipher_suite: String,
    /// The symmetric key size ("128 bit keys").
    pub key_bits: u32,
    /// Whether the chain verifies against the system's roots for this host.
    pub verified: bool,
    pub verify_error: Option<String>,
    /// At least two embedded signed certificate timestamps (Firefox's "Compliant").
    pub certificate_transparency: bool,
    /// The server's chain, leaf first.
    pub chain: Vec<CertificateSummary>,
}

impl TlsDetails {
    pub fn leaf(&self) -> Option<&CertificateSummary> {
        self.chain.first()
    }

    /// "Verified by": the issuer's organisation, else its common name, else its full name (Firefox's
    /// `cAName || issuerCommonName || issuerName`).
    pub fn verifier(&self) -> Option<String> {
        let leaf = self.leaf()?;
        leaf.issuer_organization()
            .or(leaf.issuer_common_name())
            .map(str::to_string)
            .or_else(|| Some(leaf.issuer_name()).filter(|name| !name.is_empty()))
    }
}

type Cache = Mutex<HashMap<(String, u16), Arc<Result<TlsDetails, String>>>>;

fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The cached answer for `host:port`, if a probe finished.
pub fn cached(host: &str, port: u16) -> Option<Arc<Result<TlsDetails, String>>> {
    cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&(host.to_ascii_lowercase(), port))
        .cloned()
}

/// The TLS details of `host:port`, from the cache or a new handshake (blocking; call it off the UI thread).
pub fn details(host: &str, port: u16) -> Arc<Result<TlsDetails, String>> {
    if let Some(answer) = cached(host, port) {
        return answer;
    }
    let answer = Arc::new(probe(host, port, Duration::from_secs(6)));
    cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert((host.to_ascii_lowercase(), port), Arc::clone(&answer));
    answer
}

/// The host and port of an `https:` or `wss:` URL, the only ones with TLS details.
pub fn https_host_port(url: &str) -> Option<(String, u16)> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "https" | "wss" => 443,
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let authority = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (host, after) = bracketed.split_once(']')?;
        let port = after.strip_prefix(':').and_then(|port| port.parse().ok());
        (host.to_string(), port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        (host.to_string(), port.parse().ok())
    } else {
        (authority.to_string(), None)
    };
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), port.unwrap_or(default_port)))
}

#[derive(Debug)]
struct RecordingVerifier {
    inner: Arc<rustls::client::WebPkiServerVerifier>,
    outcome: Mutex<Option<Result<(), String>>>,
}

impl ServerCertVerifier for RecordingVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let result = self
            .inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            .map(|_| ())
            .map_err(|error| error.to_string());
        *self.outcome.lock().unwrap_or_else(|error| error.into_inner()) = Some(result);
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

pub(crate) fn root_store() -> Arc<rustls::RootCertStore> {
    static ROOTS: OnceLock<Arc<rustls::RootCertStore>> = OnceLock::new();
    Arc::clone(ROOTS.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        // On Windows, also ingest the bundled Mozilla CA store (`../share/Lagom/cacert.pem`) so
        // newer roots not yet cached by WinHTTP CTL verify reliably for Widevine Omaha & CDN fetches.
        #[cfg(target_os = "windows")]
        if let Ok(exe) = std::env::current_exe()
            && let Some(prefix) = exe.parent().and_then(std::path::Path::parent)
        {
            let cacert = prefix.join("share").join("Lagom").join("cacert.pem");
            if let Ok(pem) = std::fs::read_to_string(&cacert) {
                for der in parse_pem_certificates(&pem) {
                    let _ = roots.add(CertificateDer::from(der));
                }
            }
        }
        Arc::new(roots)
    }))
}

#[cfg(any(target_os = "windows", test))]
fn parse_pem_certificates(pem: &str) -> Vec<Vec<u8>> {
    const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
    const END: &str = "-----END CERTIFICATE-----";
    let mut certs = Vec::new();
    let mut rest = pem;
    while let Some(start) = rest.find(BEGIN) {
        let after_begin = &rest[start + BEGIN.len()..];
        let Some(end) = after_begin.find(END) else {
            break;
        };
        let b64 = &after_begin[..end];
        if let Ok(der) = fetch::decode_base64_bytes(b64)
            && !der.is_empty()
        {
            certs.push(der);
        }
        rest = &after_begin[end + END.len()..];
    }
    certs
}

fn probe(host: &str, port: u16, timeout: Duration) -> Result<TlsDetails, String> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let inner = rustls::client::WebPkiServerVerifier::builder_with_provider(root_store(), Arc::clone(&provider))
        .build()
        .map_err(|error| error.to_string())?;
    let verifier = Arc::new(RecordingVerifier {
        inner,
        outcome: Mutex::new(None),
    });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .dangerous()
        .with_custom_certificate_verifier(Arc::clone(&verifier) as Arc<dyn ServerCertVerifier>)
        .with_no_client_auth();
    let server_name = ServerName::try_from(host.to_string()).map_err(|error| error.to_string())?;
    let mut connection =
        rustls::ClientConnection::new(Arc::new(config), server_name).map_err(|error| error.to_string())?;

    let address = (host, port)
        .to_socket_addrs()
        .map_err(|error| format!("resolve {host}: {error}"))?
        .next()
        .ok_or_else(|| format!("resolve {host}: no address"))?;
    let mut socket = TcpStream::connect_timeout(&address, timeout).map_err(|error| error.to_string())?;
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    socket
        .set_write_timeout(Some(timeout))
        .map_err(|error| error.to_string())?;
    while connection.is_handshaking() {
        connection.complete_io(&mut socket).map_err(|error| error.to_string())?;
    }
    // Say goodbye politely; the answer does not depend on it.
    connection.send_close_notify();
    let _ = connection.complete_io(&mut socket);
    let _ = socket.flush();
    let _ = socket.read(&mut [0u8; 1]);

    let suite = connection
        .negotiated_cipher_suite()
        .ok_or_else(|| "no cipher suite was negotiated".to_string())?;
    let protocol = match connection.protocol_version() {
        Some(rustls::ProtocolVersion::TLSv1_3) => "TLS 1.3".to_string(),
        Some(rustls::ProtocolVersion::TLSv1_2) => "TLS 1.2".to_string(),
        Some(other) => format!("{other:?}"),
        None => String::new(),
    };
    let cipher_suite = iana_cipher_name(&format!("{:?}", suite.suite()));
    let key_bits = key_bits_of(&cipher_suite);
    let chain: Vec<CertificateSummary> = connection
        .peer_certificates()
        .unwrap_or_default()
        .iter()
        .filter_map(|der| summarize(der.as_ref()))
        .collect();
    let certificate_transparency = connection
        .peer_certificates()
        .and_then(|certs| certs.first())
        .is_some_and(|leaf| embedded_sct_count(leaf.as_ref()) >= 2);
    let outcome = verifier
        .outcome
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let (verified, verify_error) = match outcome {
        Some(Ok(())) => (true, None),
        Some(Err(error)) => (false, Some(error)),
        None => (false, Some("the certificate was not checked".to_string())),
    };
    Ok(TlsDetails {
        protocol,
        cipher_suite,
        key_bits,
        verified,
        verify_error,
        certificate_transparency,
        chain,
    })
}

/// rustls names TLS 1.3 suites `TLS13_…`; Firefox shows the IANA names (`TLS_AES_128_GCM_SHA256`).
fn iana_cipher_name(rustls_name: &str) -> String {
    match rustls_name.strip_prefix("TLS13_") {
        Some(rest) => format!("TLS_{rest}"),
        None => rustls_name.to_string(),
    }
}

fn key_bits_of(cipher: &str) -> u32 {
    if cipher.contains("AES_256") || cipher.contains("CHACHA20") {
        256
    } else if cipher.contains("AES_128") {
        128
    } else {
        0
    }
}

fn short_attribute_name(name: &str) -> &str {
    match name {
        "Common Name" => "CN",
        "Organization" => "O",
        "Organizational Unit" => "OU",
        "Country" => "C",
        "State/Province" => "ST",
        "Locality" => "L",
        other => other,
    }
}

fn attributes(name: &x509_parser::x509::X509Name<'_>) -> Vec<(String, String)> {
    use x509_parser::oid_registry as oids;
    let mut list = Vec::new();
    for attribute in name.iter_attributes() {
        let label = match attribute.attr_type() {
            oid if *oid == oids::OID_X509_COMMON_NAME => "Common Name",
            oid if *oid == oids::OID_X509_ORGANIZATION_NAME => "Organization",
            oid if *oid == oids::OID_X509_ORGANIZATIONAL_UNIT => "Organizational Unit",
            oid if *oid == oids::OID_X509_COUNTRY_NAME => "Country",
            oid if *oid == oids::OID_X509_STATE_OR_PROVINCE_NAME => "State/Province",
            oid if *oid == oids::OID_X509_LOCALITY_NAME => "Locality",
            _ => continue,
        };
        if let Ok(value) = attribute.as_str() {
            list.push((label.to_string(), value.to_string()));
        }
    }
    list
}

fn hex_colons(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

fn summarize(der: &[u8]) -> Option<CertificateSummary> {
    use x509_parser::extensions::{GeneralName, ParsedExtension};
    use x509_parser::prelude::FromDer;
    let (_, cert) = x509_parser::certificate::X509Certificate::from_der(der).ok()?;
    let mut subject_alt_names = Vec::new();
    for extension in cert.extensions() {
        if let ParsedExtension::SubjectAlternativeName(names) = extension.parsed_extension() {
            for name in &names.general_names {
                match name {
                    GeneralName::DNSName(dns) => subject_alt_names.push(format!("DNS Name: {dns}")),
                    GeneralName::IPAddress(ip) => subject_alt_names.push(format!("IP Address: {}", hex_colons(ip))),
                    _ => {}
                }
            }
        }
    }
    let key = cert.public_key();
    let (public_key_algorithm, public_key_bits) = match key.parsed() {
        Ok(x509_parser::public_key::PublicKey::RSA(rsa)) => ("RSA".to_string(), rsa.key_size()),
        Ok(x509_parser::public_key::PublicKey::EC(point)) => ("Elliptic Curve".to_string(), point.key_size()),
        _ => (format!("{}", key.algorithm.algorithm), 0),
    };
    let signature_algorithm = x509_parser::oid_registry::OidRegistry::default()
        .with_crypto()
        .with_x509()
        .get(&cert.signature_algorithm.algorithm)
        .map(|entry| entry.description().to_string())
        .unwrap_or_else(|| cert.signature_algorithm.algorithm.to_id_string());
    Some(CertificateSummary {
        subject: attributes(cert.subject()),
        issuer: attributes(cert.issuer()),
        not_before_unix: cert.validity().not_before.timestamp(),
        not_after_unix: cert.validity().not_after.timestamp(),
        subject_alt_names,
        public_key_algorithm,
        public_key_bits,
        serial_number: hex_colons(cert.raw_serial()),
        signature_algorithm,
        version: cert.version().0 + 1,
        sha256_fingerprint: hex_colons(ring::digest::digest(&ring::digest::SHA256, der).as_ref()),
        sha1_fingerprint: hex_colons(ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, der).as_ref()),
    })
}

fn embedded_sct_count(der: &[u8]) -> usize {
    use x509_parser::extensions::ParsedExtension;
    use x509_parser::prelude::FromDer;
    let Ok((_, cert)) = x509_parser::certificate::X509Certificate::from_der(der) else {
        return 0;
    };
    cert.extensions()
        .iter()
        .map(|extension| match extension.parsed_extension() {
            ParsedExtension::SCT(list) => list.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_host_and_port_of_https_urls() {
        assert_eq!(
            https_host_port("https://Example.com/a?b"),
            Some(("example.com".into(), 443))
        );
        assert_eq!(https_host_port("https://u:p@host:8443/"), Some(("host".into(), 8443)));
        assert_eq!(https_host_port("https://[::1]:9/"), Some(("::1".into(), 9)));
        assert_eq!(https_host_port("http://example.com/"), None);
    }

    #[test]
    fn names_cipher_suites_as_firefox() {
        assert_eq!(iana_cipher_name("TLS13_AES_128_GCM_SHA256"), "TLS_AES_128_GCM_SHA256");
        assert_eq!(
            iana_cipher_name("TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384"),
            "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384"
        );
        assert_eq!(key_bits_of("TLS_AES_128_GCM_SHA256"), 128);
        assert_eq!(key_bits_of("TLS_CHACHA20_POLY1305_SHA256"), 256);
    }

    #[test]
    fn parses_pem_certificate_bundle() {
        let pem = concat!(
            "# comment\n",
            "-----BEGIN CERTIFICATE-----\n",
            "AQID\n",
            "-----END CERTIFICATE-----\n",
            "-----BEGIN CERTIFICATE-----\n",
            "BAUG\n",
            "-----END CERTIFICATE-----\n",
        );
        assert_eq!(parse_pem_certificates(pem), vec![vec![1, 2, 3], vec![4, 5, 6]]);
    }
}
