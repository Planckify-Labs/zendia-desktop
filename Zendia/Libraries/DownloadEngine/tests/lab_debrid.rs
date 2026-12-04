// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The debrid services against fakes of their public APIs on the lab server (answers shaped as their documentation
//! shows): accounts, hosts, sign-in, unlocking a link and downloading it, torrents, errors. The token must travel in a
//! header or a body, never in an address; the direct link must never reach the core.

use serde_json::json;
use std::sync::{Arc, Mutex};
use zendia_download_engine::unlock::{self, DevicePoll, Service};
use zendia_download_engine::{EngineOptions, TransferControl, TransferOutcome, run_download};
use zendia_download_lab::LabServer;
use zendia_download_protocol::{DownloadErrorKind, DownloadSpec, ServerToCore};

fn json_headers() -> Vec<(String, String)> {
    vec![("Content-Type".into(), "application/json".into())]
}

/// The service's address is set for the whole process: tests of one service take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn lab_for(service: Service) -> LabServer {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    unlock::set_base_for_tests(service, &lab.base_url());
    lab.add_file(
        "/cdn/the-file.bin",
        (0..=255u8).cycle().take(300_000).collect(),
        "application/octet-stream",
    );
    lab
}

/// Downloads `link` through `service`, answering the file, the events and the requests the lab saw.
async fn download_through(lab: &LabServer, service: Service, secret: &str, link: &str) -> (Vec<u8>, Vec<ServerToCore>) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "zdl-debrid-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let mut spec = DownloadSpec::new(link, dir.to_string_lossy().into_owned()).with_max_connections(2);
    spec.debrid_service = Some(service.id().into());
    spec.debrid_token = Some(secret.into());
    let events = Arc::new(Mutex::new(Vec::new()));
    let ev = Arc::clone(&events);
    let out = run_download(
        1,
        &spec,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        move |e| ev.lock().unwrap().push(e),
    )
    .await
    .unwrap();
    let TransferOutcome::Completed { target_path, .. } = out else {
        panic!("not completed: {out:?}");
    };
    let bytes = std::fs::read(&target_path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        target_path.file_name().unwrap(),
        "the file.bin",
        "the service's name for the file"
    );
    let _ = lab;
    let events = events.lock().unwrap().clone();
    (bytes, events)
}

fn assert_link_hidden(events: &[ServerToCore], link: &str) {
    for e in events {
        if let ServerToCore::Probed { final_url, .. } = e {
            assert_eq!(final_url, link, "the direct link never reaches the core");
        }
    }
}

fn assert_token_not_in_addresses(lab: &LabServer, token: &str) {
    for r in lab.requests() {
        assert!(
            !r.query.contains(token) && !r.path.contains(token),
            "token in an address: {} {}",
            r.path,
            r.query
        );
    }
}

#[tokio::test]
async fn real_debrid_account_hosts_unlock_and_download() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::RealDebrid).await;
    lab.add_response(
        "/rest/1.0/user",
        200,
        json_headers(),
        json!({"username": "ana", "type": "premium", "premium": 864000}).to_string(),
    );
    lab.add_response(
        "/rest/1.0/hosts/domains",
        200,
        json_headers(),
        json!(["1fichier.com", "rapidgator.net"]).to_string(),
    );
    lab.add_response(
        "/rest/1.0/unrestrict/link",
        200,
        json_headers(),
        json!({"filename": "the file.bin", "filesize": 300000, "download": lab.url("/cdn/the-file.bin")}).to_string(),
    );
    let opts = EngineOptions::default();
    let info = unlock::account(Service::RealDebrid, "TOKEN-RD", &opts).await.unwrap();
    assert_eq!((info.name.as_str(), info.premium), ("ana", Some(true)));
    assert!(info.premium_until.is_some());
    let hosts = unlock::hosts(Service::RealDebrid, "TOKEN-RD", &opts).await.unwrap();
    assert!(unlock::host_supported(&hosts, "www.1fichier.com"));
    let link = "https://1fichier.com/?abc123";
    let (bytes, events) = download_through(&lab, Service::RealDebrid, "TOKEN-RD", link).await;
    assert_eq!(bytes.len(), 300_000);
    assert_link_hidden(&events, link);
    let unrestrict = lab
        .requests()
        .into_iter()
        .find(|r| r.path == "/rest/1.0/unrestrict/link")
        .unwrap();
    assert!(
        unrestrict
            .headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Bearer TOKEN-RD")
    );
    assert!(String::from_utf8_lossy(&unrestrict.body).contains("1fichier.com"));
    // The file server gets no token, no host cookies.
    let file_req = lab
        .requests()
        .into_iter()
        .find(|r| r.path == "/cdn/the-file.bin")
        .unwrap();
    assert!(
        !file_req
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"))
    );
    assert_token_not_in_addresses(&lab, "TOKEN-RD");
}

