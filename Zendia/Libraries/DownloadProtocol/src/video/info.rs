// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! What `yt-dlp -J` says about a video or a playlist. Every field is optional on the way in: sites leave out what
//! they do not know, and yt-dlp prints `null` for it.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// yt-dlp's JSON is loose: extractors give numbers as strings, ids as numbers, `has_drm` as "maybe", and now and
/// then an impossible value (a negative size). A field that does not fit reads as unknown instead of failing the
/// whole video.
mod lenient {
    use serde::{Deserialize, Deserializer};
    use serde_json::Value;

    fn value<'de, D: Deserializer<'de>>(d: D) -> Result<Value, D::Error> {
        Ok(Value::deserialize(d).unwrap_or(Value::Null))
    }

    fn as_f64(v: &Value) -> Option<f64> {
        match v {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        }
        .filter(|f: &f64| f.is_finite())
    }

    pub fn opt_f64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
        Ok(as_f64(&value(d)?))
    }

    pub fn num_f64<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(as_f64(&value(d)?).unwrap_or(0.0))
    }

    pub fn opt_u64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        Ok(as_f64(&value(d)?)
            .filter(|f| *f >= 0.0 && *f < 1.8e19)
            .map(|f| f as u64))
    }

    pub fn opt_u32<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
        Ok(as_f64(&value(d)?)
            .filter(|f| *f >= 0.0 && *f <= u32::MAX as f64)
            .map(|f| f as u32))
    }

    pub fn opt_i64<'de, D: Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
        Ok(as_f64(&value(d)?).filter(|f| f.abs() < 9.2e18).map(|f| f as i64))
    }

    pub fn opt_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
        Ok(match value(d)? {
            Value::Bool(b) => Some(b),
            Value::Number(n) => n.as_f64().map(|f| f != 0.0),
            // "maybe" (yt-dlp's unsure DRM) and the like: not known.
            _ => None,
        })
    }

    pub fn opt_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Ok(match value(d)? {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(n.to_string()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        })
    }

    pub fn string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        Ok(opt_string(d)?.unwrap_or_default())
    }

    /// A list: `null` or not a list reads as empty, and an entry that does not fit is left out.
    pub fn list<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
        Ok(match value(d)? {
            Value::Array(items) => items
                .into_iter()
                .filter_map(|v| serde_json::from_value(v).ok())
                .collect(),
            _ => Vec::new(),
        })
    }

    /// A map: `null` reads as empty, and an entry that does not fit is left out (headers given as numbers become
    /// text).
    pub fn map<'de, D: Deserializer<'de>, V: serde::de::DeserializeOwned>(
        d: D,
    ) -> Result<std::collections::BTreeMap<String, V>, D::Error> {
        Ok(match value(d)? {
            Value::Object(m) => m
                .into_iter()
                .filter_map(|(k, v)| {
                    let v = match v {
                        Value::Number(n) => Value::String(n.to_string()),
                        other => other,
                    };
                    serde_json::from_value(v).ok().map(|v| (k, v))
                })
                .collect(),
            _ => std::collections::BTreeMap::new(),
        })
    }
}

/// One format of a video: a whole file, a video stream or an audio stream.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Format {
    #[serde(deserialize_with = "lenient::string")]
    pub format_id: String,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub ext: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub format_note: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub vcodec: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub acodec: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub video_ext: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub audio_ext: Option<String>,
    #[serde(deserialize_with = "lenient::opt_u32")]
    pub width: Option<u32>,
    #[serde(deserialize_with = "lenient::opt_u32")]
    pub height: Option<u32>,
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub fps: Option<f64>,
    /// Total, video and audio bit rates, in kbit/s.
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub tbr: Option<f64>,
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub vbr: Option<f64>,
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub abr: Option<f64>,
    #[serde(deserialize_with = "lenient::opt_u64")]
    pub filesize: Option<u64>,
    #[serde(deserialize_with = "lenient::opt_u64")]
    pub filesize_approx: Option<u64>,
    /// `https`, `m3u8_native`, `http_dash_segments`, `rtmp`, …
    #[serde(deserialize_with = "lenient::opt_string")]
    pub protocol: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub manifest_url: Option<String>,
    #[serde(deserialize_with = "lenient::map")]
    pub http_headers: BTreeMap<String, String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub language: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub dynamic_range: Option<String>,
    #[serde(deserialize_with = "lenient::opt_bool")]
    pub has_drm: Option<bool>,
    /// DASH fragments as yt-dlp lists them: an address, or a path below `fragment_base_url`.
    #[serde(deserialize_with = "lenient::opt_string")]
    pub fragment_base_url: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    pub fragments: Vec<Fragment>,
}

