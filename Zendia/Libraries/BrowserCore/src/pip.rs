/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Picture-in-Picture state, eligibility rules, window geometry, and auto-PiP suppression.
//!
//! Geometry follows the W3C Picture-in-Picture recommendation and Ladybird's `WebView::PictureInPictureWindow`:
//! a floating window sized between a minimum (240×100, keeping aspect ratio) and half the screen, opening at a
//! quarter of the screen's width in the bottom-right corner and staying anchored to its nearest corner on video
//! aspect changes.

use crate::model::TabId;
use std::collections::HashSet;

/// Margin from the screen edge when placing a new PiP window (px).
pub const PIP_SCREEN_EDGE_MARGIN: i32 = 16;

/// Width of the edge resize grab zone around the frameless PiP window (px).
pub const PIP_RESIZE_MARGIN: i32 = 6;

/// Minimum PiP window width (px).
pub const PIP_MIN_WIDTH: i32 = 240;

/// Minimum PiP window height (px).
pub const PIP_MIN_HEIGHT: i32 = 100;

/// Minimum video duration (seconds) for the hover toggle (`media.videocontrols.picture-in-picture.video-toggle.min-video-secs`).
pub const PIP_TOGGLE_MIN_VIDEO_SECS: f64 = 45.0;

/// Minimum video rendered dimension (CSS px) for PiP toggle eligibility (`MIN_VIDEO_DIMENSION` in Firefox).
pub const PIP_TOGGLE_MIN_DIMENSION_PX: f32 = 140.0;

/// Delay (ms) before automatically closing PiP after its source video disappears (`auto-close.timeoutMs`).
pub const PIP_AUTO_CLOSE_TIMEOUT_MS: u64 = 1000;

/// Default seek step (seconds) for PiP backward/forward controls (`SEEK_TIME_SECS` in Firefox).
pub const PIP_SEEK_STEP_SECS: f32 = 5.0;

/// Preset playback rates offered in the PiP player's speed popover.
pub const PIP_PLAYBACK_RATES: &[f32] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

/// Subtitle font sizes supported by the PiP player (`display-text-tracks.size`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PipSubtitleSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl PipSubtitleSize {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "small" => Some(Self::Small),
            "medium" => Some(Self::Medium),
            "large" => Some(Self::Large),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "Small",
            Self::Medium => "Medium",
            Self::Large => "Large",
        }
    }
}

/// Control actions triggered from the PiP window's glass overlay or keyboard shortcuts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PipControlAction {
    TogglePlay,
    SeekBack,
    SeekForward,
    Seek(f32),
    ToggleMute,
    SetVolume(f32),
    SetPlaybackRate(f32),
    ToggleSubtitles,
    SetSubtitleSize(PipSubtitleSize),
    ToggleFullscreen,
}

impl PipControlAction {
    pub fn command_name(self) -> &'static str {
        match self {
            Self::TogglePlay => "pip.play_pause",
            Self::SeekBack => "pip.seek_back",
            Self::SeekForward => "pip.seek_forward",
            Self::Seek(_) => "pip.seek",
            Self::ToggleMute => "pip.toggle_mute",
            Self::SetVolume(_) => "pip.set_volume",
            Self::SetPlaybackRate(_) => "pip.set_playback_rate",
            Self::ToggleSubtitles => "pip.toggle_subtitles",
            Self::SetSubtitleSize(_) => "pip.set_subtitle_size",
            Self::ToggleFullscreen => "pip.toggle_fullscreen",
        }
    }
}

/// Summary of `<video>` elements currently present in a tab, reported by the Automation World.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabVideoInfo {
    /// Count of videos eligible for PiP (respecting `disablePictureInPicture`).
    pub eligible_pip_count: u32,
    /// Count of videos that have `disablePictureInPicture` set.
    pub disabled_pip_count: u32,
    /// True if any video in the tab is currently playing.
    pub has_playing_video: bool,
    /// True if any unmuted video in the tab is currently playing (for auto-PiP).
    pub has_unmuted_playing_video: bool,
    /// True if any visible or fullscreen video is currently playing (for screen wake lock).
    pub has_visible_playing_video: bool,
    /// True while a video in this tab is currently in Picture-in-Picture.
    pub is_in_pip: bool,
    /// Duration of the primary video in seconds, if known and finite.
    pub duration_secs: Option<f64>,
    /// Intrinsic dimensions of the primary video, if known.
    pub video_size: Option<(u32, u32)>,
}

