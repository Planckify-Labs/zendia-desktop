// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A few clear quality picks, computed from a video's formats, each with yt-dlp's format selector and an estimate
//! of the size.

use crate::video::info::{Format, VideoInfo};
use serde::{Deserialize, Serialize};

/// One pick.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub id: String,
    pub label: String,
    /// yt-dlp's `-f` selector.
    pub selector: String,
    /// Converts the sound to this format (`mp3`, `m4a`, `opus`) with `-x`.
    pub extract_audio: Option<String>,
    pub estimate: Option<u64>,
    /// The video has it (a 2160p pick on a 1080p video does not).
    pub available: bool,
    /// The file's likely extension: the container the chosen streams go into, or the converted sound's format.
    #[serde(default)]
    pub ext: Option<String>,
}

/// The container that streams with these extensions go into without re-encoding (yt-dlp's choice): MP4 for
/// MP4 and M4A, WebM for WebM alone, else Matroska. `wanted` (yt-dlp's `--merge-output-format`) wins.
pub fn container(exts: &[&str], wanted: Option<&str>) -> String {
    if let Some(w) = wanted.filter(|w| !w.is_empty()) {
        return w.to_string();
    }
    match exts {
        [] => "mp4".into(),
        [one] if *one == "m3u8" || *one == "ts" => "mp4".into(),
        [one] => one.to_string(),
        many if many.iter().all(|e| matches!(*e, "mp4" | "m4a" | "m4v")) => "mp4".into(),
        many if many.iter().all(|e| *e == "webm") => "webm".into(),
        _ => "mkv".into(),
    }
}

/// yt-dlp's default preference among video codecs (higher is better).
fn vcodec_rank(f: &Format) -> u8 {
    let c = f.vcodec.as_deref().unwrap_or_default();
    if c.starts_with("av01") || c == "av1" {
        5
    } else if c.starts_with("vp9") || c.starts_with("vp09") {
        4
    } else if c.starts_with("hev") || c.starts_with("hvc") || c.starts_with("h265") {
        3
    } else if c.starts_with("avc") || c.starts_with("h264") {
        2
    } else {
        1
    }
}

/// yt-dlp's default preference among audio codecs (higher is better).
fn acodec_rank(f: &Format) -> u8 {
    let c = f.acodec.as_deref().unwrap_or_default();
    match c.split('.').next().unwrap_or_default() {
        "flac" => 9,
        "alac" => 8,
        "wav" | "pcm" => 7,
        "opus" => 6,
        "vorbis" => 5,
        "aac" => 4,
        "mp4a" => 3,
        "mp3" => 2,
        _ => 1,
    }
}

const HEIGHTS: [u32; 5] = [2160, 1440, 1080, 720, 480];

fn best_audio(formats: &[Format]) -> Option<&Format> {
    formats
        .iter()
        .filter(|f| f.has_audio() && !f.has_video())
        .max_by(|a, b| {
            acodec_rank(a).cmp(&acodec_rank(b)).then(
                a.abr
                    .or(a.tbr)
                    .unwrap_or(0.0)
                    .total_cmp(&b.abr.or(b.tbr).unwrap_or(0.0)),
            )
        })
}

fn best_video_up_to(formats: &[Format], height: Option<u32>) -> Option<&Format> {
    formats
        .iter()
        .filter(|f| f.has_video() && height.is_none_or(|h| f.height.is_some_and(|fh| fh <= h)))
        .max_by(|a, b| {
            (a.height.unwrap_or(0), vcodec_rank(a), a.tbr.unwrap_or(0.0) as u64).cmp(&(
                b.height.unwrap_or(0),
                vcodec_rank(b),
                b.tbr.unwrap_or(0.0) as u64,
            ))
        })
}

/// The height a player names a format by: a wide film's 1920×818 is "1080p".
fn label_height(f: &Format) -> Option<u32> {
    let h = f.height?;
    Some(h.max(f.width.map(|w| w * 9 / 16).unwrap_or(0)))
}

/// The likely extension of a video pick's file.
fn video_ext(info: &VideoInfo, height: Option<u32>) -> Option<String> {
    let v = best_video_up_to(&info.formats, height)?;
    let mut exts = vec![v.ext.as_deref().unwrap_or("mp4")];
    if !v.has_audio()
        && let Some(a) = best_audio(&info.formats)
    {
        exts.push(a.ext.as_deref().unwrap_or("m4a"));
    }
    Some(container(&exts, None))
}