/// One fragment of a DASH format.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fragment {
    #[serde(deserialize_with = "lenient::opt_string")]
    pub url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub path: Option<String>,
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub duration: Option<f64>,
}

fn real_codec(c: &Option<String>) -> bool {
    c.as_deref().is_some_and(|c| !c.is_empty() && c != "none")
}

impl Format {
    pub fn has_video(&self) -> bool {
        real_codec(&self.vcodec) || (self.vcodec.is_none() && (self.height.is_some() || real_codec(&self.video_ext)))
    }

    pub fn has_audio(&self) -> bool {
        real_codec(&self.acodec)
            || (self.acodec.is_none()
                && (real_codec(&self.audio_ext)
                    || (self.vcodec.as_deref() == Some("none") && self.abr.is_some_and(|a| a > 0.0))))
    }

    /// The size: stated, approximate, or from the bit rate and the length.
    pub fn estimated_size(&self, duration: Option<f64>) -> Option<u64> {
        self.filesize
            .or(self.filesize_approx)
            .or_else(|| Some((self.tbr? * 1000.0 / 8.0 * duration?) as u64))
    }

    /// Whether Zendia's engine downloads it itself (plain HTTP, HLS or DASH) rather than leaving it to yt-dlp.
    pub fn engine_can_fetch(&self) -> bool {
        matches!(
            self.protocol.as_deref(),
            Some("http" | "https" | "m3u8" | "m3u8_native" | "http_dash_segments")
        ) && self.has_drm != Some(true)
    }
}

/// A subtitle file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleTrack {
    #[serde(deserialize_with = "lenient::opt_string")]
    pub ext: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub name: Option<String>,
}

/// A chapter.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chapter {
    #[serde(deserialize_with = "lenient::num_f64")]
    pub start_time: f64,
    #[serde(deserialize_with = "lenient::num_f64")]
    pub end_time: f64,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub title: Option<String>,
}

/// A thumbnail.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thumbnail {
    #[serde(deserialize_with = "lenient::string")]
    pub url: String,
    #[serde(deserialize_with = "lenient::opt_u32")]
    pub width: Option<u32>,
    #[serde(deserialize_with = "lenient::opt_u32")]
    pub height: Option<u32>,
}

/// An entry of a playlist listed with `--flat-playlist`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    #[serde(deserialize_with = "lenient::opt_string")]
    pub id: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub webpage_url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub title: Option<String>,
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub duration: Option<f64>,
}

/// A video, or a playlist of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoInfo {
    #[serde(deserialize_with = "lenient::opt_string")]
    pub id: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub title: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub extractor: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub extractor_key: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub webpage_url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_f64")]
    pub duration: Option<f64>,
    /// `is_live`, `is_upcoming`, `was_live`, `not_live`, `post_live`.
    #[serde(deserialize_with = "lenient::opt_string")]
    pub live_status: Option<String>,
    #[serde(deserialize_with = "lenient::opt_bool")]
    pub is_live: Option<bool>,
    #[serde(deserialize_with = "lenient::opt_i64")]
    pub release_timestamp: Option<i64>,
    /// A song's own facts, which yt-dlp gives for music (YouTube Music, Bandcamp, …).
    #[serde(deserialize_with = "lenient::opt_string")]
    pub track: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub artist: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub album: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub uploader: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub channel: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub upload_date: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub thumbnail: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    pub thumbnails: Vec<Thumbnail>,
    #[serde(deserialize_with = "lenient::list")]
    pub formats: Vec<Format>,
    #[serde(deserialize_with = "lenient::map")]
    pub subtitles: BTreeMap<String, Vec<SubtitleTrack>>,
    #[serde(deserialize_with = "lenient::map")]
    pub automatic_captions: BTreeMap<String, Vec<SubtitleTrack>>,
    #[serde(deserialize_with = "lenient::list")]
    pub chapters: Vec<Chapter>,
    #[serde(rename = "_type")]
    #[serde(deserialize_with = "lenient::opt_string")]
    pub kind: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    pub entries: Vec<Entry>,
    #[serde(deserialize_with = "lenient::opt_u64")]
    pub playlist_count: Option<u64>,
    /// With a format selector: the formats it chose (a video and an audio), or the single format's own fields below.
    #[serde(deserialize_with = "lenient::list")]
    pub requested_formats: Vec<Format>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub format_id: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub url: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub ext: Option<String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub protocol: Option<String>,
    #[serde(deserialize_with = "lenient::map")]
    pub http_headers: BTreeMap<String, String>,
    #[serde(deserialize_with = "lenient::opt_string")]
    pub fragment_base_url: Option<String>,
    #[serde(deserialize_with = "lenient::list")]
    pub fragments: Vec<Fragment>,
}

