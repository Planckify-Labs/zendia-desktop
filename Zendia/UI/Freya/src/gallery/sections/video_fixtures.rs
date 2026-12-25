// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Sample video panels, video rows and helper programs for the gallery's D5 ("Video") states.

use freya::prelude::Bytes;
use std::collections::BTreeMap;
use zendia_browser_core::downloads::video::{HelpersView, VideoPanel, VideoPhase};
use zendia_browser_core::model::{
    Download, DownloadId, DownloadKind, DownloadLogEntry, DownloadLogLevel, DownloadStatus,
};
use zendia_download_protocol::video::info::{Chapter, Entry, Format, SubtitleTrack, Thumbnail, VideoInfo};
use zendia_download_protocol::video::job::HelperState;
use zendia_download_protocol::video::options::VideoOptions;

fn format(id: &str, ext: &str, height: Option<u32>, vcodec: &str, acodec: &str, tbr: f64, protocol: &str) -> Format {
    Format {
        format_id: id.into(),
        ext: Some(ext.into()),
        vcodec: Some(vcodec.into()),
        acodec: Some(acodec.into()),
        height,
        width: height.map(|h| h * 16 / 9),
        tbr: Some(tbr),
        abr: (vcodec == "none").then_some(tbr),
        protocol: Some(protocol.into()),
        ..Format::default()
    }
}

/// A picture that is already here, so the gallery asks nobody for it.
fn picture(name: &str, bytes: &'static [u8]) -> Vec<Thumbnail> {
    let url = format!("https://img.example.org/{name}.webp");
    crate::ui::downloads::thumbnail::keep(&url, Bytes::from_static(bytes));
    vec![Thumbnail {
        url,
        width: Some(480),
        height: Some(270),
    }]
}

fn talk() -> VideoInfo {
    let track = |name: &str| {
        vec![SubtitleTrack {
            ext: Some("vtt".into()),
            url: None,
            name: Some(name.into()),
        }]
    };
    let mut subtitles = BTreeMap::new();
    subtitles.insert("en".to_string(), track("English"));
    subtitles.insert("ja".to_string(), track("Japanese"));
    subtitles.insert("live_chat".to_string(), track("Live chat"));
    subtitles.insert("zh-Hans".to_string(), track("Chinese (Simplified)"));
    subtitles.insert("zh-Hant".to_string(), track("Chinese (Traditional)"));
    let mut automatic_captions = BTreeMap::new();
    for tag in [
        "ar", "de", "en-GB", "es", "fr", "hi", "id", "it", "ko", "nl", "pl", "pt", "ru", "sv", "th", "tr", "uk", "vi",
    ] {
        automatic_captions.insert(tag.to_string(), track(tag));
    }
    VideoInfo {
        id: Some("q8Lt0dCWxeA".into()),
        title: Some("Building a browser engine from scratch — keynote".into()),
        extractor_key: Some("Youtube".into()),
        uploader: Some("Open Web Conference".into()),
        duration: Some(2_734.0),
        formats: vec![
            format("140", "m4a", None, "none", "mp4a.40.2", 129.5, "https"),
            format("251", "webm", None, "none", "opus", 135.0, "https"),
            format("134", "mp4", Some(360), "avc1.4d401e", "none", 420.0, "https"),
            format("135", "mp4", Some(480), "avc1.4d401f", "none", 850.0, "https"),
            format("136", "mp4", Some(720), "avc1.4d401f", "none", 1_650.0, "https"),
            format("137", "mp4", Some(1080), "avc1.640028", "none", 3_400.0, "https"),
            format("248", "webm", Some(1080), "vp9", "none", 2_900.0, "https"),
            format("271", "webm", Some(1440), "vp9", "none", 8_200.0, "https"),
            format("313", "webm", Some(2160), "vp9", "none", 17_800.0, "https"),
            format("96", "mp4", Some(1080), "avc1", "mp4a", 4_800.0, "m3u8_native"),
        ],
        subtitles,
        automatic_captions,
        thumbnails: picture("keynote", include_bytes!("../assets/liquid_glass/sky.webp")),
        chapters: vec![
            Chapter {
                start_time: 0.0,
                end_time: 600.0,
                title: Some("Why".into()),
            },
            Chapter {
                start_time: 600.0,
                end_time: 2_734.0,
                title: Some("How".into()),
            },
        ],
        ..VideoInfo::default()
    }
}

