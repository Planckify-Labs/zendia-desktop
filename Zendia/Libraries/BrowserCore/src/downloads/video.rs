// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Video downloads in the core: the video panel (resolving, the picks, the options for this download, a playlist's
//! ticks), the helper programs' state for Settings, and the video defaults.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zendia_download_protocol::video::choices::{Pick, picks};
use zendia_download_protocol::video::info::VideoInfo;
use zendia_download_protocol::video::job::HelperState;
use zendia_download_protocol::video::options::VideoOptions;

/// Settings -> Downloads -> Video and Helpers.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoPrefs {
    /// Every yt-dlp option, as each new video download starts.
    pub defaults: VideoOptions,
    /// The pick a new video starts with.
    pub pick: String,
    /// Fetch streams with Zendia's engine when the job allows it.
    pub use_engine: bool,
    /// Look for a newer yt-dlp once a day.
    pub check_updates: bool,
    /// Programs the person chose instead of Zendia's or the system's, by helper name.
    pub own: BTreeMap<String, String>,
    /// Send the site's cookies from the browser with each run.
    pub browser_cookies: bool,
    /// Install missing helpers (and yt-dlp's updates) without asking: yt-dlp, ffmpeg and a JavaScript runtime when
    /// the download server starts, gallery-dl when a gallery first needs it.
    pub auto_install: bool,
}

impl Default for VideoPrefs {
    fn default() -> Self {
        Self {
            defaults: VideoOptions::default(),
            pick: "best".into(),
            use_engine: true,
            check_updates: true,
            own: BTreeMap::new(),
            browser_cookies: true,
            auto_install: true,
        }
    }
}

/// Where the panel stands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum VideoPhase {
    Resolving,
    Ready,
    Failed {
        message: String,
    },
    /// yt-dlp found no video: gallery-dl is asked whether the address is a gallery of pictures.
    CheckingGallery,
    /// A gallery gallery-dl reads (its extractor's name).
    Gallery {
        extractor: String,
    },
    /// A helper this needs is being installed by itself (the first time only); the panel goes on when it is ready.
    Preparing {
        helper: String,
    },
}

/// The video panel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoPanel {
    pub request_id: u64,
    pub url: String,
    pub phase: VideoPhase,
    pub info: Option<Box<VideoInfo>>,
    pub picks: Vec<Pick>,
    pub pick: String,
    /// A format id chosen in the table instead of a pick.
    pub format: Option<String>,
    /// This download's options (from the defaults, changed here).
    pub options: VideoOptions,
    pub folder: String,
    /// A playlist's ticked entries, by index.
    pub ticked: Vec<usize>,
    /// A gallery: the first this many files only.
    #[serde(default)]
    pub gallery_limit: Option<u32>,
    /// The address's own video, when it names one (shown first).
    #[serde(default)]
    pub single: Option<Box<VideoInfo>>,
    /// The playlist the address also names (YouTube's `watch?v=…&list=…`, a Mix), once yt-dlp listed it.
    #[serde(default)]
    pub playlist: Option<Box<VideoInfo>>,
    /// The panel shows that playlist instead of the video.
    #[serde(default)]
    pub whole_playlist: bool,
    /// The look-up of that playlist, while it runs.
    #[serde(default)]
    pub playlist_request: Option<u64>,
    /// The person chose the folder: it no longer follows the choice (Video for a video, Music for sound).
    #[serde(default)]
    pub folder_chosen: bool,
    /// Opened from a video/audio element (overlay button or media context menu): never hijacked into a picture
    /// gallery when yt-dlp finds no video at the address.
    #[serde(default)]
    pub from_video: bool,
    /// Enclosing tab address (used as `Referer` for stream fallbacks and for feed hints).
    #[serde(default)]
    pub page_url: Option<String>,
    /// Referer header to pass when downloading `url` (set for raw HLS/DASH stream fallbacks).
    #[serde(default)]
    pub referer: Option<String>,
    /// HLS/DASH playlist URLs detected on the page for automatic or manual fallback.
    #[serde(default)]
    pub stream_urls: Vec<String>,
    /// Original URL requested before an automatic stream fallback replaced `url`.
    #[serde(default)]
    pub original_url: Option<String>,
    /// Whether an automatic fallback to `stream_urls[0]` has already been tried for this panel.
    #[serde(default)]
    pub stream_fallback_tried: bool,
}