impl VideoInfo {
    /// Reads yt-dlp's JSON.
    pub fn parse(json: &str) -> Result<Self, String> {
        serde_json::from_str(json).map_err(|e| format!("yt-dlp said something unexpected: {e}"))
    }

    /// Music rather than a video, as the site describes it: only sound to download, or a track of an album by an
    /// artist. Its default is the sound alone, in the Music folder.
    pub fn is_music(&self) -> bool {
        if self.is_playlist() {
            return false;
        }
        let sound_only = !self.formats.is_empty() && !self.formats.iter().any(Format::has_video);
        let song = self.track.is_some() && self.artist.is_some() && self.album.is_some();
        sound_only || song
    }

    pub fn is_playlist(&self) -> bool {
        matches!(self.kind.as_deref(), Some("playlist" | "multi_video")) || !self.entries.is_empty()
    }

    pub fn is_live(&self) -> bool {
        self.is_live == Some(true) || self.live_status.as_deref() == Some("is_live")
    }

    pub fn is_upcoming(&self) -> bool {
        self.live_status.as_deref() == Some("is_upcoming")
    }

    /// The largest thumbnail.
    pub fn best_thumbnail(&self) -> Option<&str> {
        self.thumbnails
            .iter()
            .max_by_key(|t| t.width.unwrap_or(0) * t.height.unwrap_or(0))
            .map(|t| t.url.as_str())
            .or(self.thumbnail.as_deref())
    }

    /// The tallest video there is.
    pub fn max_height(&self) -> Option<u32> {
        self.formats
            .iter()
            .filter(|f| f.has_video())
            .filter_map(|f| f.height)
            .max()
    }

    /// The formats a selector chose.
    pub fn chosen_formats(&self) -> Vec<Format> {
        if !self.requested_formats.is_empty() {
            return self.requested_formats.clone();
        }
        let Some(id) = self.format_id.clone() else {
            return Vec::new();
        };
        let mut f = self
            .formats
            .iter()
            .find(|f| f.format_id == id)
            .cloned()
            .unwrap_or_default();
        f.format_id = id;
        f.url = self.url.clone().or(f.url);
        f.ext = self.ext.clone().or(f.ext);
        f.protocol = self.protocol.clone().or(f.protocol);
        if !self.http_headers.is_empty() {
            f.http_headers = self.http_headers.clone();
        }
        if !self.fragments.is_empty() {
            f.fragments = self.fragments.clone();
            f.fragment_base_url = self.fragment_base_url.clone();
        }
        vec![f]
    }

