// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Every yt-dlp option group (README "USAGE AND OPTIONS") as typed settings, and their mapping to arguments in one
//! function. Settings keep the defaults; a download keeps its own copy, changed in the video panel.
//!
//! Options that can run programs, read local files or turn off certificate checks (`--exec`, `--enable-file-urls`,
//! `--no-check-certificates`) are only mapped when the person confirmed them; sites and plugins never set them.

pub mod template;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct General {
    pub live_from_start: bool,
    /// Wait for a scheduled stream, retrying every `min`..`max` seconds.
    pub wait_for_video: Option<(u64, Option<u64>)>,
    pub mark_watched: bool,
    pub plugin_dirs: Vec<String>,
    pub preset_alias: Option<String>,
    /// A video address inside a playlist downloads only the video.
    pub no_playlist: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Network {
    pub proxy: Option<String>,
    /// A browser to look like (`chrome`, `safari`, …), from `--list-impersonate-targets`.
    pub impersonate: Option<String>,
    pub source_address: Option<String>,
    pub socket_timeout: Option<u32>,
    pub force_ipv4: bool,
    pub force_ipv6: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Geo {
    pub verification_proxy: Option<String>,
    /// `default`, `never`, a country code or an IP block.
    pub xff: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Selection {
    pub min_filesize: Option<String>,
    pub max_filesize: Option<String>,
    pub date: Option<String>,
    pub date_before: Option<String>,
    pub date_after: Option<String>,
    pub match_filters: Vec<String>,
    pub break_match_filters: Vec<String>,
    pub age_limit: Option<u32>,
    pub max_downloads: Option<u32>,
    pub break_on_existing: bool,
    /// The archive of what was already downloaded ("get new videos").
    pub download_archive: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Download {
    pub concurrent_fragments: Option<u32>,
    pub retries: Option<String>,
    pub fragment_retries: Option<String>,
    pub limit_rate: Option<String>,
    pub throttled_rate: Option<String>,
    /// Parts to download (`*10:15-15:00`, `intro`).
    pub sections: Vec<String>,
    pub hls_use_mpegts: bool,
    pub buffer_size: Option<String>,
    pub http_chunk_size: Option<String>,
    pub playlist_items: Option<String>,
    /// `Some(true)` skips fragments that cannot be fetched, `Some(false)` stops.
    pub skip_unavailable_fragments: Option<bool>,
    /// A downloader for protocols Zendia's engine does not take (`native`, `ffmpeg`).
    pub downloader: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Filesystem {
    pub output: Option<String>,
    pub restrict_filenames: bool,
    pub trim_filenames: Option<u32>,
    pub write_description: bool,
    pub write_info_json: bool,
    pub write_comments: bool,
    pub playlist_metafiles: bool,
    pub mtime: bool,
    pub cache: bool,
}

impl Default for Filesystem {
    fn default() -> Self {
        Self {
            output: None,
            restrict_filenames: false,
            trim_filenames: None,
            write_description: false,
            write_info_json: false,
            write_comments: false,
            playlist_metafiles: true,
            mtime: true,
            cache: true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thumbnails {
    pub write: bool,
    pub write_all: bool,
    pub convert: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcut {
    pub write_link: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Workarounds {
    pub headers: Vec<(String, String)>,
    pub sleep_requests: Option<f64>,
    pub sleep_interval: Option<f64>,
    pub max_sleep_interval: Option<f64>,
    pub legacy_server_connect: bool,
    /// Unsafe: only with the person's confirmation.
    pub no_check_certificates: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FormatOptions {
    pub selector: Option<String>,
    pub sort: Vec<String>,
    pub prefer_free: bool,
    pub video_multistreams: bool,
    pub audio_multistreams: bool,
    pub merge_output_format: Option<String>,
    pub check_formats: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Subtitles {
    pub write: bool,
    pub write_auto: bool,
    pub langs: Vec<String>,
    pub format: Option<String>,
    pub embed: bool,
    pub convert: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Authentication {
    pub netrc: bool,
    pub client_certificate: Option<String>,
    pub client_certificate_key: Option<String>,
    pub ap_mso: Option<String>,
    // The video password and the TV provider's login come from the secret store when the download runs.
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostProcessing {
    pub extract_audio: bool,
    pub audio_format: Option<String>,
    pub audio_quality: Option<String>,
    pub remux_video: Option<String>,
    pub recode_video: Option<String>,
    pub postprocessor_args: Vec<String>,
    pub embed_thumbnail: bool,
    pub embed_metadata: bool,
    pub embed_chapters: bool,
    pub embed_info_json: bool,
    pub parse_metadata: Vec<String>,
    /// (fields, regex, replacement).
    pub replace_in_metadata: Vec<(String, String, String)>,
    pub xattrs: bool,
    pub concat_playlist: Option<String>,
    pub fixup: Option<String>,
    /// Unsafe: commands run after the download; only with the person's confirmation.
    pub exec: Vec<String>,
    pub split_chapters: bool,
    pub remove_chapters: Vec<String>,
    pub force_keyframes_at_cuts: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SponsorBlock {
    pub mark: Vec<String>,
    pub remove: Vec<String>,
    pub chapter_title: Option<String>,
    pub api: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Extractor {
    pub retries: Option<String>,
    pub allow_dynamic_mpd: Option<bool>,
    pub hls_split_discontinuity: bool,
    /// `extractor:key=value;key2=value2`.
    pub args: Vec<String>,
}

/// Every option group.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoOptions {
    pub general: General,
    pub network: Network,
    pub geo: Geo,
    pub selection: Selection,
    pub download: Download,
    pub filesystem: Filesystem,
    pub thumbnails: Thumbnails,
    pub shortcut: Shortcut,
    pub workarounds: Workarounds,
    pub format: FormatOptions,
    pub subtitles: Subtitles,
    pub authentication: Authentication,
    pub post: PostProcessing,
    pub sponsorblock: SponsorBlock,
    pub extractor: Extractor,
    /// Unsafe: lets yt-dlp read `file://` addresses.
    pub enable_file_urls: bool,
    /// The person confirmed the unsafe options set here.
    pub unsafe_confirmed: bool,
}

/// The unsafe options set in `o`, by flag.
pub fn unsafe_in_use(o: &VideoOptions) -> Vec<&'static str> {
    let mut out = Vec::new();
    if !o.post.exec.is_empty() {
        out.push("--exec");
    }
    if o.enable_file_urls {
        out.push("--enable-file-urls");
    }
    if o.workarounds.no_check_certificates {
        out.push("--no-check-certificates");
    }
    out
}

/// The arguments for `o`. Fails when unsafe options are set without the person's confirmation.
pub fn to_args(o: &VideoOptions) -> Result<Vec<String>, String> {
    let unsafe_set = unsafe_in_use(o);
    if !unsafe_set.is_empty() && !o.unsafe_confirmed {
        return Err(format!("{} need your confirmation", unsafe_set.join(", ")));
    }
    let mut a: Vec<String> = Vec::new();
    let mut flag = |cond: bool, f: &str| {
        if cond {
            a.push(f.to_string());
        }
    };
    let g = &o.general;
    flag(g.live_from_start, "--live-from-start");
    flag(g.mark_watched, "--mark-watched");
    flag(g.no_playlist, "--no-playlist");
    let n = &o.network;
    flag(n.force_ipv4, "--force-ipv4");
    flag(n.force_ipv6, "--force-ipv6");
    let s = &o.selection;
    flag(s.break_on_existing, "--break-on-existing");
    let d = &o.download;
    flag(d.hls_use_mpegts, "--hls-use-mpegts");
    let fs = &o.filesystem;
    flag(fs.restrict_filenames, "--restrict-filenames");
    flag(fs.write_description, "--write-description");
    flag(fs.write_info_json, "--write-info-json");
    flag(fs.write_comments, "--write-comments");
    flag(!fs.playlist_metafiles, "--no-write-playlist-metafiles");
    flag(!fs.mtime, "--no-mtime");
    flag(!fs.cache, "--no-cache-dir");
    let t = &o.thumbnails;
    flag(t.write && !t.write_all, "--write-thumbnail");
    flag(t.write_all, "--write-all-thumbnails");
    flag(o.shortcut.write_link, "--write-link");
    let w = &o.workarounds;
    flag(w.legacy_server_connect, "--legacy-server-connect");
    flag(w.no_check_certificates, "--no-check-certificates");
    let f = &o.format;
    flag(f.prefer_free, "--prefer-free-formats");
    flag(f.video_multistreams, "--video-multistreams");
    flag(f.audio_multistreams, "--audio-multistreams");
    flag(f.check_formats, "--check-formats");
    let sub = &o.subtitles;
    flag(sub.write, "--write-subs");
    flag(sub.write_auto, "--write-auto-subs");
    flag(sub.embed, "--embed-subs");
    let au = &o.authentication;
    flag(au.netrc, "--netrc");
    let p = &o.post;
    flag(p.extract_audio, "--extract-audio");
    flag(p.embed_thumbnail, "--embed-thumbnail");
    flag(p.embed_metadata, "--embed-metadata");
    flag(p.embed_chapters, "--embed-chapters");
    flag(p.embed_info_json, "--embed-info-json");
    flag(p.xattrs, "--xattrs");
    flag(p.split_chapters, "--split-chapters");
    flag(p.force_keyframes_at_cuts, "--force-keyframes-at-cuts");
    let e = &o.extractor;
    flag(e.hls_split_discontinuity, "--hls-split-discontinuity");
    flag(o.enable_file_urls, "--enable-file-urls");

    let mut opt = |name: &str, value: &Option<String>| {
        if let Some(v) = value.as_deref().filter(|v| !v.trim().is_empty()) {
            a.push(name.to_string());
            a.push(v.to_string());
        }
    };
    opt("--preset-alias", &g.preset_alias);
    opt("--proxy", &n.proxy);
    opt("--impersonate", &n.impersonate);
    opt("--source-address", &n.source_address);
    opt("--socket-timeout", &n.socket_timeout.map(|t| t.to_string()));
    opt("--geo-verification-proxy", &o.geo.verification_proxy);
    opt("--xff", &o.geo.xff);
    opt("--min-filesize", &s.min_filesize);
    opt("--max-filesize", &s.max_filesize);
    opt("--date", &s.date);
    opt("--datebefore", &s.date_before);
    opt("--dateafter", &s.date_after);
    opt("--age-limit", &s.age_limit.map(|v| v.to_string()));
    opt("--max-downloads", &s.max_downloads.map(|v| v.to_string()));
    opt("--download-archive", &s.download_archive);
    opt("--concurrent-fragments", &d.concurrent_fragments.map(|v| v.to_string()));
    opt("--retries", &d.retries);
    opt("--fragment-retries", &d.fragment_retries);
    opt("--limit-rate", &d.limit_rate);
    opt("--throttled-rate", &d.throttled_rate);
    opt("--buffer-size", &d.buffer_size);
    opt("--http-chunk-size", &d.http_chunk_size);
    opt("--playlist-items", &d.playlist_items);
    opt("--downloader", &d.downloader);
    opt("--output", &fs.output);
    opt("--trim-filenames", &fs.trim_filenames.map(|v| v.to_string()));
    opt("--convert-thumbnails", &t.convert);
    opt("--sleep-requests", &w.sleep_requests.map(|v| v.to_string()));
    opt("--sleep-interval", &w.sleep_interval.map(|v| v.to_string()));
    opt("--max-sleep-interval", &w.max_sleep_interval.map(|v| v.to_string()));
    opt("--format", &f.selector);
    opt("--merge-output-format", &f.merge_output_format);
    opt("--sub-format", &sub.format);
    opt("--convert-subs", &sub.convert);
    opt("--client-certificate", &au.client_certificate);
    opt("--client-certificate-key", &au.client_certificate_key);
    opt("--ap-mso", &au.ap_mso);
    opt("--audio-format", &p.audio_format);
    opt("--audio-quality", &p.audio_quality);
    opt("--remux-video", &p.remux_video);
    opt("--recode-video", &p.recode_video);
    opt("--concat-playlist", &p.concat_playlist);
    opt("--fixup", &p.fixup);
    opt("--sponsorblock-chapter-title", &o.sponsorblock.chapter_title);
    opt("--sponsorblock-api", &o.sponsorblock.api);
    opt("--extractor-retries", &e.retries);

    let mut list = |name: &str, values: &[String]| {
        for v in values.iter().filter(|v| !v.trim().is_empty()) {
            a.push(name.to_string());
            a.push(v.clone());
        }
    };
    list("--plugin-dirs", &g.plugin_dirs);
    list("--match-filters", &s.match_filters);
    list("--break-match-filters", &s.break_match_filters);
    list("--download-sections", &d.sections);
    list("--postprocessor-args", &p.postprocessor_args);
    list("--parse-metadata", &p.parse_metadata);
    list("--exec", &p.exec);
    list("--remove-chapters", &p.remove_chapters);
    list("--extractor-args", &e.args);

    let mut joined = |name: &str, values: &[String]| {
        if !values.is_empty() {
            a.push(name.to_string());
            a.push(values.join(","));
        }
    };
    joined("--format-sort", &f.sort);
    joined("--sub-langs", &sub.langs);
    joined("--sponsorblock-mark", &o.sponsorblock.mark);
    joined("--sponsorblock-remove", &o.sponsorblock.remove);

    if let Some((min, max)) = g.wait_for_video {
        a.push("--wait-for-video".into());
        a.push(match max {
            Some(m) => format!("{min}-{m}"),
            None => min.to_string(),
        });
    }
    for (k, v) in &w.headers {
        if !k.is_empty() && !k.contains([':', '\n', '\r']) && !v.contains(['\n', '\r']) {
            a.push("--add-headers".into());
            a.push(format!("{k}:{v}"));
        }
    }
    for (fields, from, to) in &p.replace_in_metadata {
        a.extend(["--replace-in-metadata".into(), fields.clone(), from.clone(), to.clone()]);
    }
    match d.skip_unavailable_fragments {
        Some(true) => a.push("--skip-unavailable-fragments".into()),
        Some(false) => a.push("--abort-on-unavailable-fragments".into()),
        None => {}
    }
    match e.allow_dynamic_mpd {
        Some(true) => a.push("--allow-dynamic-mpd".into()),
        Some(false) => a.push("--ignore-dynamic-mpd".into()),
        None => {}
    }
    Ok(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(args: &[String], name: &str) -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    }

    #[test]
    fn defaults_add_nothing() {
        assert!(to_args(&VideoOptions::default()).unwrap().is_empty());
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn every_group_maps_to_its_flags() {
        let mut o = VideoOptions::default();
        o.general = General {
            live_from_start: true,
            wait_for_video: Some((30, Some(300))),
            mark_watched: true,
            plugin_dirs: vec!["/p".into()],
            preset_alias: Some("mp4".into()),
            no_playlist: true,
        };
        o.network = Network {
            proxy: Some("socks5://127.0.0.1:1080".into()),
            impersonate: Some("chrome".into()),
            source_address: Some("10.0.0.2".into()),
            socket_timeout: Some(20),
            force_ipv4: true,
            force_ipv6: false,
        };
        o.geo = Geo {
            verification_proxy: Some("http://p".into()),
            xff: Some("US".into()),
        };
        o.selection = Selection {
            min_filesize: Some("10M".into()),
            max_filesize: Some("2G".into()),
            date: None,
            date_before: Some("20260101".into()),
            date_after: Some("20250101".into()),
            match_filters: vec!["!is_live".into()],
            break_match_filters: vec!["duration<60".into()],
            age_limit: Some(18),
            max_downloads: Some(5),
            break_on_existing: true,
            download_archive: Some("/arch.txt".into()),
        };
        o.download = Download {
            concurrent_fragments: Some(8),
            retries: Some("infinite".into()),
            fragment_retries: Some("20".into()),
            limit_rate: Some("2M".into()),
            throttled_rate: Some("100K".into()),
            sections: vec!["*10:15-15:00".into()],
            hls_use_mpegts: true,
            buffer_size: Some("16K".into()),
            http_chunk_size: Some("10M".into()),
            playlist_items: Some("1:3".into()),
            skip_unavailable_fragments: Some(false),
            downloader: Some("native".into()),
        };
        o.filesystem = Filesystem {
            output: Some("%(title)s.%(ext)s".into()),
            restrict_filenames: true,
            trim_filenames: Some(120),
            write_description: true,
            write_info_json: true,
            write_comments: true,
            playlist_metafiles: false,
            mtime: false,
            cache: false,
        };
        o.thumbnails = Thumbnails {
            write: true,
            write_all: false,
            convert: Some("jpg".into()),
        };
        o.shortcut.write_link = true;
        o.workarounds = Workarounds {
            headers: vec![("Referer".into(), "https://x/".into()), ("Bad:Name".into(), "v".into())],
            sleep_requests: Some(1.5),
            sleep_interval: Some(2.0),
            max_sleep_interval: Some(5.0),
            legacy_server_connect: true,
            no_check_certificates: false,
        };
        o.format = FormatOptions {
            selector: Some("bv*+ba/b".into()),
            sort: vec!["res:1080".into(), "codec:av1".into()],
            prefer_free: true,
            video_multistreams: true,
            audio_multistreams: true,
            merge_output_format: Some("mkv".into()),
            check_formats: true,
        };
        o.subtitles = Subtitles {
            write: true,
            write_auto: true,
            langs: vec!["en".into(), "de".into()],
            format: Some("srt/best".into()),
            embed: true,
            convert: Some("srt".into()),
        };
        o.authentication = Authentication {
            netrc: true,
            client_certificate: Some("/c.pem".into()),
            client_certificate_key: Some("/k.pem".into()),
            ap_mso: Some("Comcast_SSO".into()),
        };
        o.post = PostProcessing {
            extract_audio: true,
            audio_format: Some("mp3".into()),
            audio_quality: Some("0".into()),
            remux_video: Some("mp4".into()),
            recode_video: None,
            postprocessor_args: vec!["ffmpeg:-threads 2".into()],
            embed_thumbnail: true,
            embed_metadata: true,
            embed_chapters: true,
            embed_info_json: true,
            parse_metadata: vec!["title:%(artist)s - %(title)s".into()],
            replace_in_metadata: vec![("title".into(), "_".into(), " ".into())],
            xattrs: true,
            concat_playlist: Some("always".into()),
            fixup: Some("detect_or_warn".into()),
            exec: Vec::new(),
            split_chapters: true,
            remove_chapters: vec!["Intro".into()],
            force_keyframes_at_cuts: true,
        };
        o.sponsorblock = SponsorBlock {
            mark: vec!["all".into()],
            remove: vec!["sponsor".into(), "selfpromo".into()],
            chapter_title: Some("[SB] %(category_names)l".into()),
            api: Some("https://sponsor.ajay.app".into()),
        };
        o.extractor = Extractor {
            retries: Some("5".into()),
            allow_dynamic_mpd: Some(false),
            hls_split_discontinuity: true,
            args: vec!["youtube:player_client=web".into()],
        };
        let a = to_args(&o).unwrap();
        for f in [
            "--live-from-start",
            "--mark-watched",
            "--no-playlist",
            "--force-ipv4",
            "--break-on-existing",
            "--hls-use-mpegts",
            "--restrict-filenames",
            "--write-description",
            "--write-info-json",
            "--write-comments",
            "--no-write-playlist-metafiles",
            "--no-mtime",
            "--no-cache-dir",
            "--write-thumbnail",
            "--write-link",
            "--legacy-server-connect",
            "--prefer-free-formats",
            "--video-multistreams",
            "--audio-multistreams",
            "--check-formats",
            "--write-subs",
            "--write-auto-subs",
            "--embed-subs",
            "--netrc",
            "--extract-audio",
            "--embed-thumbnail",
            "--embed-metadata",
            "--embed-chapters",
            "--embed-info-json",
            "--xattrs",
            "--split-chapters",
            "--force-keyframes-at-cuts",
            "--hls-split-discontinuity",
            "--abort-on-unavailable-fragments",
            "--ignore-dynamic-mpd",
        ] {
            assert!(a.iter().any(|x| x == f), "{f} missing");
        }
        assert_eq!(pair(&a, "--wait-for-video").as_deref(), Some("30-300"));
        assert_eq!(pair(&a, "--format-sort").as_deref(), Some("res:1080,codec:av1"));
        assert_eq!(pair(&a, "--sub-langs").as_deref(), Some("en,de"));
        assert_eq!(pair(&a, "--sponsorblock-remove").as_deref(), Some("sponsor,selfpromo"));
        assert_eq!(pair(&a, "--socket-timeout").as_deref(), Some("20"));
        assert_eq!(pair(&a, "--impersonate").as_deref(), Some("chrome"));
        assert_eq!(pair(&a, "--download-sections").as_deref(), Some("*10:15-15:00"));
        assert_eq!(
            pair(&a, "--extractor-args").as_deref(),
            Some("youtube:player_client=web")
        );
        assert_eq!(
            a.iter().filter(|x| *x == "--add-headers").count(),
            1,
            "a bad header name is dropped"
        );
        let r = a.iter().position(|x| x == "--replace-in-metadata").unwrap();
        assert_eq!(&a[r + 1..r + 4], ["title", "_", " "]);
    }

    #[test]
    fn unsafe_options_need_confirmation() {
        let mut o = VideoOptions::default();
        o.post.exec = vec!["echo {}".into()];
        o.workarounds.no_check_certificates = true;
        let err = to_args(&o).unwrap_err();
        assert!(
            err.contains("--exec") && err.contains("--no-check-certificates"),
            "{err}"
        );
        o.unsafe_confirmed = true;
        let a = to_args(&o).unwrap();
        assert_eq!(pair(&a, "--exec").as_deref(), Some("echo {}"));
    }
}
