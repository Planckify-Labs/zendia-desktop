// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Network lab tests: FTP and FTPS through the segment planner, proxies (SOCKS4a, SOCKS5, HTTP CONNECT, HTTP
//! forwarding, PAC), DNS over HTTPS, and the adapter kill switch.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use zendia_download_engine::dns::{DeadAddressCache, DnsResolver};
use zendia_download_engine::net::AdapterMonitor;
use zendia_download_engine::proxy::ProxyRouter;
use zendia_download_engine::tls::TlsBundle;
use zendia_download_engine::{
    EngineOptions, FtpOptions, SmartConnector, TransferControl, TransferOutcome, probe_download, run_download,
};
use zendia_download_lab::ftp::{FtpFaults, FtpFile, FtpLabServer, FtpTls};
use zendia_download_lab::proxy::{LabProxy, LabProxyKind};
use zendia_download_lab::{LabServer, expected_virtual_bytes};
use zendia_download_protocol::{
    DnsConfigSpec, DnsMode, DownloadAuthSpec, DownloadErrorKind, DownloadSpec, ManualProxySpec, NetworkAdapterInfo,
    ProxyMode, ProxySpec, ServerToCore,
};

static COUNTER: AtomicUsize = AtomicUsize::new(1);

struct TestDir(PathBuf);

impl TestDir {
    fn new(label: &str) -> Self {
        let root = if Path::new("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = root.join(format!("zdl-d2-{label}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn folder(&self) -> String {
        self.0.to_string_lossy().to_string()
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A connector that trusts `extra_root` and uses `monitor`, with the given DNS and proxy settings.
fn connector(extra_root: Option<rustls_pki_types::CertificateDer<'static>>, monitor: AdapterMonitor) -> SmartConnector {
    let tls = match extra_root {
        Some(cert) => TlsBundle::with_extra_roots(vec![cert]),
        None => TlsBundle::shared_system_and_mozilla(),
    };
    let dns = DnsResolver::new(DnsConfigSpec::default(), tls.clone(), monitor.clone());
    SmartConnector::from_parts(
        tls,
        dns,
        DeadAddressCache::default(),
        monitor,
        ProxyRouter::default(),
        Duration::from_secs(5),
    )
}

fn options_for(connector: SmartConnector, spec: &DownloadSpec, ftp: FtpOptions) -> EngineOptions {
    let is_ftp = spec.url.starts_with("ftp");
    EngineOptions {
        connector: Arc::new(connector.scoped_for_spec(spec, is_ftp)),
        min_split_size: 64 * 1024,
        ftp,
        ..EngineOptions::default()
    }
}

async fn download(
    spec: &DownloadSpec,
    options: &EngineOptions,
) -> (
    Result<TransferOutcome, zendia_download_engine::EngineError>,
    Vec<ServerToCore>,
) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&events);
    let control = Arc::new(TransferControl::new());
    let result = run_download(1, spec, None, control, options, move |ev| {
        sink.lock().unwrap().push(ev);
    })
    .await;
    let events = events.lock().unwrap().clone();
    (result, events)
}

fn assert_completed(result: &Result<TransferOutcome, zendia_download_engine::EngineError>, expected: &[u8]) {
    match result {
        Ok(TransferOutcome::Completed { target_path, .. }) => {
            let got = std::fs::read(target_path).unwrap();
            assert_eq!(got.len(), expected.len(), "size of {}", target_path.display());
            assert!(got == expected, "bytes of {} differ", target_path.display());
        }
        other => panic!("expected a completed download, got {other:?}"),
    }
}

const MIB: usize = 1024 * 1024;

#[tokio::test]
async fn ftp_plain_download_runs_through_the_segment_planner() {
    let server = FtpLabServer::start(FtpTls::None, vec![], true).await.unwrap();
    server.add_file(
        "/pub/big.bin",
        FtpFile::Generated {
            len: 4 * MIB as u64,
            xor_mask: 0,
        },
    );
    let dir = TestDir::new("ftp-plain");
    let spec = DownloadSpec::new(server.url("/pub/big.bin"), dir.folder()).with_max_connections(4);
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, events) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 4 * MIB, 0));

    let commands = server.commands();
    assert!(commands.iter().any(|c| c.starts_with("USER anonymous")));
    assert!(commands.iter().any(|c| c.starts_with("SIZE /pub/big.bin")));
    assert!(commands.iter().any(|c| c.starts_with("MDTM /pub/big.bin")));
    let offsets: Vec<u64> = commands
        .iter()
        .filter_map(|c| c.strip_prefix("REST ").and_then(|n| n.parse().ok()))
        .filter(|&n| n > 0)
        .collect();
    assert!(
        !offsets.is_empty(),
        "pieces after the first start with REST <offset>: {commands:?}"
    );
    assert!(server.retr_count() >= 2, "several data connections were used");
    let probed_last_modified = events.iter().find_map(|e| match e {
        ServerToCore::Probed { last_modified, .. } => last_modified.clone(),
        _ => None,
    });
    assert_eq!(probed_last_modified.as_deref(), Some("Wed, 01 May 2024 12:00:00 GMT"));
}