fn estimate(info: &VideoInfo, height: Option<u32>) -> Option<u64> {
    let v = best_video_up_to(&info.formats, height)?;
    let mut total = v.estimated_size(info.duration)?;
    if !v.has_audio() {
        total += best_audio(&info.formats)
            .and_then(|a| a.estimated_size(info.duration))
            .unwrap_or(0);
    }
    Some(total)
}

/// The picks for a video.
pub fn picks(info: &VideoInfo) -> Vec<Pick> {
    let max = info.max_height();
    let mut out = vec![Pick {
        id: "best".into(),
        label: "Best".into(),
        selector: "bv*+ba/b".into(),
        extract_audio: None,
        estimate: estimate(info, None),
        available: !info.formats.is_empty(),
        ext: video_ext(info, None),
    }];
    for h in HEIGHTS {
        out.push(Pick {
            id: format!("{h}p"),
            label: if h == 2160 { "4K".into() } else { format!("{h}p") },
            selector: format!("bv*[height<={h}]+ba/b[height<={h}]"),
            extract_audio: None,
            estimate: estimate(info, Some(h)),
            // Offered when a format reaches about that height (1072p counts as 1080p); a 1440p pick on a video with
            // only 1080p and 1744p would give the 1080p one again.
            available: max.is_some()
                && best_video_up_to(&info.formats, Some(h))
                    .and_then(label_height)
                    .is_some_and(|fh| fh * 10 >= h * 9),
            ext: video_ext(info, Some(h)),
        });
    }
    let audio = best_audio(&info.formats).and_then(|a| a.estimated_size(info.duration));
    let has_sound = info.formats.iter().any(Format::has_audio);
    out.push(Pick {
        id: "audio".into(),
        label: "Audio".into(),
        selector: "ba/b".into(),
        extract_audio: None,
        estimate: audio,
        available: has_sound,
        ext: best_audio(&info.formats).and_then(|a| a.ext.clone()),
    });
    for (id, label) in [("mp3", "MP3"), ("m4a", "M4A"), ("opus", "Opus")] {
        out.push(Pick {
            id: id.into(),
            label: label.into(),
            selector: "ba/b".into(),
            extract_audio: Some(id.into()),
            estimate: audio,
            available: has_sound,
            ext: Some(id.into()),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(id: &str, h: Option<u32>, vcodec: &str, acodec: &str, tbr: f64) -> Format {
        Format {
            format_id: id.into(),
            height: h,
            vcodec: Some(vcodec.into()),
            acodec: Some(acodec.into()),
            tbr: Some(tbr),
            abr: (acodec != "none").then_some(tbr),
            ..Format::default()
        }
    }

    #[test]
    fn picks_follow_the_formats() {
        let info = VideoInfo {
            duration: Some(100.0),
            formats: vec![
                f("a", None, "none", "opus", 160.0),
                f("v480", Some(480), "vp9", "none", 1000.0),
                f("v1080", Some(1080), "vp9", "none", 4000.0),
            ],
            ..VideoInfo::default()
        };
        let p = picks(&info);
        let by = |id: &str| p.iter().find(|x| x.id == id).unwrap().clone();
        assert!(by("1080p").available && !by("1440p").available && !by("2160p").available);
        assert_eq!(by("1080p").estimate, Some(50_000_000 + 2_000_000));
        assert_eq!(by("480p").estimate, Some(12_500_000 + 2_000_000));
        assert_eq!(by("mp3").extract_audio.as_deref(), Some("mp3"));
        assert_eq!(by("720p").selector, "bv*[height<=720]+ba/b[height<=720]");
        assert!(by("audio").available);
        assert_eq!(by("mp3").ext.as_deref(), Some("mp3"));
        // As yt-dlp picks for YouTube's first video: AV1 (in MP4) over H.264 at the same height, Opus (WebM) over
        // AAC, so the pair goes into Matroska.
        let mut zoo = VideoInfo {
            formats: vec![
                f("394", Some(240), "av01.0.00M.08", "none", 80.0),
                f("133", Some(240), "avc1.4d4015", "none", 110.0),
                f("251", None, "none", "opus", 130.0),
                f("140", None, "none", "mp4a.40.2", 129.0),
            ],
            ..VideoInfo::default()
        };
        for (fmt, ext) in zoo.formats.iter_mut().zip(["mp4", "mp4", "webm", "m4a"]) {
            fmt.ext = Some(ext.into());
        }
        assert_eq!(picks(&zoo)[0].ext.as_deref(), Some("mkv"));
        assert_eq!(container(&["mp4", "m4a"], None), "mp4");
        assert_eq!(container(&["webm", "webm"], None), "webm");
        assert_eq!(container(&["mp4", "webm"], Some("mp4")), "mp4");
    }
}
