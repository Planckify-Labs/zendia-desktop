// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! HLS and DASH streams served by the lab: fragments fetched in parallel and written in order, AES-128 HLS
//! decrypted, a missing fragment skipped or fatal.

use aes::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use url::Url;
use zendia_download_engine::EngineOptions;
use zendia_download_engine::streams::{FetchPlan, dash, dash_fragments, download_hls, fetch_fragments};
use zendia_download_lab::LabServer;
use zendia_download_protocol::DownloadSpec;

fn bytes(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u32 * 7 + u32::from(seed) * 13) as u8).collect()
}

fn encrypt(plain: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> Vec<u8> {
    let mut buf = plain.to_vec();
    buf.resize(plain.len() + 16, 0);
    cbc::Encryptor::<aes::Aes128>::new(key.into(), iv.into())
        .encrypt_padded_mut::<Pkcs7>(&mut buf, plain.len())
        .unwrap()
        .to_vec()
}

fn out_dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("zdl-streams-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[tokio::test]
async fn an_encrypted_hls_stream_is_fetched_in_order_from_its_best_variant() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let key = *b"0123456789abcdef";
    let init = bytes(99, 600);
    let segs: Vec<Vec<u8>> = (0..5).map(|i| bytes(i, 10_000 + i as usize * 37)).collect();
    let explicit_iv = [7u8; 16];
    let seq_iv = |n: u64| {
        let mut iv = [0u8; 16];
        iv[8..].copy_from_slice(&n.to_be_bytes());
        iv
    };
    lab.add_file("/hls/key.bin", key.to_vec(), "application/octet-stream");
    lab.add_file("/hls/init.mp4", init.clone(), "video/mp4");
    for (i, s) in segs.iter().enumerate() {
        let body = match i {
            2 => encrypt(s, &key, &explicit_iv),
            3 | 4 => encrypt(s, &key, &seq_iv(10 + i as u64)),
            _ => s.clone(),
        };
        lab.add_file(&format!("/hls/s{i}.m4s"), body, "video/mp4");
    }
    let media = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:10\n#EXT-X-MAP:URI=\"init.mp4\"\n\
        #EXTINF:4,\ns0.m4s\n#EXTINF:4,\ns1.m4s\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\",IV=0x07070707070707070707070707070707\n#EXTINF:4,\ns2.m4s\n\
        #EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:4,\ns3.m4s\n#EXTINF:4,\ns4.m4s\n#EXT-X-ENDLIST\n";
    lab.add_file(
        "/hls/hi.m3u8",
        media.as_bytes().to_vec(),
        "application/vnd.apple.mpegurl",
    );
    lab.add_file(
        "/hls/lo.m3u8",
        b"#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\nnope.m4s\n#EXT-X-ENDLIST\n".to_vec(),
        "application/vnd.apple.mpegurl",
    );
    lab.add_file(
        "/hls/master.m3u8",
        b"#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=100000\nlo.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=1280x720\nhi.m3u8\n".to_vec(),
        "application/vnd.apple.mpegurl",
    );
    let dir = out_dir("hls");
    let out = dir.join("video.mp4");
    let spec = DownloadSpec::new(lab.url("/hls/master.m3u8"), dir.to_string_lossy());
    let mut last = (0, 0);
    let report = download_hls(
        &spec,
        &EngineOptions::default(),
        &Url::parse(&lab.url("/hls/master.m3u8")).unwrap(),
        &out,
        FetchPlan {
            concurrency: 3,
            ..FetchPlan::default()
        },
        Arc::new(AtomicBool::new(false)),
        |done, total, _| last = (done, total),
    )
    .await
    .unwrap();
    let mut expected = init.clone();
    for s in &segs {
        expected.extend_from_slice(s);
    }
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    assert_eq!((report.fragments, report.skipped.len()), (6, 0));
    assert_eq!(last, (6, 6));
    let key_fetches = lab.requests().iter().filter(|r| r.path == "/hls/key.bin").count();
    assert_eq!(key_fetches, 1, "the key is fetched once");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_missing_fragment_is_skipped_or_stops_the_download() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    lab.add_file("/f/a.ts", bytes(1, 500), "video/mp2t");
    lab.add_file("/f/c.ts", bytes(3, 500), "video/mp2t");
    let media = Url::parse(&lab.url("/f/x.m3u8")).unwrap();
    let text =
        "#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\na.ts\n#EXTINF:2,\nb.ts\n#EXTINF:2,\nc.ts\n#EXT-X-ENDLIST\n";
    let zendia_download_engine::streams::hls::Playlist::Media(m) =
        zendia_download_engine::streams::hls::parse(text, &media).unwrap()
    else {
        panic!()
    };
    let frags = zendia_download_engine::streams::hls_fragments(&m).unwrap();
    let dir = out_dir("skip");
    let spec = DownloadSpec::new(media.to_string(), dir.to_string_lossy());
    let plan = FetchPlan {
        concurrency: 2,
        retries: 0,
        skip_unavailable: true,
    };
    let report = fetch_fragments(
        &spec,
        &EngineOptions::default(),
        frags.clone(),
        &dir.join("x.ts"),
        plan,
        Arc::new(AtomicBool::new(false)),
        |_, _, _| {},
    )
    .await
    .unwrap();
    assert_eq!(report.skipped, vec![1]);
    let mut expected = bytes(1, 500);
    expected.extend(bytes(3, 500));
    assert_eq!(std::fs::read(dir.join("x.ts")).unwrap(), expected);
    let strict = FetchPlan {
        skip_unavailable: false,
        ..plan
    };
    let err = fetch_fragments(
        &spec,
        &EngineOptions::default(),
        frags,
        &dir.join("y.ts"),
        strict,
        Arc::new(AtomicBool::new(false)),
        |_, _, _| {},
    )
    .await
    .unwrap_err();
    assert!(err.message.contains("fragment 2 of 3"), "{}", err.message);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_dash_template_stream_is_fetched() {
    let lab = LabServer::start("127.0.0.1:0", None).await.unwrap();
    let init = bytes(50, 300);
    let segs: Vec<Vec<u8>> = (1..=3).map(|i| bytes(60 + i, 2000)).collect();
    lab.add_file("/d/v1/init.mp4", init.clone(), "video/mp4");
    for (i, s) in segs.iter().enumerate() {
        lab.add_file(&format!("/d/v1/{}.m4s", i + 1), s.clone(), "video/mp4");
    }
    let mpd = r#"<MPD type="static" mediaPresentationDuration="PT6S"><Period><AdaptationSet contentType="video">
        <SegmentTemplate timescale="1" duration="2" startNumber="1" media="$RepresentationID$/$Number$.m4s" initialization="$RepresentationID$/init.mp4"/>
        <Representation id="v1" bandwidth="1000"/></AdaptationSet></Period></MPD>"#;
    let reps = dash::parse(mpd, &Url::parse(&lab.url("/d/m.mpd")).unwrap()).unwrap();
    let dir = out_dir("dash");
    let spec = DownloadSpec::new(lab.url("/d/m.mpd"), dir.to_string_lossy());
    fetch_fragments(
        &spec,
        &EngineOptions::default(),
        dash_fragments(&reps[0]),
        &dir.join("v.mp4"),
        FetchPlan::default(),
        Arc::new(AtomicBool::new(false)),
        |_, _, _| {},
    )
    .await
    .unwrap();
    let mut expected = init;
    for s in segs {
        expected.extend(s);
    }
    assert_eq!(std::fs::read(dir.join("v.mp4")).unwrap(), expected);
    let _ = std::fs::remove_dir_all(&dir);
}