#[tokio::test]
async fn ftps_explicit_tls_with_a_site_login() {
    let server = FtpLabServer::start(FtpTls::Explicit, vec![("alice".into(), "s3cret".into())], false)
        .await
        .unwrap();
    server.add_file(
        "/private/report.pdf",
        FtpFile::Generated {
            len: 600 * 1024,
            xor_mask: 7,
        },
    );
    let dir = TestDir::new("ftps-explicit");
    let mut spec = DownloadSpec::new(server.url("/private/report.pdf"), dir.folder()).with_max_connections(3);
    spec.auth = Some(DownloadAuthSpec {
        username: "alice".into(),
        password: "s3cret".into(),
    });
    let ftp = FtpOptions {
        login: spec.auth.clone(),
        ..FtpOptions::default()
    };
    let opts = options_for(connector(server.certificate(), AdapterMonitor::default()), &spec, ftp);
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 600 * 1024, 7));
    let commands = server.commands();
    assert!(commands.contains(&"AUTH TLS".to_string()));
    assert!(commands.contains(&"PROT P".to_string()));
    assert!(commands.contains(&"PASS ****".to_string()));
}

#[tokio::test]
async fn ftps_implicit_tls_and_active_mode() {
    let server = FtpLabServer::start(FtpTls::Implicit, vec![], true).await.unwrap();
    server.add_file(
        "/a.bin",
        FtpFile::Generated {
            len: 300 * 1024,
            xor_mask: 3,
        },
    );
    let dir = TestDir::new("ftps-implicit");
    let spec = DownloadSpec::new(server.url("/a.bin"), dir.folder()).with_max_connections(2);
    assert!(spec.url.starts_with("ftps://"));
    let ftp = FtpOptions {
        passive: false,
        ..FtpOptions::default()
    };
    let opts = options_for(connector(server.certificate(), AdapterMonitor::default()), &spec, ftp);
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 300 * 1024, 3));
    let commands = server.commands();
    assert!(
        commands.iter().any(|c| c.starts_with("EPRT |1|127.0.0.1|")),
        "{commands:?}"
    );
    assert!(!commands.iter().any(|c| c == "EPSV" || c == "PASV"));
}

#[tokio::test]
async fn ftp_without_rest_falls_back_to_one_stream() {
    let server = FtpLabServer::start(FtpTls::None, vec![], true).await.unwrap();
    server.add_file(
        "/one.bin",
        FtpFile::Generated {
            len: MIB as u64,
            xor_mask: 9,
        },
    );
    server.set_faults(FtpFaults {
        no_rest: true,
        ..FtpFaults::default()
    });
    let dir = TestDir::new("ftp-norest");
    let spec = DownloadSpec::new(server.url("/one.bin"), dir.folder()).with_max_connections(8);
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, MIB, 9));
    assert_eq!(
        server.retr_count(),
        1,
        "one data connection when the server cannot resume"
    );
}