/// A folder name from a title (a playlist's): no path separators or control characters, not too long.
pub fn folder_name(title: &str) -> String {
    let name: String = title
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let name = name.trim().trim_matches('.').trim().to_string();
    if name.is_empty() { "Playlist".into() } else { name }
}

/// The options for looking up, or downloading, the one video an address names, even when it also names a playlist.
pub fn one_video(mut options: VideoOptions) -> VideoOptions {
    options.general.no_playlist = true;
    options
}

/// A gallery's folder name, from its address: the last part of the path, decoded ("Category:Birds_of_Asia" gives
/// "Category - Birds of Asia"), else the host.
pub fn gallery_name(url: &str) -> String {
    let Ok(u) = url::Url::parse(url) else {
        return "Gallery".into();
    };
    let last = u
        .path_segments()
        .and_then(|mut s| s.rfind(|p| !p.is_empty()).map(str::to_string))
        .unwrap_or_default();
    let decoded = percent_decode(&last).replace('_', " ").replace(':', " - ");
    let name = decoded.trim();
    if name.is_empty() {
        u.host_str().unwrap_or("Gallery").to_string()
    } else {
        name.to_string()
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl VideoPanel {
    /// yt-dlp's selector and the sound format for what is chosen.
    pub fn selection(&self) -> (String, Option<String>) {
        if let Some(f) = &self.format {
            return (f.clone(), None);
        }
        self.picks
            .iter()
            .find(|p| p.id == self.pick)
            .map(|p| (p.selector.clone(), p.extract_audio.clone()))
            .unwrap_or_else(|| ("bv*+ba/b".into(), None))
    }

    /// Whether what is chosen is sound alone (an audio pick, or an audio-only format from the table).
    pub fn is_sound(&self) -> bool {
        if let Some(id) = &self.format {
            return self
                .info
                .as_ref()
                .and_then(|i| i.formats.iter().find(|f| f.format_id == *id))
                .is_some_and(|f| !f.has_video());
        }
        let (selector, extract) = self.selection();
        extract.is_some() || selector.starts_with("ba")
    }

    /// Music: the video, or, for a playlist, the video it was opened from.
    pub fn is_music(&self) -> bool {
        self.single
            .as_ref()
            .or(self.info.as_ref())
            .is_some_and(|i| i.is_music())
    }

    /// Fills in what yt-dlp found: the picks, and a playlist's entries all ticked. Music starts on its sound (M4A,
    /// which every player reads).
    pub fn resolved(&mut self, info: VideoInfo) {
        self.picks = picks(&info);
        if !self.picks.iter().any(|p| p.id == self.pick && p.available) {
            self.pick = "best".into();
        }
        if info.is_music()
            && let Some(sound) = ["m4a", "audio"]
                .into_iter()
                .find(|id| self.picks.iter().any(|p| p.id == *id && p.available))
        {
            self.pick = sound.to_string();
        }
        self.ticked = (0..info.entries.len()).collect();
        self.info = Some(Box::new(info));
        self.phase = VideoPhase::Ready;
    }
}

/// What the panel changes for this download: its options and folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoPanelOptions {
    pub options: VideoOptions,
    pub folder: Option<String>,
}

/// A video or sound player under the pointer, for the download button over it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaHover {
    pub tab_id: crate::model::TabId,
    /// Its box, as fractions of the tab's viewport.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// The file it plays, when it plays one (a stream shows none).
    pub src: Option<String>,
    /// Enclosing post or card permalink on feed pages (e.g. an X `/status/<id>` post inside `x.com/home`).
    #[serde(default)]
    pub item_url: Option<String>,
    /// HLS/DASH playlist URLs the page fetched, ordered by likelihood for this player.
    #[serde(default)]
    pub stream_urls: Vec<String>,
    pub is_video: bool,
    pub video_height: Option<u32>,
    /// DRM: nothing may save it.
    pub protected: bool,
    /// The page looks dark; `None` when it says nothing (the browser's theme decides).
    pub page_dark: Option<bool>,
    /// The corner of the video free of the page's own buttons (`top-right` when none is given).
    #[serde(default)]
    pub corner: Option<String>,
}