fn playlist() -> VideoInfo {
    let entry = |n: u32, title: &str, secs: f64| Entry {
        id: Some(format!("v{n}")),
        url: Some(format!("https://vimeo.com/{}", 900_000 + n)),
        title: Some(title.into()),
        duration: Some(secs),
        ..Entry::default()
    };
    VideoInfo {
        id: Some("showcase-11".into()),
        title: Some("Field recordings, spring".into()),
        kind: Some("playlist".into()),
        entries: vec![
            entry(1, "Rain on the station roof", 312.0),
            entry(2, "Morning market, Ljubljana", 1_045.0),
            entry(3, "Ferry horn and gulls", 188.0),
            entry(4, "Night train, a long tunnel", 3_721.0),
            entry(5, "Bells at noon", 96.0),
            entry(6, "Wind through the pass", 640.0),
        ],
        playlist_count: Some(6),
        thumbnails: picture("recordings", include_bytes!("../assets/liquid_glass/ventura.webp")),
        ..VideoInfo::default()
    }
}

/// The video panel for a state: `resolving`, `ready`, `playlist` or `failed`.
pub fn sample_panel(which: &str) -> VideoPanel {
    let mut panel = VideoPanel {
        request_id: 7,
        url: "https://www.youtube.com/watch?v=q8Lt0dCWxeA".into(),
        phase: VideoPhase::Resolving,
        info: None,
        picks: Vec::new(),
        pick: "1080p".into(),
        format: None,
        options: VideoOptions::default(),
        folder: "/home/me/Videos".into(),
        ticked: Vec::new(),
        gallery_limit: None,
        single: None,
        playlist: None,
        whole_playlist: false,
        playlist_request: None,
        folder_chosen: false,
        from_video: false,
        page_url: None,
        referer: None,
        stream_urls: Vec::new(),
        original_url: None,
        stream_fallback_tried: false,
    };
    match which {
        "ready" => {
            panel.resolved(talk());
            panel.options.subtitles.langs = vec!["en".into()];
            panel.options.subtitles.write = true;
            panel.options.subtitles.embed = true;
            panel.options.post.embed_chapters = true;
        }
        "playlist" => {
            panel.url = "https://vimeo.com/showcase/11".into();
            panel.resolved(playlist());
            panel.ticked.retain(|i| *i != 3);
        }
        "in-mix" | "in-mix-list" => {
            // A video opened from a YouTube Mix: the video first, the Mix offered beside it.
            panel.url = "https://www.youtube.com/watch?v=q8Lt0dCWxeA&list=RDq8Lt0dCWxeA&start_radio=1".into();
            let mut mix = playlist();
            mix.title = Some("Mix - Designing Calm Interfaces".into());
            // As long as a real one.
            mix.entries = (0..566)
                .map(|index| Entry {
                    id: Some(format!("m{index}")),
                    ..mix.entries[index % mix.entries.len()].clone()
                })
                .collect();
            panel.single = Some(Box::new(talk()));
            panel.playlist = Some(Box::new(mix.clone()));
            if which == "in-mix" {
                panel.resolved(talk());
            } else {
                panel.resolved(mix);
                panel.whole_playlist = true;
            }
        }
        "failed" => {
            panel.url = "https://www.youtube.com/watch?v=private0001".into();
            panel.phase = VideoPhase::Failed {
                message: "This video is private. Sign in to the site in Zendia, then try again (Zendia sends the site's cookies).".into(),
            };
        }
        _ => {}
    }
    panel
}