#[tokio::test]
async fn ftp_resume_continues_and_a_changed_file_is_caught() {
    let server = FtpLabServer::start(FtpTls::None, vec![], true).await.unwrap();
    let len = 2 * MIB;
    server.add_file(
        "/r.bin",
        FtpFile::Generated {
            len: len as u64,
            xor_mask: 1,
        },
    );
    server.set_faults(FtpFaults {
        bytes_per_sec: Some(2 * MIB as u64),
        ..FtpFaults::default()
    });
    let dir = TestDir::new("ftp-resume");
    let spec = DownloadSpec::new(server.url("/r.bin"), dir.folder()).with_max_connections(2);
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());

    // First run: pause as soon as some bytes arrived.
    let control = Arc::new(TransferControl::new());
    let pauser = Arc::clone(&control);
    let first = run_download(1, &spec, None, Arc::clone(&control), &opts, move |ev| {
        if matches!(ev, ServerToCore::Progress { bytes_received, .. } if bytes_received > 0) {
            pauser.request_pause();
        }
    })
    .await
    .unwrap();
    let TransferOutcome::Paused {
        filename,
        bytes_received,
        ..
    } = first
    else {
        panic!("expected a pause, got {first:?}");
    };
    assert!(
        bytes_received > 0 && bytes_received < len as u64,
        "paused at {bytes_received}"
    );

    // Second run: resumes from the saved pieces.
    server.set_faults(FtpFaults::default());
    let second = run_download(
        1,
        &spec,
        Some(&filename),
        Arc::new(TransferControl::new()),
        &opts,
        |_| {},
    )
    .await;
    assert_completed(&second, &expected_virtual_bytes(0, len, 1));

    // A third download, paused, then the file's date changes on the server: resuming must refuse.
    server.set_faults(FtpFaults {
        bytes_per_sec: Some(2 * MIB as u64),
        ..FtpFaults::default()
    });
    let dir2 = TestDir::new("ftp-changed");
    let spec2 = DownloadSpec::new(server.url("/r.bin"), dir2.folder()).with_max_connections(2);
    let control = Arc::new(TransferControl::new());
    let pauser = Arc::clone(&control);
    let paused = run_download(2, &spec2, None, control, &opts, move |ev| {
        if matches!(ev, ServerToCore::Progress { bytes_received, .. } if bytes_received > 0) {
            pauser.request_pause();
        }
    })
    .await
    .unwrap();
    let TransferOutcome::Paused { filename, .. } = paused else {
        panic!("expected a pause, got {paused:?}");
    };
    server.set_faults(FtpFaults::default());
    server.set_mtime(1_800_000_000);
    let changed = run_download(
        2,
        &spec2,
        Some(&filename),
        Arc::new(TransferControl::new()),
        &opts,
        |_| {},
    )
    .await;
    match changed {
        Err(err) => assert_eq!(err.kind, DownloadErrorKind::FileChanged, "{}", err.message),
        other => panic!("expected FileChanged, got {other:?}"),
    }
}

#[tokio::test]
async fn ftp_wrong_login_says_so() {
    let server = FtpLabServer::start(FtpTls::None, vec![("alice".into(), "right".into())], false)
        .await
        .unwrap();
    server.add_file("/x.bin", FtpFile::Bytes(vec![1, 2, 3]));
    let dir = TestDir::new("ftp-login");
    let mut spec = DownloadSpec::new(server.url("/x.bin"), dir.folder());
    spec.auth = Some(DownloadAuthSpec {
        username: "alice".into(),
        password: "wrong".into(),
    });
    let ftp = FtpOptions {
        login: spec.auth.clone(),
        ..FtpOptions::default()
    };
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, ftp);
    let (result, _) = download(&spec, &opts).await;
    match result {
        Err(err) => assert_eq!(err.kind, DownloadErrorKind::AuthRequired),
        other => panic!("expected AuthRequired, got {other:?}"),
    }
    let missing = DownloadSpec::new(server.url("/missing.bin"), dir.folder());
    let ftp = FtpOptions {
        login: Some(DownloadAuthSpec {
            username: "alice".into(),
            password: "right".into(),
        }),
        ..FtpOptions::default()
    };
    let opts = options_for(connector(None, AdapterMonitor::default()), &missing, ftp);
    let (result, _) = download(&missing, &opts).await;
    assert_eq!(result.unwrap_err().kind, DownloadErrorKind::NotFound);
}

async fn http_lab_with_file(len: usize) -> LabServer {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    lab.add_file(
        "/data.bin",
        expected_virtual_bytes(0, len, 0),
        "application/octet-stream",
    );
    lab
}