impl TabVideoInfo {
    /// Whether the address bar / site panel should show the Picture-in-Picture button for this tab.
    pub fn shows_urlbar_pip_button(&self, respect_disable_pip: bool) -> bool {
        if self.is_in_pip {
            return true;
        }
        if self.eligible_pip_count > 0 || self.has_playing_video {
            return true;
        }
        !respect_disable_pip && self.disabled_pip_count > 0
    }

    /// Whether a video in this tab can enter PiP (respecting `disablePictureInPicture` when configured).
    pub fn can_enter_pip(&self, respect_disable_pip: bool) -> bool {
        if self.is_in_pip {
            return true;
        }
        if self.eligible_pip_count > 0 {
            return true;
        }
        !respect_disable_pip && self.disabled_pip_count > 0
    }
}

/// State of the floating PiP toggle button hovering on the right edge of a video (≥ 45 s).
#[derive(Clone, Debug, PartialEq)]
pub struct PipHoverToggle {
    pub tab_id: TabId,
    /// Video bounds as fractions of the viewport `(x, y, width, height)` in `0.0..=1.0`.
    pub video_rect: (f32, f32, f32, f32),
    /// Video duration in seconds (always `>= 45.0` or infinite for live streams).
    pub duration_secs: f64,
    /// Opaque element identifier inside the page's Automation World.
    pub video_ref: u64,
    /// Whether the page looks dark, to tune Clear vs Regular glass.
    pub page_dark: Option<bool>,
}

/// Active Picture-in-Picture window state owned by the browser core.
#[derive(Clone, Debug, PartialEq)]
pub struct PipSession {
    pub pip_view_id: u64,
    pub owner_tab_id: TabId,
    pub owner_view_id: u64,
    pub video_size: (i32, i32),
    pub window_size: (i32, i32),
    pub title: String,
    pub is_playing: bool,
    pub is_muted: bool,
    pub volume: f32,
    pub position_secs: f32,
    pub duration_secs: Option<f32>,
    pub is_live: bool,
    pub playback_rate: f32,
    pub has_subtitles: bool,
    pub subtitles_enabled: bool,
    pub subtitle_font_size: PipSubtitleSize,
    /// The video's captions showing now (one cue a line), drawn over the window's frames; empty when none.
    pub subtitle_text: String,
    pub is_fullscreen: bool,
    pub hidden: bool,
    pub opened_by_auto_pip: bool,
    /// The window shows a document of its own (`documentPictureInPicture.requestWindow()`), not a video: its page is
    /// used as a page, with no video controls; `video_size` is the size the page asked for.
    pub is_document: bool,
}

impl PipSession {
    pub fn new(pip_view_id: u64, owner_tab_id: TabId, owner_view_id: u64, video_size: (i32, i32)) -> Self {
        let window_size = initial_size(video_size, (1920, 1080));
        Self {
            pip_view_id,
            owner_tab_id,
            owner_view_id,
            video_size,
            window_size,
            title: "Picture-in-Picture".to_string(),
            is_playing: true,
            is_muted: false,
            volume: 1.0,
            position_secs: 0.0,
            duration_secs: None,
            is_live: false,
            playback_rate: 1.0,
            has_subtitles: false,
            subtitles_enabled: false,
            subtitle_font_size: PipSubtitleSize::Medium,
            subtitle_text: String::new(),
            is_fullscreen: false,
            hidden: false,
            opened_by_auto_pip: false,
            is_document: false,
        }
    }

    pub fn has_seekable_duration(&self) -> bool {
        !self.is_live
            && self
                .duration_secs
                .is_some_and(|d| d.is_finite() && d > 0.0 && d < crate::media::LIVESTREAM_DURATION_THRESHOLD_SECS)
    }

