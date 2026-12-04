// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! yt-dlp's real answers parse (cookies and request headers removed from the saved copies).

use zendia_download_protocol::video::choices::picks;
use zendia_download_protocol::video::info::VideoInfo;

#[test]
fn wikimedia_commons_with_a_negative_size_estimate() {
    let info = VideoInfo::parse(include_str!("data/commons-sintel.json")).unwrap();
    assert_eq!(info.title.as_deref(), Some("Sintel movie 4K"));
    assert_eq!(info.formats.len(), 6);
    assert!(info.formats.iter().any(|f| f.filesize_approx.is_none()));
    let p = picks(&info);
    let on = |id: &str| p.iter().any(|x| x.id == id && x.available);
    // Wide film: 1920×818 is its 1080p and 4096×1744 its 4K; nothing at 1440p or 720p.
    assert!(on("2160p") && on("1080p"));
    assert!(!on("1440p") && !on("720p"));
}