#[tokio::test]
async fn socks5_proxy_with_login_carries_every_connection() {
    let lab = http_lab_with_file(MIB).await;
    let proxy = LabProxy::start(LabProxyKind::Socks5(Some(("u".into(), "p".into()))))
        .await
        .unwrap();
    let dir = TestDir::new("socks5");
    let mut spec = DownloadSpec::new(lab.url("/data.bin"), dir.folder()).with_max_connections(4);
    spec.proxy = Some(ProxySpec {
        url: format!("socks5://127.0.0.1:{}", proxy.port()),
        username: Some("u".into()),
        password: Some("p".into()),
    });
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, MIB, 0));
    let target = format!("127.0.0.1:{}", lab.port());
    let targets = proxy.targets();
    assert!(
        !targets.is_empty() && targets.iter().all(|t| *t == target),
        "{targets:?}"
    );
    assert_eq!(lab.requests().len(), targets.len(), "no connection bypassed the proxy");

    // A wrong password fails with a proxy error instead of going direct.
    spec.proxy.as_mut().unwrap().password = Some("nope".into());
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    let err = result.unwrap_err();
    assert!(
        matches!(
            err.kind,
            DownloadErrorKind::ProxyError | DownloadErrorKind::AuthRequired
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn socks4a_resolves_names_on_the_proxy() {
    let lab = http_lab_with_file(256 * 1024).await;
    let proxy = LabProxy::start(LabProxyKind::Socks4).await.unwrap();
    let dir = TestDir::new("socks4a");
    let mut spec = DownloadSpec::new(format!("http://localhost:{}/data.bin", lab.port()), dir.folder());
    spec.proxy = Some(ProxySpec {
        url: format!("socks4a://127.0.0.1:{}", proxy.port()),
        username: None,
        password: None,
    });
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 256 * 1024, 0));
    assert!(
        proxy.targets().iter().all(|t| t.starts_with("localhost:")),
        "{:?}",
        proxy.targets()
    );
}

#[tokio::test]
async fn http_connect_proxy_with_login_and_forward_only_proxy() {
    let lab = http_lab_with_file(512 * 1024).await;
    let connect = LabProxy::start(LabProxyKind::Http {
        login: Some(("pu".into(), "pp".into())),
        allow_connect: true,
    })
    .await
    .unwrap();
    let dir = TestDir::new("http-proxy");
    let mut spec = DownloadSpec::new(lab.url("/data.bin"), dir.folder()).with_max_connections(2);
    spec.proxy = Some(ProxySpec {
        url: format!("http://127.0.0.1:{}", connect.port()),
        username: Some("pu".into()),
        password: Some("pp".into()),
    });
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 512 * 1024, 0));
    assert!(
        connect
            .targets()
            .iter()
            .all(|t| *t == format!("127.0.0.1:{}", lab.port()))
    );

    // A proxy that refuses CONNECT still carries plain HTTP as absolute-URL requests.
    let forward = LabProxy::start(LabProxyKind::Http {
        login: None,
        allow_connect: false,
    })
    .await
    .unwrap();
    let dir2 = TestDir::new("http-forward");
    let mut spec = DownloadSpec::new(lab.url("/data.bin"), dir2.folder());
    spec.proxy = Some(ProxySpec {
        url: format!("http://127.0.0.1:{}", forward.port()),
        username: None,
        password: None,
    });
    let opts = options_for(connector(None, AdapterMonitor::default()), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 512 * 1024, 0));
    assert!(
        forward.targets().iter().any(|t| t.starts_with("http://127.0.0.1:")),
        "{:?}",
        forward.targets()
    );
}

#[tokio::test]
async fn pac_script_picks_the_proxy_per_host() {
    let lab = http_lab_with_file(128 * 1024).await;
    let proxy = LabProxy::start(LabProxyKind::Socks5(None)).await.unwrap();
    let pac = format!(
        "function FindProxyForURL(url, host) {{\n  if (host == \"127.0.0.1\" && shExpMatch(url, \"http://*\")) return \"SOCKS5 127.0.0.1:{}; DIRECT\";\n  return \"DIRECT\";\n}}\n",
        proxy.port()
    );
    lab.add_file("/proxy.pac", pac.into_bytes(), "application/x-ns-proxy-autoconfig");

    let monitor = AdapterMonitor::default();
    let base = connector(None, monitor);
    base.proxy_router().set_config(
        ProxyMode::Pac {
            pac_url: lab.url("/proxy.pac"),
        },
        ManualProxySpec::default(),
    );
    let dir = TestDir::new("pac");
    let spec = DownloadSpec::new(lab.url("/data.bin"), dir.folder());
    let opts = options_for(base, &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 128 * 1024, 0));
    assert!(
        !proxy.targets().is_empty(),
        "the PAC script sent the download through SOCKS5"
    );
}