    /// Applies an optimistic local update for a PiP control so the overlay responds immediately.
    pub fn apply_control(&mut self, action: PipControlAction) {
        match action {
            PipControlAction::TogglePlay => self.is_playing = !self.is_playing,
            PipControlAction::SeekBack => {
                let end = self.duration_secs.unwrap_or(f32::MAX);
                self.position_secs = (self.position_secs - PIP_SEEK_STEP_SECS).clamp(0.0, end);
            }
            PipControlAction::SeekForward => {
                let end = self.duration_secs.unwrap_or(f32::MAX);
                self.position_secs = (self.position_secs + PIP_SEEK_STEP_SECS).clamp(0.0, end);
            }
            PipControlAction::Seek(pos) => {
                let end = self.duration_secs.unwrap_or(f32::MAX);
                self.position_secs = pos.clamp(0.0, end);
            }
            PipControlAction::ToggleMute => self.is_muted = !self.is_muted,
            PipControlAction::SetVolume(vol) => {
                let v = vol.clamp(0.0, 1.0);
                self.volume = v;
                self.is_muted = v <= 0.001;
            }
            PipControlAction::SetPlaybackRate(rate) => {
                self.playback_rate = rate.clamp(0.25, 4.0);
            }
            PipControlAction::ToggleSubtitles => {
                if self.has_subtitles {
                    self.subtitles_enabled = !self.subtitles_enabled;
                }
            }
            PipControlAction::SetSubtitleSize(size) => {
                self.subtitle_font_size = size;
            }
            PipControlAction::ToggleFullscreen => {
                self.is_fullscreen = !self.is_fullscreen;
            }
        }
    }
}

/// Which edge or corner of a frameless PiP window a pointer sits on for resizing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PipResizeEdge {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Returns the resize direction for a pointer at `(x, y)` inside a window of `(width, height)`.
pub fn resize_edge_for(x: f32, y: f32, width: f32, height: f32, margin: f32) -> Option<PipResizeEdge> {
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let left = x < margin;
    let right = x >= width - margin;
    let top = y < margin;
    let bottom = y >= height - margin;
    match (top, bottom, left, right) {
        (true, _, true, _) => Some(PipResizeEdge::NorthWest),
        (true, _, _, true) => Some(PipResizeEdge::NorthEast),
        (_, true, true, _) => Some(PipResizeEdge::SouthWest),
        (_, true, _, true) => Some(PipResizeEdge::SouthEast),
        (true, _, _, _) => Some(PipResizeEdge::North),
        (_, true, _, _) => Some(PipResizeEdge::South),
        (_, _, true, _) => Some(PipResizeEdge::West),
        (_, _, _, true) => Some(PipResizeEdge::East),
        _ => None,
    }
}

/// Effective aspect ratio for `video_size`, falling back to 16:9 when empty.
pub fn aspect_ratio(video_size: (i32, i32)) -> (i32, i32) {
    if video_size.0 <= 0 || video_size.1 <= 0 {
        (16, 9)
    } else {
        video_size
    }
}

fn size_with_width(ratio: (i32, i32), width: i32) -> (i32, i32) {
    let height = ((width as i64 * ratio.1 as i64) / ratio.0.max(1) as i64).max(1) as i32;
    (width.max(1), height)
}

fn size_with_height(ratio: (i32, i32), height: i32) -> (i32, i32) {
    let width = ((height as i64 * ratio.0 as i64) / ratio.1.max(1) as i64).max(1) as i32;
    (width, height.max(1))
}

/// Minimum PiP window size keeping the video's aspect ratio.
pub fn minimum_size(video_size: (i32, i32)) -> (i32, i32) {
    let ratio = aspect_ratio(video_size);
    let mut size = size_with_width(ratio, PIP_MIN_WIDTH);
    if size.1 < PIP_MIN_HEIGHT {
        size = size_with_height(ratio, PIP_MIN_HEIGHT);
    }
    size
}

/// Maximum PiP window size (at most half the screen in either dimension), keeping the video's aspect ratio.
pub fn maximum_size(video_size: (i32, i32), screen_size: (i32, i32)) -> (i32, i32) {
    let ratio = aspect_ratio(video_size);
    let max_w = (screen_size.0 / 2).max(PIP_MIN_WIDTH);
    let max_h = (screen_size.1 / 2).max(PIP_MIN_HEIGHT);
    let mut size = size_with_width(ratio, max_w);
    if size.1 > max_h {
        size = size_with_height(ratio, max_h);
    }
    let min = minimum_size(video_size);
    (size.0.max(min.0), size.1.max(min.1))
}

/// Initial size for a newly opened PiP window: a quarter of the screen width, clamped to `[minimum, maximum]`.
/// The size of a document Picture-in-Picture window: what the page asked for (Chrome's default, 600 by 400, when it
/// asked for none), kept between 240 by 52 and a screen's three quarters (Chrome's limits for the window).
pub fn document_window_size(requested: (i32, i32), screen_size: (i32, i32)) -> (i32, i32) {
    let (width, height) = if requested.0 > 0 && requested.1 > 0 {
        requested
    } else {
        (600, 400)
    };
    let max = (
        (screen_size.0 * 3 / 4).max(240),
        (screen_size.1 * 3 / 4).max(52),
    );
    (width.clamp(240, max.0), height.clamp(52, max.1))
}