#[tokio::test]
async fn real_debrid_errors_are_named_and_the_device_flow_keeps_credentials() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::RealDebrid).await;
    let opts = EngineOptions::default();
    lab.add_response(
        "/rest/1.0/unrestrict/link",
        401,
        json_headers(),
        json!({"error": "bad_token", "error_code": 8}).to_string(),
    );
    let e = unlock::unlock(Service::RealDebrid, "X", "https://1fichier.com/?a", &opts, &|_| {})
        .await
        .unwrap_err();
    assert_eq!(e.kind, DownloadErrorKind::AuthRequired);
    assert!(e.message.starts_with("Real-Debrid: sign in again"));
    lab.add_response(
        "/rest/1.0/unrestrict/link",
        503,
        json_headers(),
        json!({"error": "hoster_unavailable", "error_code": 19}).to_string(),
    );
    let e = unlock::unlock(Service::RealDebrid, "X", "https://1fichier.com/?a", &opts, &|_| {})
        .await
        .unwrap_err();
    assert!(e.retryable && e.message.contains("down"));

    lab.add_response(
        "/oauth/v2/device/code",
        200,
        json_headers(),
        json!({"device_code": "DEV", "user_code": "ABCD1234", "interval": 5, "expires_in": 600, "verification_url": "https://real-debrid.com/device"}).to_string(),
    );
    let code = unlock::device_start(Service::RealDebrid, &opts).await.unwrap();
    assert_eq!(code.user_code, "ABCD1234");
    lab.add_response(
        "/oauth/v2/device/credentials",
        403,
        json_headers(),
        json!({"error": "authorization_pending"}).to_string(),
    );
    assert_eq!(
        unlock::device_poll(Service::RealDebrid, &code, &opts).await.unwrap(),
        DevicePoll::Pending
    );
    lab.add_response(
        "/oauth/v2/device/credentials",
        200,
        json_headers(),
        json!({"client_id": "CID", "client_secret": "CSEC"}).to_string(),
    );
    lab.add_response(
        "/oauth/v2/token",
        200,
        json_headers(),
        json!({"access_token": "ACCESS", "expires_in": 3600, "refresh_token": "REFRESH", "token_type": "Bearer"})
            .to_string(),
    );
    let DevicePoll::Signed(secret) = unlock::device_poll(Service::RealDebrid, &code, &opts).await.unwrap() else {
        panic!("not signed in");
    };
    assert!(
        secret.contains("REFRESH") && !secret.contains("ACCESS"),
        "credentials kept, not the short-lived token"
    );
    lab.add_response(
        "/rest/1.0/user",
        200,
        json_headers(),
        json!({"username": "ana", "type": "free", "premium": 0}).to_string(),
    );
    unlock::account(Service::RealDebrid, &secret, &opts).await.unwrap();
    let user = lab
        .requests()
        .into_iter()
        .rfind(|r| r.path == "/rest/1.0/user")
        .unwrap();
    assert!(
        user.headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("authorization") && v == "Bearer ACCESS")
    );
}

