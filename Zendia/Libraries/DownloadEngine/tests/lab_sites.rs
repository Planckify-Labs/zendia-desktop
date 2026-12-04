// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Lab fakes of the sites Zendia knows: their answers are canned in the lab, and the modules are pointed at it.

use std::sync::Arc;
use url::Url;
use zendia_download_engine::sites::{filehosts, gdrive, github, huggingface};
use zendia_download_engine::{EngineOptions, TransferControl, run_download};
use zendia_download_lab::LabServer;
use zendia_download_protocol::{
    ChecksumAlgorithm, DownloadAuthSpec, DownloadErrorKind, DownloadSpec, ExpectedChecksum,
};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn json() -> Vec<(String, String)> {
    vec![("Content-Type".into(), "application/json".into())]
}

fn html() -> Vec<(String, String)> {
    vec![("Content-Type".into(), "text/html; charset=utf-8".into())]
}

async fn lab() -> (LabServer, Url, DownloadSpec) {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let base = Url::parse(&lab.url("/")).unwrap();
    let spec = DownloadSpec::new(lab.url("/"), std::env::temp_dir().to_string_lossy());
    (lab, base, spec)
}

#[tokio::test]
async fn hugging_face_pages_through_the_tree_at_one_commit_and_says_when_a_repo_is_gated() {
    let (lab, base, spec) = lab().await;
    lab.add_response(
        "/api/models/org/model/revision/main",
        200,
        json(),
        format!(r#"{{"sha":"{SHA}"}}"#),
    );
    let oid = "e".repeat(64);
    let tree = format!("/api/models/org/model/tree/{SHA}/");
    let next = lab.url(&format!("{tree}?recursive=true&expand=true&cursor=2"));
    let mut headers = json();
    headers.push(("Link".into(), format!("<{next}>; rel=\"next\"")));
    lab.add_response(
        &format!("{tree}?recursive=true&expand=true"),
        200,
        headers,
        format!(
            r#"[{{"type":"file","path":"config.json","size":12}},
               {{"type":"file","path":"../../evil.sh","size":1}},
               {{"type":"file","path":"model.safetensors","size":99,"lfs":{{"oid":"{oid}","size":5000}}}}]"#
        ),
    );
    lab.add_response(
        &format!("{tree}?recursive=true&expand=true&cursor=2"),
        200,
        json(),
        r#"[{"type":"directory","path":"weights"},{"type":"file","path":"weights/b.bin","size":7}]"#,
    );
    let set = huggingface::expand(&spec, &EngineOptions::default(), &base.join("org/model").unwrap())
        .await
        .unwrap();
    let paths: Vec<&str> = set.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["config.json", "model.safetensors", "weights/b.bin"]);
    assert_eq!(set.files[1].sha256.as_deref(), Some(oid.as_str()));
    assert_eq!(set.files[1].size, Some(5000));
    assert_eq!(
        set.files[2].url,
        lab.url(&format!("/org/model/resolve/{SHA}/weights/b.bin"))
    );

    lab.add_response(
        "/api/models/org/gated/revision/main",
        403,
        json(),
        r#"{"error":"Access restricted"}"#,
    );
    let err = huggingface::expand(&spec, &EngineOptions::default(), &base.join("org/gated").unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::AuthRequired);
    assert!(err.message.contains("gated"), "{}", err.message);
}

fn gh_ends(base: &Url) -> github::Endpoints {
    github::Endpoints {
        web: base.clone(),
        api: base.join("api/").unwrap(),
        raw: base.join("raw/").unwrap(),
    }
}