/// A DNS-over-HTTPS responder (plain HTTP, RFC 8484 POST) that answers `A` queries for one name.
async fn start_doh(name: &'static str, answer: std::net::Ipv4Addr) -> (u16, Arc<AtomicUsize>) {
    use hickory_resolver::proto::op::{Message, MessageType, OpCode, ResponseCode};
    use hickory_resolver::proto::rr::rdata::A;
    use hickory_resolver::proto::rr::{RData, Record, RecordType};
    use hickory_resolver::proto::serialize::binary::{BinDecodable, BinEncodable};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_task = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { break };
            let hits = Arc::clone(&hits_task);
            tokio::spawn(async move {
                loop {
                    let mut buf = Vec::new();
                    let head_end = loop {
                        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break p + 4;
                        }
                        let mut t = [0u8; 1024];
                        let Ok(n) = s.read(&mut t).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&t[..n]);
                    };
                    let head = String::from_utf8_lossy(&buf[..head_end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap_or(0)))
                        .unwrap_or(0);
                    while buf.len() < head_end + len {
                        let mut t = [0u8; 1024];
                        let Ok(n) = s.read(&mut t).await else { return };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&t[..n]);
                    }
                    hits.fetch_add(1, Ordering::SeqCst);
                    let query = Message::from_bytes(&buf[head_end..head_end + len]).unwrap();
                    let mut reply = Message::new(query.metadata.id, MessageType::Response, OpCode::Query);
                    reply.metadata.recursion_desired = true;
                    reply.metadata.recursion_available = true;
                    let q = query.queries[0].clone();
                    let asked = q.name().to_string();
                    let qtype = q.query_type();
                    reply.add_query(q.clone());
                    if asked.trim_end_matches('.') == name {
                        if qtype == RecordType::A {
                            reply.add_answer(Record::from_rdata(q.name().clone(), 60, RData::A(A(answer))));
                        }
                    } else {
                        reply.metadata.response_code = ResponseCode::NXDomain;
                    }
                    let body = reply.to_bytes().unwrap();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/dns-message\r\nContent-Length: {}\r\n\r\n",
                        body.len()
                    );
                    if s.write_all(resp.as_bytes()).await.is_err() || s.write_all(&body).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (port, hits)
}

#[tokio::test]
async fn dns_over_https_resolves_and_nxdomain_never_falls_back() {
    let lab = http_lab_with_file(64 * 1024).await;
    let (doh_port, hits) = start_doh("files.zendia.test", std::net::Ipv4Addr::LOCALHOST).await;
    let monitor = AdapterMonitor::default();
    let base = connector(None, monitor);
    base.dns_resolver().set_config(DnsConfigSpec {
        mode: DnsMode::DoH {
            url: format!("http://127.0.0.1:{doh_port}/dns-query"),
            bootstrap_ips: vec![],
        },
        fallback_to_system: true,
    });
    let dir = TestDir::new("doh");
    let spec = DownloadSpec::new(
        format!("http://files.zendia.test:{}/data.bin", lab.port()),
        dir.folder(),
    );
    let opts = options_for(base.clone(), &spec, FtpOptions::default());
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, 64 * 1024, 0));
    assert!(hits.load(Ordering::SeqCst) >= 1);

    let err = base
        .dns_resolver()
        .resolve("nothing.zendia.test", None, Duration::from_secs(3))
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::Dns);
    assert!(err.message.contains("does not exist"), "{}", err.message);
}

#[tokio::test]
async fn kill_switch_stops_connections_when_the_bound_adapter_goes_away() {
    let lab = http_lab_with_file(64 * 1024).await;
    let monitor = AdapterMonitor::new(Some("lab0".to_string()), true);
    let up = NetworkAdapterInfo {
        name: "lab0".into(),
        ipv4: vec!["127.0.0.1".into()],
        ipv6: vec![],
        is_up: true,
        is_loopback: false,
    };
    monitor.set_synthetic_adapters_for_test(Some(vec![up.clone()]));
    let base = connector(None, monitor.clone());
    let dir = TestDir::new("killswitch");
    let spec = DownloadSpec::new(lab.url("/data.bin"), dir.folder());
    let opts = options_for(base.clone(), &spec, FtpOptions::default());
    assert!(
        probe_download(1, &spec, &opts).await.is_ok(),
        "works while the adapter is up"
    );

    let mut down = up.clone();
    down.is_up = false;
    monitor.set_synthetic_adapters_for_test(Some(vec![down]));
    let err = probe_download(2, &spec, &opts).await.unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::AdapterDisconnected);
    let (_, _, bound_up, reason) = monitor.status_snapshot();
    assert!(!bound_up && reason.is_some());

    // With the kill switch off, the normal route is used instead.
    monitor.set_binding(Some("lab0".into()), false);
    assert!(probe_download(3, &spec, &opts).await.is_ok());
}