/// Video rows: one fetched by the engine, one recorded by yt-dlp, one finished.
pub fn sample_rows(now: u64) -> Vec<Download> {
    let log = |msg: &str| DownloadLogEntry {
        timestamp_unix: now.saturating_sub(40),
        level: DownloadLogLevel::Info,
        message: msg.into(),
    };
    let row = |id: u64, name: &str, url: &str, status: DownloadStatus, have: u64, total: Option<u64>| Download {
        id: DownloadId(id),
        filename: name.into(),
        url: url.into(),
        kind: DownloadKind::Video,
        status,
        bytes_received: have,
        total_bytes: total,
        updated_at_unix: now.saturating_sub(20),
        added_at_unix: now.saturating_sub(120),
        ..Download::default()
    };
    let mut a = row(
        61,
        "Building a browser engine from scratch — keynote",
        "https://www.youtube.com/watch?v=q8Lt0dCWxeA",
        DownloadStatus::InProgress,
        612_000_000,
        Some(1_207_000_000),
    );
    a.speed_bytes_per_sec = Some(18_400_000);
    a.log_entries.push(log(
        "Fetched by Zendia's engine (https + https), put together with ffmpeg",
    ));
    let mut b = row(
        62,
        "Launch day — live",
        "https://www.twitch.tv/openweb",
        DownloadStatus::InProgress,
        84_000_000,
        None,
    );
    b.log_entries
        .push(log("Downloaded by yt-dlp: a live stream is recorded by yt-dlp"));
    let mut c = row(
        63,
        "Bells at noon",
        "https://vimeo.com/900005",
        DownloadStatus::Completed,
        41_000_000,
        Some(41_000_000),
    );
    c.target_path = Some("/home/me/Videos/Bells at noon [v5].mp4".into());
    vec![a, b, c]
}

/// The helper programs: yt-dlp managed with an update, ffmpeg installing, a system runtime, gallery-dl missing,
/// 7-Zip from the system.
pub fn sample_helpers() -> HelpersView {
    let h = |name: &str, source: Option<&str>, version: Option<&str>, path: Option<&str>| HelperState {
        name: name.into(),
        source: source.map(str::to_string),
        version: version.map(str::to_string),
        path: path.map(str::to_string),
        pinned: None,
        latest: None,
        previous: None,
    };
    let mut yt = h(
        "yt-dlp",
        Some("managed"),
        Some("2026.11.23"),
        Some("~/.local/share/zendia/download-helpers/yt-dlp/current/yt-dlp"),
    );
    yt.latest = Some("2026.12.02".into());
    yt.previous = Some("2026.10.30".into());
    let mut view = HelpersView {
        helpers: vec![
            yt,
            h("ffmpeg", None, None, None),
            h("deno", Some("system"), Some("2.9.8"), Some("/usr/bin/deno")),
            h("gallery-dl", None, None, None),
            h("7z", Some("system"), Some("25.01"), Some("/usr/bin/7z")),
        ],
        ..HelpersView::default()
    };
    view.installing.insert("ffmpeg".into(), (38_000_000, Some(92_000_000)));
    view.notes.insert("yt-dlp".into(), "2026.12.02 is available".into());
    view
}

/// The download button over a video in the page: a 1080p stream, or a copy-protected one.
pub fn sample_media_hover(
    tab: zendia_browser_core::model::TabId,
    protected: bool,
) -> zendia_browser_core::downloads::video::MediaHover {
    zendia_browser_core::downloads::video::MediaHover {
        tab_id: tab,
        x: 0.12,
        y: 0.16,
        width: 0.62,
        height: 0.60,
        src: None,
        item_url: None,
        stream_urls: Vec::new(),
        is_video: true,
        video_height: Some(1080),
        protected,
        page_dark: None,
        corner: None,
    }
}

/// What the button over a video knows once its page was looked up.
pub fn sample_button_lookup(page: &str) -> zendia_browser_core::downloads::video::ButtonLookup {
    let info = talk();
    let best = info
        .max_height()
        .map(zendia_browser_core::downloads::video::ButtonLookup::quality_name);
    zendia_browser_core::downloads::video::ButtonLookup::Ready {
        best,
        page: page.to_string(),
        resolved_url: None,
        referer: None,
        title: info.title.clone(),
        picks: zendia_download_protocol::video::choices::picks(&info)
            .into_iter()
            .filter(|p| p.available)
            .collect(),
    }
}