pub fn initial_size(video_size: (i32, i32), screen_size: (i32, i32)) -> (i32, i32) {
    size_for_video_size((screen_size.0 / 4, 0), video_size, screen_size)
}

/// Resized window dimensions matching `video_size`'s aspect ratio while staying close to `window_size`'s width.
pub fn size_for_video_size(window_size: (i32, i32), video_size: (i32, i32), screen_size: (i32, i32)) -> (i32, i32) {
    let minimum = minimum_size(video_size);
    if window_size.0 <= minimum.0 {
        return minimum;
    }
    let maximum = maximum_size(video_size, screen_size);
    if window_size.0 >= maximum.0 {
        return maximum;
    }
    size_with_width(aspect_ratio(video_size), window_size.0)
}

/// Bottom-right initial position `(x, y)` on a screen with origin `(sx, sy)` and size `(sw, sh)`.
pub fn initial_position(window_size: (i32, i32), screen_origin: (i32, i32), screen_size: (i32, i32)) -> (i32, i32) {
    let x = (screen_origin.0 + screen_size.0 - window_size.0 - PIP_SCREEN_EDGE_MARGIN).max(screen_origin.0);
    let y = (screen_origin.1 + screen_size.1 - window_size.1 - PIP_SCREEN_EDGE_MARGIN).max(screen_origin.1);
    (x, y)
}

/// Repositions a resized PiP window so it stays anchored to whichever corner of the screen it is nearest.
pub fn reposition_keeping_nearest_corner(
    old_origin: (i32, i32),
    old_size: (i32, i32),
    new_size: (i32, i32),
    screen_origin: (i32, i32),
    screen_size: (i32, i32),
) -> (i32, i32) {
    let old_center_x = old_origin.0 + old_size.0 / 2;
    let old_center_y = old_origin.1 + old_size.1 / 2;
    let screen_center_x = screen_origin.0 + screen_size.0 / 2;
    let screen_center_y = screen_origin.1 + screen_size.1 / 2;

    let x = if old_center_x > screen_center_x {
        old_origin.0 + old_size.0 - new_size.0
    } else {
        old_origin.0
    };
    let y = if old_center_y > screen_center_y {
        old_origin.1 + old_size.1 - new_size.1
    } else {
        old_origin.1
    };
    (
        x.clamp(
            screen_origin.0,
            (screen_origin.0 + screen_size.0 - new_size.0).max(screen_origin.0),
        ),
        y.clamp(
            screen_origin.1,
            (screen_origin.1 + screen_size.1 - new_size.1).max(screen_origin.1),
        ),
    )
}

/// Whether leaving `leaving_tab` should automatically open Picture-in-Picture.
///
/// Mirrors Firefox's `PictureInPictureToggleParent` + Zendia's patches:
/// - `enable_when_switching_tabs` must be on (off by default)
/// - tab must not be muted
/// - tab must have an eligible unmuted playing video
/// - tab must not be suppressed from a deliberate close
/// - no PiP window is already open for this tab
pub fn should_auto_pip_on_tab_switch(
    enable_when_switching_tabs: bool,
    leaving_tab: TabId,
    tab_is_muted: bool,
    video_info: Option<&TabVideoInfo>,
    active_pip: Option<&PipSession>,
    suppressed_tabs: &HashSet<TabId>,
) -> bool {
    if !enable_when_switching_tabs || tab_is_muted || suppressed_tabs.contains(&leaving_tab) {
        return false;
    }
    if active_pip.is_some_and(|pip| !pip.hidden && pip.owner_tab_id == leaving_tab) {
        return false;
    }
    video_info.is_some_and(|info| info.has_unmuted_playing_video && info.eligible_pip_count > 0 && !info.is_in_pip)
}

