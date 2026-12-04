// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Lab tests for walking folders: HTTP index pages and FTP folders, hostile entries and huge trees.

use zendia_download_engine::EngineOptions;
use zendia_download_engine::folders::{FolderLimits, list_folder};
use zendia_download_lab::LabServer;
use zendia_download_lab::ftp::{FtpFaults, FtpFile, FtpLabServer, FtpTls};
use zendia_download_protocol::DownloadSpec;

fn index(links: &[&str]) -> Vec<u8> {
    let mut html = String::from("<html><body><h1>Index of</h1><a href=\"../\">Parent Directory</a>\n");
    for l in links {
        html.push_str(&format!("<a href=\"{l}\">{l}</a>\n"));
    }
    html.push_str("</body></html>");
    html.into_bytes()
}

fn paths(listing: &zendia_download_engine::folders::FolderListing) -> Vec<String> {
    let mut p: Vec<String> = listing.files.iter().map(|f| f.path.clone()).collect();
    p.sort();
    p
}

#[tokio::test]
async fn an_http_index_is_walked_and_hostile_links_are_left_out() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    lab.add_file(
        "/pub/",
        index(&[
            "iso/",
            "a%20b.txt",
            "/etc/passwd",
            "http://evil.example/x.bin",
            "..%2Fescape.txt",
            "?C=M;O=A",
            "iso/inner.bin",
        ]),
        "text/html",
    );
    lab.add_file("/pub/iso/", index(&["x.iso", "deeper/"]), "text/html");
    lab.add_file("/pub/iso/deeper/", index(&["y.bin"]), "text/html");
    for (p, body) in [
        ("/pub/a%20b.txt", "a"),
        ("/pub/iso/x.iso", "x"),
        ("/pub/iso/deeper/y.bin", "y"),
    ] {
        lab.add_file(p, body.as_bytes().to_vec(), "application/octet-stream");
    }
    let spec = DownloadSpec::new(lab.url("/pub"), "/tmp");
    let shallow = list_folder(
        &spec,
        &EngineOptions::default(),
        FolderLimits {
            max_depth: 1,
            ..FolderLimits::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(paths(&shallow), ["a b.txt", "iso/x.iso"]);
    assert!(shallow.truncated.as_deref().is_some_and(|t| t.contains("deeper")));
    assert!(shallow.files.iter().all(|f| f.url.starts_with(&lab.url("/pub/"))));

    let deep = list_folder(&spec, &EngineOptions::default(), FolderLimits::default())
        .await
        .unwrap();
    assert_eq!(paths(&deep), ["a b.txt", "iso/deeper/y.bin", "iso/x.iso"]);
    assert_eq!(deep.truncated, None);
    let requested: Vec<String> = lab.requests().iter().map(|r| r.path.clone()).collect();
    assert!(
        !requested.iter().any(|p| p.contains("etc") || p.contains("escape")),
        "{requested:?}"
    );
}

#[tokio::test]
async fn a_huge_tree_stops_at_the_limits() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    // Every folder links to 20 more: without limits this never ends.
    let children: Vec<String> = (0..20).map(|i| format!("d{i}/")).collect();
    let refs: Vec<&str> = children.iter().map(String::as_str).collect();
    let page = index(&refs);
    lab.add_file("/tree/", page.clone(), "text/html");
    for i in 0..20 {
        lab.add_file(&format!("/tree/d{i}/"), page.clone(), "text/html");
    }
    let spec = DownloadSpec::new(lab.url("/tree/"), "/tmp");
    let limits = FolderLimits {
        max_depth: 5,
        max_folders: 10,
        max_files: 100,
    };
    let listing = list_folder(&spec, &EngineOptions::default(), limits).await.unwrap();
    assert!(listing.folders <= 10, "{}", listing.folders);
    assert!(listing.truncated.is_some());
}

#[tokio::test]
async fn an_ftp_folder_is_listed_with_mlsd_or_list() {
    let server = FtpLabServer::start(FtpTls::None, vec![], true).await.unwrap();
    server.add_file("/pub/a.txt", FtpFile::Bytes(b"alpha".to_vec()));
    server.add_file("/pub/sub/b.bin", FtpFile::Generated { len: 4096, xor_mask: 3 });
    server.add_file("/pub/sub/deep/c.dat", FtpFile::Bytes(b"c".to_vec()));
    for no_mlsd in [false, true] {
        server.set_faults(FtpFaults {
            no_mlsd,
            ..FtpFaults::default()
        });
        let spec = DownloadSpec::new(server.url("/pub/"), "/tmp");
        let listing = list_folder(&spec, &EngineOptions::default(), FolderLimits::default())
            .await
            .unwrap();
        assert_eq!(
            paths(&listing),
            ["a.txt", "sub/b.bin", "sub/deep/c.dat"],
            "no_mlsd={no_mlsd}"
        );
        let b = listing.files.iter().find(|f| f.path == "sub/b.bin").unwrap();
        assert_eq!(b.size, Some(4096));
        assert!(b.url.ends_with("/pub/sub/b.bin"));
    }
    assert!(server.commands().iter().any(|c| c.starts_with("LIST")));
}