#[tokio::test]
async fn a_github_release_keeps_its_digests_and_a_wrong_one_fails_the_download() {
    let (lab, base, spec) = lab().await;
    let data = b"the real tool".to_vec();
    let wrong = "d".repeat(64);
    lab.add_response(
        "/api/repos/o/r/releases/tags/v1",
        200,
        json(),
        format!(
            r#"{{"tag_name":"v1","assets":[{{"name":"tool.tar.gz","size":13,"digest":"sha256:{wrong}"}},
               {{"name":"../../evil","size":1}}]}}"#
        ),
    );
    lab.add_file("/o/r/releases/download/v1/tool.tar.gz", data, "application/gzip");
    let set = github::expand(
        &spec,
        &EngineOptions::default(),
        &Url::parse("https://github.com/o/r/releases/tag/v1").unwrap(),
        &gh_ends(&base),
    )
    .await
    .unwrap();
    assert_eq!(set.files.len(), 1);
    let file = &set.files[0];
    assert_eq!(file.url, lab.url("/o/r/releases/download/v1/tool.tar.gz"));
    assert_eq!(file.sha256.as_deref(), Some(wrong.as_str()));

    let dir = std::env::temp_dir().join(format!("zdl-gh-digest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut dl = DownloadSpec::new(file.url.clone(), dir.to_string_lossy());
    dl.checksum = Some(ExpectedChecksum {
        algorithm: ChecksumAlgorithm::Sha256,
        hex: wrong.clone(),
    });
    let err = run_download(
        1,
        &dl,
        None,
        Arc::new(TransferControl::new()),
        &EngineOptions::default(),
        |_| {},
    )
    .await
    .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::Damaged, "{}", err.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn github_folders_resolve_the_branch_and_rate_limits_say_when_to_try_again() {
    let (lab, base, spec) = lab().await;
    lab.add_response(
        "/api/repos/o/r/commits/main",
        200,
        json(),
        format!(r#"{{"sha":"{SHA}"}}"#),
    );
    lab.add_response(
        &format!("/api/repos/o/r/git/trees/{SHA}?recursive=1"),
        200,
        json(),
        r#"{"truncated":false,"tree":[{"type":"blob","path":"docs/a.md","size":3},{"type":"blob","path":"docs/sub/b.png","size":9},{"type":"blob","path":"README.md","size":5}]}"#,
    );
    let set = github::expand(
        &spec,
        &EngineOptions::default(),
        &Url::parse("https://github.com/o/r/tree/main/docs").unwrap(),
        &gh_ends(&base),
    )
    .await
    .unwrap();
    let paths: Vec<&str> = set.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["a.md", "sub/b.png"]);
    assert_eq!(set.files[1].url, lab.url(&format!("/raw/o/r/{SHA}/docs/sub/b.png")));

    let reset = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 120;
    let mut limited = json();
    limited.push(("x-ratelimit-remaining".into(), "0".into()));
    limited.push(("x-ratelimit-reset".into(), reset.to_string()));
    lab.add_response(
        "/api/repos/o/busy/releases/latest",
        403,
        limited,
        r#"{"message":"API rate limit exceeded"}"#,
    );
    let err = github::expand(
        &spec,
        &EngineOptions::default(),
        &Url::parse("https://github.com/o/busy/releases/latest").unwrap(),
        &gh_ends(&base),
    )
    .await
    .unwrap_err();
    assert!(err.retryable, "{err:?}");
    assert!(err.retry_after_secs.is_some_and(|s| (60..=121).contains(&s)), "{err:?}");
}

#[tokio::test]
async fn google_drive_passes_its_confirm_page_and_lists_shared_folders() {
    let (lab, base, spec) = lab().await;
    let ends = gdrive::Endpoints {
        drive: base.clone(),
        usercontent: base.clone(),
        docs: base.clone(),
    };
    let id = "1AbCdEfGhIjKlMnOpQrStUvWxYz012345";
    lab.add_response(
        &format!("/download?id={id}&export=download"),
        200,
        html(),
        format!(
            r#"<form id="download-form" action="{}" method="get"><input type="hidden" name="id" value="{id}">
            <input type="hidden" name="export" value="download"><input type="hidden" name="confirm" value="t">
            <input type="hidden" name="uuid" value="u-1"></form>"#,
            lab.url("/download")
        ),
    );
    let direct = gdrive::resolve_file(
        &spec,
        &EngineOptions::default(),
        &gdrive::DriveItem::File(id.into()),
        &ends,
    )
    .await
    .unwrap();
    assert!(direct.as_str().starts_with(&lab.url("/download?")));
    assert!(direct.query_pairs().any(|(k, v)| k == "confirm" && v == "t"));

    let sub = "2AbCdEfGhIjKlMnOpQrSt";
    lab.add_response(
        &format!("/embeddedfolderview?id={id}"),
        200,
        html(),
        format!(
            r#"<div class="flip-entry" id="entry-3FileFileFileFile01"><a href="https://drive.google.com/file/d/3FileFileFileFile01/view"><div class="flip-entry-title">notes.txt</div></a></div>
               <div class="flip-entry" id="entry-{sub}"><a href="https://drive.google.com/drive/folders/{sub}"><div class="flip-entry-title">Photos</div></a></div>"#
        ),
    );
    lab.add_response(
        &format!("/embeddedfolderview?id={sub}"),
        200,
        html(),
        r#"<div class="flip-entry" id="entry-4FileFileFileFile02"><a href="https://drive.google.com/file/d/4FileFileFileFile02/view"><div class="flip-entry-title">a.jpg</div></a></div>"#,
    );
    let set = gdrive::expand_folder(&spec, &EngineOptions::default(), id, &ends, 50, 100)
        .await
        .unwrap();
    let paths: Vec<&str> = set.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["notes.txt", "Photos/a.jpg"]);
}

#[tokio::test]
async fn file_hosts_mediafire_rapidgator_gofile_and_archive_org() {
    let (lab, base, mut spec) = lab().await;
    let options = EngineOptions::default();

    // MediaFire folders, through its content API.
    let api = "/api/1.5/folder/get_content.php";
    lab.add_response(
        &format!("{api}?folder_key=root1&content_type=files&chunk=1&response_format=json"),
        200,
        json(),
        r#"{"response":{"folder_content":{"more_chunks":"no","files":[{"quickkey":"q1","filename":"a.zip","size":"10"}]}}}"#,
    );
    lab.add_response(
        &format!("{api}?folder_key=root1&content_type=folders&chunk=1&response_format=json"),
        200,
        json(),
        r#"{"response":{"folder_content":{"more_chunks":"no","folders":[{"folderkey":"sub2","name":"Sub"}]}}}"#,
    );
    for t in ["files", "folders"] {
        lab.add_response(
            &format!("{api}?folder_key=sub2&content_type={t}&chunk=1&response_format=json"),
            200,
            json(),
            if t == "files" {
                r#"{"response":{"folder_content":{"more_chunks":"no","files":[{"quickkey":"q2","filename":"b.pdf","size":"20"}]}}}"#
            } else {
                r#"{"response":{"folder_content":{"more_chunks":"no","folders":[]}}}"#
            },
        );
    }
    let mf = filehosts::mediafire_expand(&spec, &options, &base, "root1", 20)
        .await
        .unwrap();
    let paths: Vec<&str> = mf.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["a.zip", "Sub/b.pdf"]);
    assert_eq!(mf.files[0].url, lab.url("/file/q1/a.zip/file"));

    // Rapidgator: no account is a clear error; with one, a fresh address comes from the API.
    let id = "0123456789abcdef0123456789abcdef";
    let err = filehosts::rapidgator_resolve(&spec, &options, &base, id)
        .await
        .unwrap_err();
    assert_eq!(err.kind, DownloadErrorKind::AuthRequired);
    spec.auth = Some(DownloadAuthSpec {
        username: "me@example.org".into(),
        password: "pw".into(),
    });
    lab.add_response(
        "/api/v2/user/login",
        200,
        json(),
        r#"{"status":200,"response":{"token":"tok9"}}"#,
    );
    lab.add_response(
        &format!("/api/v2/file/download?file_id={id}&token=tok9"),
        200,
        json(),
        r#"{"status":200,"response":{"download_url":"https://127.0.0.1/download/fresh"}}"#,
    );
    let fresh = filehosts::rapidgator_resolve(&spec, &options, &base, id).await.unwrap();
    assert_eq!(fresh.as_str(), "https://127.0.0.1/download/fresh");
    assert!(
        !lab.requests().iter().any(|r| r.header("authorization").is_some()),
        "the API takes the login in the address only"
    );
    spec.auth = None;

    // gofile: a guest account, the website token from its script, then the folder.
    lab.add_response(
        "/accounts",
        200,
        json(),
        r#"{"status":"ok","data":{"token":"guestTok"}}"#,
    );
    lab.add_response("/dist/js/global.js", 200, vec![], r#"appdata.wt = "wtLab1";"#);
    lab.add_response(
        "/contents/AbC123?wt=wtLab1",
        200,
        json(),
        r#"{"status":"ok","data":{"children":{"f1":{"type":"file","name":"clip.mp4","size":5,"link":"https://127.0.0.1/download/web/f1/clip.mp4"}}}}"#,
    );
    let go = filehosts::gofile_expand(&spec, &options, &base, &base, "AbC123", 10)
        .await
        .unwrap();
    assert_eq!(go.files.len(), 1);
    assert_eq!(go.files[0].cookie.as_deref(), Some("accountToken=guestTok"));
    let contents = lab
        .requests()
        .into_iter()
        .find(|r| r.path == "/contents/AbC123")
        .unwrap();
    assert_eq!(contents.header("authorization"), Some("Bearer guestTok"));
    let accounts = lab.requests().into_iter().find(|r| r.path == "/accounts").unwrap();
    assert_eq!(accounts.method, "POST");

    // archive.org: files addressed on the item's storage node.
    lab.add_response(
        "/metadata/some_item",
        200,
        json(),
        r#"{"d1":"node1.127.0.0.1","dir":"/7/items/some_item","files":[{"name":"a b.flac","size":"100"}]}"#,
    );
    let ia = filehosts::archive_expand(&spec, &options, &base, "some_item")
        .await
        .unwrap();
    assert_eq!(ia.files[0].url, "https://node1.127.0.0.1/7/items/some_item/a%20b.flac");
}

#[tokio::test]
async fn lulustream_posts_its_form_then_gives_the_video() {
    let (lab, base, spec) = lab().await;
    // The same page answers the first visit with a form and the post with the player.
    lab.add_response(
        "/abc123",
        200,
        html(),
        r#"<form method="POST"><input type="hidden" name="op" value="download1"><input type="hidden" name="id" value="abc123"></form><span id="countdown">0</span>"#,
    );
    let page = base.join("abc123").unwrap();
    let options = EngineOptions::default();
    let handle = {
        let lab_url = lab.url("/abc123");
        let lab_ref = &lab;
        let resolve = filehosts::lulu_resolve(&spec, &options, &page);
        // Swap the answer once the form has been fetched, as the real site does after the post.
        let swap = async {
            loop {
                if lab_ref
                    .requests()
                    .iter()
                    .any(|r| r.path == "/abc123" && r.method == "GET")
                {
                    lab_ref.add_response(
                        "/abc123",
                        200,
                        html(),
                        r#"<script>setup({sources: [{file:"https://127.0.0.1/hls/master.m3u8"}]})</script>"#,
                    );
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            lab_url
        };
        tokio::join!(resolve, swap)
    };
    assert_eq!(handle.0.unwrap().as_str(), "https://127.0.0.1/hls/master.m3u8");
    let post = lab
        .requests()
        .into_iter()
        .find(|r| r.method == "POST")
        .expect("a form post");
    assert_eq!(String::from_utf8_lossy(&post.body), "op=download1&id=abc123");
}