/// Sample PiP session for gallery previews.
pub fn sample_pip_session(owner_tab_id: TabId) -> PipSession {
    let mut session = PipSession::new(9001, owner_tab_id, 9000, (1280, 720));
    session.window_size = (480, 270);
    session.title = "Alpine Sunrise — 4K Ambient".to_string();
    session.is_playing = true;
    session.position_secs = 84.0;
    session.duration_secs = Some(265.0);
    session.has_subtitles = true;
    session
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_preserves_aspect_ratio_and_clamps_to_screen() {
        assert_eq!(aspect_ratio((0, 0)), (16, 9));
        assert_eq!(minimum_size((1920, 1080)), (240, 135));
        assert_eq!(minimum_size((1000, 100)), (1000, 100));
        assert_eq!(maximum_size((1920, 1080), (1920, 1080)), (960, 540));
        assert_eq!(initial_size((1920, 1080), (1920, 1080)), (480, 270));
        assert_eq!(
            initial_position((480, 270), (0, 0), (1920, 1080)),
            (1920 - 480 - PIP_SCREEN_EDGE_MARGIN, 1080 - 270 - PIP_SCREEN_EDGE_MARGIN)
        );
    }

    #[test]
    fn reposition_keeps_nearest_corner_on_video_shape_change() {
        // Window anchored in bottom-right stays bottom-right when aspect changes from 16:9 to 4:3.
        let pos = reposition_keeping_nearest_corner((1424, 794), (480, 270), (480, 360), (0, 0), (1920, 1080));
        assert_eq!(pos, (1424, 704));

        // Window anchored in top-left stays top-left.
        let pos_tl = reposition_keeping_nearest_corner((20, 20), (480, 270), (480, 360), (0, 0), (1920, 1080));
        assert_eq!(pos_tl, (20, 20));
    }

    #[test]
    fn resize_edge_detects_all_eight_edges_and_interior() {
        assert_eq!(
            resize_edge_for(2.0, 2.0, 400.0, 225.0, 6.0),
            Some(PipResizeEdge::NorthWest)
        );
        assert_eq!(
            resize_edge_for(398.0, 223.0, 400.0, 225.0, 6.0),
            Some(PipResizeEdge::SouthEast)
        );
        assert_eq!(
            resize_edge_for(200.0, 3.0, 400.0, 225.0, 6.0),
            Some(PipResizeEdge::North)
        );
        assert_eq!(resize_edge_for(200.0, 110.0, 400.0, 225.0, 6.0), None);
    }

    #[test]
    fn auto_pip_respects_setting_mute_and_deliberate_close() {
        let tab = TabId(5);
        let playing = TabVideoInfo {
            eligible_pip_count: 1,
            has_playing_video: true,
            has_unmuted_playing_video: true,
            ..Default::default()
        };
        let mut suppressed = HashSet::new();

        // Off by default.
        assert!(!should_auto_pip_on_tab_switch(
            false,
            tab,
            false,
            Some(&playing),
            None,
            &suppressed
        ));
        // Enabled + unmuted playing video -> triggers.
        assert!(should_auto_pip_on_tab_switch(
            true,
            tab,
            false,
            Some(&playing),
            None,
            &suppressed
        ));
        // Muted tab -> skipped (Zendia patch).
        assert!(!should_auto_pip_on_tab_switch(
            true,
            tab,
            true,
            Some(&playing),
            None,
            &suppressed
        ));
        // Muted video -> skipped (Zendia patch).
        let muted_video = TabVideoInfo {
            has_unmuted_playing_video: false,
            ..playing.clone()
        };
        assert!(!should_auto_pip_on_tab_switch(
            true,
            tab,
            false,
            Some(&muted_video),
            None,
            &suppressed
        ));
        // Deliberately closed -> suppressed.
        suppressed.insert(tab);
        assert!(!should_auto_pip_on_tab_switch(
            true,
            tab,
            false,
            Some(&playing),
            None,
            &suppressed
        ));
    }

    #[test]
    fn pip_controls_update_state_and_clamp() {
        let mut s = sample_pip_session(TabId(1));
        s.apply_control(PipControlAction::TogglePlay);
        assert!(!s.is_playing);
        s.apply_control(PipControlAction::SeekForward);
        assert_eq!(s.position_secs, 89.0);
        s.apply_control(PipControlAction::SeekBack);
        assert_eq!(s.position_secs, 84.0);
        s.apply_control(PipControlAction::SetVolume(0.0));
        assert!(s.is_muted);
        s.apply_control(PipControlAction::SetPlaybackRate(1.5));
        assert_eq!(s.playback_rate, 1.5);
        s.apply_control(PipControlAction::ToggleSubtitles);
        assert!(s.subtitles_enabled);
    }
}