    /// Subtitle languages: (language, automatic).
    pub fn subtitle_languages(&self) -> Vec<(String, bool)> {
        let mut out: Vec<(String, bool)> = self.subtitles.keys().map(|l| (l.clone(), false)).collect();
        out.extend(
            self.automatic_captions
                .keys()
                .filter(|l| !self.subtitles.contains_key(*l))
                .map(|l| (l.clone(), true)),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_and_a_playlist_are_read_with_nulls() {
        let json = r#"{"id":"abc","title":"A talk","duration":600.5,"live_status":"not_live",
            "formats":[{"format_id":"140","ext":"m4a","vcodec":"none","acodec":"mp4a.40.2","abr":128,"protocol":"https","url":"https://x/a"},
                       {"format_id":"137","ext":"mp4","vcodec":"avc1","acodec":"none","height":1080,"tbr":4000.0,"filesize":null,"protocol":"https"},
                       {"format_id":"hls-720","ext":"mp4","height":720,"protocol":"m3u8_native","has_drm":false}],
            "subtitles":{"en":[{"ext":"vtt","url":"https://x/en.vtt"}]},"automatic_captions":{"en":[],"de":[]},
            "thumbnails":[{"url":"s","width":120,"height":90},{"url":"l","width":1280,"height":720}],
            "chapters":[{"start_time":0,"end_time":60,"title":"Intro"}],"unknown_field":{"x":1}}"#;
        let v = VideoInfo::parse(json).unwrap();
        assert!(!v.is_playlist() && !v.is_live());
        assert_eq!(v.max_height(), Some(1080));
        assert_eq!(v.best_thumbnail(), Some("l"));
        assert_eq!(
            v.subtitle_languages(),
            vec![("en".to_string(), false), ("de".to_string(), true)]
        );
        let video = &v.formats[1];
        assert!(video.has_video() && !video.has_audio());
        assert_eq!(video.estimated_size(v.duration), Some(300_250_000));
        assert!(v.formats[2].has_video() && v.formats[2].engine_can_fetch());
        let list = VideoInfo::parse(
            r#"{"_type":"playlist","title":"L","entries":[{"id":"1","url":"u1"},{"id":"2","title":null}]}"#,
        )
        .unwrap();
        assert!(list.is_playlist());
        assert_eq!(list.entries.len(), 2);
    }

    #[test]
    fn audio_only_formats_without_acodec_are_recognized() {
        // X/Twitter HLS audio tracks report `vcodec: "none"`, `acodec: null`, `audio_ext: "mp4"`.
        let info = VideoInfo::parse(
            r#"{"id":"1","title":"Clip","duration":20.0,
                "formats":[
                    {"format_id":"hls-audio-128000-Audio","ext":"mp4","vcodec":"none","acodec":null,"audio_ext":"mp4","video_ext":"none","abr":128,"tbr":128,"protocol":"m3u8_native"},
                    {"format_id":"hls-1148","ext":"mp4","vcodec":"avc1.640032","acodec":"none","audio_ext":"none","video_ext":"mp4","height":1080,"tbr":1148,"protocol":"m3u8_native"},
                    {"format_id":"sb0","ext":"mhtml","vcodec":"none","acodec":"none","audio_ext":"none","video_ext":"none"}
                ]}"#,
        )
        .unwrap();
        assert!(info.formats[0].has_audio() && !info.formats[0].has_video());
        assert!(info.formats[1].has_video() && !info.formats[1].has_audio());
        assert!(!info.formats[2].has_audio() && !info.formats[2].has_video());
        assert!(!info.is_music());
        let p = crate::video::choices::picks(&info);
        assert!(p.iter().find(|x| x.id == "audio").unwrap().available);
        assert!(p.iter().find(|x| x.id == "mp3").unwrap().available);
        assert!(p.iter().find(|x| x.id == "1080p").unwrap().available);
    }
}

#[cfg(test)]
mod lenient_tests {
    use super::*;

    #[test]
    fn music_is_sound_alone_or_a_song() {
        let video = VideoInfo::parse(
            r#"{"title": "A talk", "formats": [{"format_id": "1", "vcodec": "avc1", "acodec": "mp4a"}]}"#,
        )
        .unwrap();
        assert!(!video.is_music());
        let sound = VideoInfo::parse(
            r#"{"title": "A set", "formats": [{"format_id": "a", "vcodec": "none", "acodec": "opus"}]}"#,
        )
        .unwrap();
        assert!(sound.is_music());
        let song = VideoInfo::parse(
            r#"{"title": "Teh Hijau", "track": "Teh Hijau", "artist": "Fourtwnty", "album": "Lelaku",
                "formats": [{"format_id": "1", "vcodec": "avc1", "acodec": "mp4a"}]}"#,
        )
        .unwrap();
        assert!(song.is_music());
        let titled_only = VideoInfo {
            track: Some("x".into()),
            ..video.clone()
        };
        assert!(!titled_only.is_music(), "a track name alone is not enough");
    }

    #[test]
    fn loose_fields_read_as_unknown_not_as_a_failure() {
        // From Wikimedia Commons (a negative size estimate) and other extractors' habits.
        let info = VideoInfo::parse(
            r#"{"id": 12345, "title": "Sintel", "duration": "888.0", "is_live": false,
                "thumbnails": null, "subtitles": null, "chapters": [{"start_time": 0, "end_time": "10"}, "junk"],
                "formats": [{"format_id": 1, "ext": "webm", "height": "818", "width": 1920.0, "fragments": null,
                             "filesize_approx": -111004, "tbr": "4000", "has_drm": "maybe"}]}"#,
        )
        .unwrap();
        assert_eq!(info.id.as_deref(), Some("12345"));
        assert_eq!(info.duration, Some(888.0));
        let f = &info.formats[0];
        assert_eq!((f.format_id.as_str(), f.height, f.width), ("1", Some(818), Some(1920)));
        assert_eq!(f.filesize_approx, None);
        assert_eq!(f.has_drm, None);
        assert_eq!(f.tbr, Some(4000.0));
        assert!(info.thumbnails.is_empty() && info.subtitles.is_empty() && f.fragments.is_empty());
        assert_eq!(info.chapters.len(), 1, "the entry that is not a chapter is left out");
    }
}