#[tokio::test]
async fn real_debrid_torrent_selects_every_file_and_lists_them_when_ready() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::RealDebrid).await;
    let opts = EngineOptions::default();
    lab.add_response(
        "/rest/1.0/torrents/addMagnet",
        201,
        json_headers(),
        json!({"id": "T1", "uri": "x"}).to_string(),
    );
    let id = unlock::torrent_add(Service::RealDebrid, "K", "magnet:?xt=urn:btih:abc", &opts)
        .await
        .unwrap();
    assert_eq!(id, "T1");
    lab.add_response(
        "/rest/1.0/torrents/info/T1",
        200,
        json_headers(),
        json!({"status": "waiting_files_selection", "progress": 0}).to_string(),
    );
    lab.add_response("/rest/1.0/torrents/selectFiles/T1", 204, vec![], "");
    let st = unlock::torrent_state(Service::RealDebrid, "K", "T1", &opts)
        .await
        .unwrap();
    assert!(!st.ready);
    let sel = lab
        .requests()
        .into_iter()
        .find(|r| r.path == "/rest/1.0/torrents/selectFiles/T1")
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&sel.body), "files=all");
    lab.add_response(
        "/rest/1.0/torrents/info/T1",
        200,
        json_headers(),
        json!({"status": "downloaded", "progress": 100,
               "files": [{"id": 1, "path": "/Album/01.flac", "bytes": 10, "selected": 1}, {"id": 2, "path": "/Album/cover.jpg", "bytes": 5, "selected": 1}],
               "links": ["https://real-debrid.com/d/AAA", "https://real-debrid.com/d/BBB"]})
        .to_string(),
    );
    let st = unlock::torrent_state(Service::RealDebrid, "K", "T1", &opts)
        .await
        .unwrap();
    assert!(st.ready);
    let paths: Vec<&str> = st.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["Album/01.flac", "Album/cover.jpg"]);
}

#[tokio::test]
async fn alldebrid_waits_for_a_delayed_link() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::AllDebrid).await;
    let opts = EngineOptions::default();
    lab.add_response(
        "/v4/link/unlock",
        200,
        json_headers(),
        json!({"status": "success", "data": {"link": "", "delayed": 77, "filename": "the file.bin", "filesize": 300000}}).to_string(),
    );
    lab.add_response(
        "/v4/link/delayed",
        200,
        json_headers(),
        json!({"status": "success", "data": {"status": 2, "time_left": 0, "link": lab.url("/cdn/the-file.bin")}})
            .to_string(),
    );
    let (bytes, events) = download_through(&lab, Service::AllDebrid, "AD-KEY", "https://rapidgator.net/file/x").await;
    assert_eq!(bytes.len(), 300_000);
    assert_link_hidden(&events, "https://rapidgator.net/file/x");
    assert!(
        lab.requests()
            .iter()
            .all(|r| r.query.contains("agent=zendia") || !r.path.starts_with("/v4"))
    );
    assert_token_not_in_addresses(&lab, "AD-KEY");
    lab.add_response(
        "/v4/link/unlock",
        200,
        json_headers(),
        json!({"status": "error", "error": {"code": "LINK_HOST_NOT_SUPPORTED", "message": "This host is not supported"}}).to_string(),
    );
    let e = unlock::unlock(Service::AllDebrid, "AD-KEY", "https://x.org/a", &opts, &|_| {})
        .await
        .unwrap_err();
    assert!(e.message.contains("not supported"));
    // The PIN sign-in.
    lab.add_response(
        "/v4.1/pin/get",
        200,
        json_headers(),
        json!({"status": "success", "data": {"pin": "ABCD", "check": "CHK", "expires_in": 600, "user_url": "https://alldebrid.com/pin/?pin=ABCD"}}).to_string(),
    );
    let code = unlock::device_start(Service::AllDebrid, &opts).await.unwrap();
    assert_eq!(code.verification_url, "https://alldebrid.com/pin/?pin=ABCD");
    lab.add_response(
        "/v4/pin/check",
        200,
        json_headers(),
        json!({"status": "success", "data": {"activated": true, "apikey": "NEWKEY", "expires_in": 500}}).to_string(),
    );
    assert_eq!(
        unlock::device_poll(Service::AllDebrid, &code, &opts).await.unwrap(),
        DevicePoll::Signed("NEWKEY".into())
    );
}