#[tokio::test]
async fn http_digest_login_answers_the_challenge_on_every_connection() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let dir = TestDir::new("digest");
    let len = 2 * MIB;
    let mut spec = DownloadSpec::new(
        lab.url(&format!("/gen/{len}/locked.bin?digest_login=alice:pw%3A1")),
        dir.folder(),
    )
    .with_max_connections(4);
    spec.auth = Some(DownloadAuthSpec {
        username: "alice".into(),
        password: "pw:1".into(),
    });
    let opts = EngineOptions {
        min_split_size: 64 * 1024,
        ..EngineOptions::default()
    };
    let (result, _) = download(&spec, &opts).await;
    assert_completed(&result, &expected_virtual_bytes(0, len, 0));
    let requests = lab.requests();
    let authorization = |r: &zendia_download_lab::RecordedRequest| r.header("authorization").map(str::to_string);
    assert!(
        requests
            .iter()
            .any(|r| authorization(r).is_some_and(|a| a.starts_with("Basic "))),
        "Basic is offered up front"
    );
    let digests: Vec<String> = requests
        .iter()
        .filter_map(authorization)
        .filter(|a| a.starts_with("Digest "))
        .collect();
    assert!(digests.len() > 2, "the file was fetched in segments, each signed");
    let mut counts: Vec<&str> = digests
        .iter()
        .map(|a| a.split("nc=").nth(1).unwrap().split(',').next().unwrap())
        .collect();
    counts.sort_unstable();
    counts.dedup();
    assert_eq!(
        counts.len(),
        digests.len(),
        "every request carries its own request count"
    );
    let after_first_digest = requests
        .iter()
        .skip_while(|r| !authorization(r).is_some_and(|a| a.starts_with("Digest ")));
    assert!(
        after_first_digest
            .into_iter()
            .all(|r| authorization(r).is_some_and(|a| a.starts_with("Digest "))),
        "once answered, every connection signs with Digest"
    );

    // Paused, then resumed: the resumed segments meet the challenge themselves and answer it.
    let slow_dir = TestDir::new("digest-resume");
    let mut slow = spec.clone();
    slow.url = lab.url(&format!(
        "/gen/{len}/resumed.bin?digest_login=alice:pw%3A1&slow=1048576"
    ));
    slow.target_folder = slow_dir.folder();
    let control = Arc::new(TransferControl::new());
    let pauser = Arc::clone(&control);
    let first = run_download(7, &slow, None, control, &opts, move |ev| {
        if matches!(ev, ServerToCore::Progress { bytes_received, .. } if bytes_received > 0) {
            pauser.request_pause();
        }
    })
    .await
    .unwrap();
    let TransferOutcome::Paused { filename, .. } = first else {
        panic!("expected a pause, got {first:?}");
    };
    lab.clear_requests();
    slow.url = lab.url(&format!("/gen/{len}/resumed.bin?digest_login=alice:pw%3A1"));
    let second = run_download(
        7,
        &slow,
        Some(&filename),
        Arc::new(TransferControl::new()),
        &opts,
        |_| {},
    )
    .await;
    assert_completed(&second, &expected_virtual_bytes(0, len, 0));
    assert!(
        lab.requests()
            .iter()
            .any(|r| r.range.is_some() && authorization(r).is_some_and(|a| a.starts_with("Digest ")))
    );

    let mut wrong = spec.clone();
    wrong.auth = Some(DownloadAuthSpec {
        username: "alice".into(),
        password: "nope".into(),
    });
    let other_dir = TestDir::new("digest-wrong");
    wrong.target_folder = other_dir.folder();
    let (result, _) = download(&wrong, &opts).await;
    assert_eq!(result.unwrap_err().kind, DownloadErrorKind::AuthRequired);
}