impl MediaHover {
    /// The address yt-dlp should look up for this player: the enclosing post's permalink on a feed, else the tab's
    /// own address.
    pub fn target_url<'a>(&'a self, page: &'a str) -> &'a str {
        self.item_url
            .as_deref()
            .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
            .unwrap_or(page)
    }

    /// What the button says.
    pub fn label(&self) -> String {
        if self.protected {
            return "Protected video · can't be saved".into();
        }
        let what = if self.is_video {
            "Download video"
        } else {
            "Download sound"
        };
        match (self.src.is_some(), self.video_height) {
            (true, Some(h)) if h > 0 => format!("{what} · {h}p"),
            _ => what.to_string(),
        }
    }
}

/// What the button over a video knows about its page: being looked up, the qualities found, or why not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ButtonLookup {
    Looking {
        page: String,
    },
    Ready {
        page: String,
        /// The address yt-dlp actually resolved (`None` when it is `page` itself; a playlist URL on stream fallback).
        #[serde(default)]
        resolved_url: Option<String>,
        /// Referer header required when fetching `resolved_url` (set for stream fallbacks).
        #[serde(default)]
        referer: Option<String>,
        title: Option<String>,
        picks: Vec<Pick>,
        /// The video's best quality, as players name it ("1080p", "4K").
        #[serde(default)]
        best: Option<String>,
    },
    Failed {
        page: String,
        message: String,
    },
}

impl ButtonLookup {
    pub fn page(&self) -> &str {
        match self {
            Self::Looking { page } | Self::Ready { page, .. } | Self::Failed { page, .. } => page,
        }
    }

    /// The best video quality found ("1080p", "4K"), for the button's label.
    pub fn best_label(&self) -> Option<String> {
        match self {
            Self::Ready { best, .. } => best.clone(),
            _ => None,
        }
    }

    /// How players name a height: "4K" from 2160 up, else "1080p" and the like.
    pub fn quality_name(height: u32) -> String {
        if height >= 2160 {
            "4K".to_string()
        } else {
            format!("{height}p")
        }
    }
}

/// The helper programs for Settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HelpersView {
    pub helpers: Vec<HelperState>,
    /// Installs running: done and total bytes.
    pub installing: BTreeMap<String, (u64, Option<u64>)>,
    /// The last word on each helper (installed, failed and why, an update).
    pub notes: BTreeMap<String, String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_download_protocol::video::info::Format;

    #[test]
    fn the_panel_follows_what_was_resolved() {
        let mut panel = VideoPanel {
            request_id: 1,
            url: "https://vimeo.com/1".into(),
            phase: VideoPhase::Resolving,
            info: None,
            picks: Vec::new(),
            pick: "2160p".into(),
            format: None,
            options: VideoOptions::default(),
            folder: "/dl".into(),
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
        panel.resolved(VideoInfo {
            formats: vec![Format {
                format_id: "v".into(),
                height: Some(720),
                vcodec: Some("avc1".into()),
                acodec: Some("mp4a".into()),
                ..Format::default()
            }],
            ..VideoInfo::default()
        });
        assert_eq!(panel.pick, "best", "a pick the video cannot give falls back");
        assert_eq!(panel.selection().0, "bv*+ba/b");
        panel.pick = "mp3".into();
        assert_eq!(panel.selection(), ("ba/b".into(), Some("mp3".into())));
        panel.format = Some("22".into());
        assert_eq!(panel.selection().0, "22");
        assert_eq!(
            gallery_name("https://commons.wikimedia.org/wiki/Category:Featured_pictures_of_birds"),
            "Category - Featured pictures of birds"
        );
        assert_eq!(
            gallery_name("https://www.flickr.com/photos/someone/albums/7215/"),
            "7215"
        );
        assert_eq!(gallery_name("https://imgur.com/"), "imgur.com");
    }
}