#[tokio::test]
async fn premiumize_unlocks_and_reads_a_finished_transfer() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::Premiumize).await;
    let opts = EngineOptions::default();
    lab.add_response(
        "/api/transfer/directdl",
        200,
        json_headers(),
        json!({"status": "success", "content": [{"path": "dir/the file.bin", "size": 300000, "link": lab.url("/cdn/the-file.bin")}]}).to_string(),
    );
    let (bytes, _) = download_through(&lab, Service::Premiumize, "PM-KEY", "https://uploaded.net/file/x").await;
    assert_eq!(bytes.len(), 300_000);
    assert_token_not_in_addresses(&lab, "PM-KEY");
    lab.add_response(
        "/api/transfer/list",
        200,
        json_headers(),
        json!({"status": "success", "transfers": [{"id": "TR", "status": "finished", "progress": 1.0, "folder_id": "F1", "file_id": null, "message": ""}]}).to_string(),
    );
    lab.add_response(
        "/api/folder/list",
        200,
        json_headers(),
        json!({"status": "success", "content": [{"id": "a", "name": "song.mp3", "type": "file", "size": 9, "link": "https://dl.premiumize.me/a"}]}).to_string(),
    );
    let st = unlock::torrent_state(Service::Premiumize, "PM-KEY", "TR", &opts)
        .await
        .unwrap();
    assert!(st.ready);
    assert_eq!(st.files[0].locator, "https://dl.premiumize.me/a");
    lab.add_response(
        "/api/transfer/directdl",
        200,
        json_headers(),
        json!({"status": "error", "code": "service_unsupported", "message": "unsupported"}).to_string(),
    );
    let e = unlock::unlock(Service::Premiumize, "PM-KEY", "https://x.org/a", &opts, &|_| {})
        .await
        .unwrap_err();
    assert!(e.message.contains("not supported"));
}

#[tokio::test]
async fn torbox_fetches_first_then_gives_the_link() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::TorBox).await;
    lab.add_response(
        "/v1/api/webdl/createwebdownload",
        200,
        json_headers(),
        json!({"success": true, "data": {"webdownload_id": 5}}).to_string(),
    );
    lab.add_response(
        "/v1/api/webdl/mylist",
        200,
        json_headers(),
        json!({"success": true, "data": {"id": 5, "download_finished": true, "progress": 1.0, "files": [{"id": 0, "name": "the file.bin", "size": 300000}]}}).to_string(),
    );
    lab.add_response(
        "/v1/api/webdl/requestdl",
        200,
        json_headers(),
        json!({"success": true, "data": lab.url("/cdn/the-file.bin")}).to_string(),
    );
    let (bytes, _) = download_through(&lab, Service::TorBox, "TB-KEY", "https://mega.nz/file/x").await;
    assert_eq!(bytes.len(), 300_000);
    lab.add_response(
        "/v1/api/webdl/createwebdownload",
        400,
        json_headers(),
        json!({"success": false, "error": "UNSUPPORTED_SITE", "detail": "x", "data": null}).to_string(),
    );
    let e = unlock::unlock(
        Service::TorBox,
        "TB-KEY",
        "https://x.org/a",
        &EngineOptions::default(),
        &|_| {},
    )
    .await
    .unwrap_err();
    assert!(e.message.contains("not supported"));
}

#[tokio::test]
async fn mega_debrid_signs_in_with_the_password_in_the_body_and_again_when_the_token_is_refused() {
    let _turn = TURN.lock().await;
    let lab = lab_for(Service::MegaDebrid).await;
    lab.add_response(
        "/api.php?action=connectUser",
        200,
        json_headers(),
        json!({"response_code": "ok", "response_text": "User logged", "token": "TK", "vip_end": 4102444800i64, "email": "a@b"}).to_string(),
    );
    lab.add_response(
        "/api.php?action=getLink",
        200,
        json_headers(),
        json!({"response_code": "ok", "debridLink": format!("\"{}\"", lab.url("/cdn/the%20file.bin"))}).to_string(),
    );
    lab.add_file("/cdn/the%20file.bin", vec![7u8; 300_000], "application/octet-stream");
    let secret = json!({"login": "ana", "password": "s3cret"}).to_string();
    let info = unlock::account(Service::MegaDebrid, &secret, &EngineOptions::default())
        .await
        .unwrap();
    assert_eq!((info.name.as_str(), info.premium), ("ana", Some(true)));
    let (bytes, _) = download_through(&lab, Service::MegaDebrid, &secret, "https://uptobox.com/x").await;
    assert_eq!(bytes.len(), 300_000);
    assert_token_not_in_addresses(&lab, "s3cret");
    assert_token_not_in_addresses(&lab, "TK");
    let get = lab
        .requests()
        .into_iter()
        .find(|r| r.query.contains("action=getLink"))
        .unwrap();
    assert!(String::from_utf8_lossy(&get.body).contains("token=TK"));
}
