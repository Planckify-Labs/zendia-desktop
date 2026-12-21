/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Core media session, Picture-in-Picture, MPRIS, and screen wake lock handlers on [`StubBackend`].

use super::{StubBackend, TabSource};
use crate::commands::{Command, CommandError, CommandResult};
use crate::events::{Event, ViewRequest};
use crate::media::{self, MediaControl};
use crate::model::{MediaSession, MediaSessionId, TabId};
use crate::mpris::{MediaPlatformBackend, MprisCommand, MprisSnapshot};
use crate::pip::{self, PipControlAction, PipHoverToggle, PipSession, TabVideoInfo};
use crate::wake_lock::ScreenWakeLockBackend;
use std::sync::Arc;

/// Partial media playback update pushed into the core for one tab (from Hub indicator, global MediaSession, or Automation World).
#[derive(Clone, Debug, Default)]
pub struct MediaPlaybackUpdate {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub artwork_url: Option<Option<String>>,
    pub is_playing: Option<bool>,
    pub is_muted: Option<bool>,
    pub position_secs: Option<f32>,
    pub duration_secs: Option<Option<f32>>,
    pub playback_rate: Option<f32>,
    pub is_live: Option<bool>,
    pub has_previous: Option<bool>,
    pub has_next: Option<bool>,
    pub can_seek: Option<bool>,
    pub supports_pip: Option<bool>,
    pub in_fullscreen: Option<bool>,
    /// When `true` (e.g. unit tests or gallery), confirm immediately instead of waiting for the 1 s confirm window.
    pub confirm_immediately: bool,
    /// When `true`, only update metadata/state on an already-existing session; never create a new media card.
    pub update_only: bool,
}

impl StubBackend {
    /// Installs the live platform wake lock backend (XDG Inhibit portal on Linux).
    pub fn attach_wake_lock_backend(&self, backend: Arc<dyn ScreenWakeLockBackend>) {
        self.wake_lock.attach_backend(backend);
    }

    /// Installs the live platform now-playing backend (MPRIS on Linux).
    pub fn attach_mpris_backend(&self, backend: Arc<dyn MediaPlatformBackend>) {
        self.mpris.attach_backend(backend);
        self.sync_mpris();
    }

    /// Publishes the current front media session (or `None` when stopped/disabled) to the platform backend.
    pub fn sync_mpris(&self) {
        let snapshot = {
            let state = self.lock();
            media::front_mpris_session(&state.model).map(MprisSnapshot::from_session)
        };
        self.mpris.publish(snapshot);
    }

    /// Routes an incoming MPRIS / hardware media key command into the browser core.
    pub fn handle_mpris_command(&self, cmd: MprisCommand) {
        if matches!(cmd, MprisCommand::Raise) {
            let front_tab = {
                let state = self.lock();
                media::front_mpris_session(&state.model).map(|s| s.tab_id)
            };
            if let Some(tab_id) = front_tab {
                let _ = self.focus_tab_with_space(tab_id, self.current_tab_source().as_ref());
            }
            self.request_view(ViewRequest::FocusMainWindow);
            return;
        }
        if matches!(cmd, MprisCommand::Quit) {
            return;
        }

        let target = {
            let state = self.lock();
            media::front_mpris_session(&state.model).cloned()
        };
        let Some(session) = target else {
            return;
        };
        let session_id = session.id;
        let control = match cmd {
            MprisCommand::Play => {
                if session.is_playing {
                    return;
                }
                MediaControl::TogglePlay
            }
            MprisCommand::Pause => {
                if !session.is_playing {
                    return;
                }
                MediaControl::TogglePlay
            }
            MprisCommand::PlayPause => MediaControl::TogglePlay,
            MprisCommand::Stop => MediaControl::Dismiss,
            MprisCommand::Next => MediaControl::Next,
            MprisCommand::Previous => MediaControl::Previous,
            MprisCommand::SeekOffsetUs(offset_us) => {
                let target_secs = session.position_secs + (offset_us as f64 / 1_000_000.0) as f32;
                MediaControl::Seek(target_secs)
            }
            MprisCommand::SetPositionUs(pos_us) => MediaControl::Seek((pos_us.max(0) as f64 / 1_000_000.0) as f32),
            MprisCommand::Raise | MprisCommand::Quit => return,
        };
        let _ = self.handle_media_session_control(
            control.command_name(),
            session_id,
            control,
            self.current_tab_source().as_ref(),
        );
    }

    /// Updates or creates the single [`MediaSession`] for `tab_id` from real playback signals.
    ///
    /// Returns `Some(gen)` if a new unconfirmed session was created and needs a 1 s confirmation check
    /// (`feed_media_confirm_after(tab_id, gen)`).
    pub fn feed_tab_media_playback(&self, tab_id: TabId, update: MediaPlaybackUpdate) -> Option<u64> {
        let mut pending_confirm: Option<u64> = None;
        let changed_sessions = {
            let mut state = self.lock();
            let tab_info = state
                .model
                .tab(tab_id)
                .map(|t| (t.title.clone(), t.url.clone(), t.is_muted));
            let (tab_title, tab_url, tab_muted) = tab_info?;
            let tab_host = url::Url::parse(&tab_url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_string))
                .unwrap_or_default();
            let tab_in_pip = state
                .model
                .pip
                .as_ref()
                .is_some_and(|p| !p.hidden && p.owner_tab_id == tab_id);
            let respect_disable_pip = state.model.settings.pip_respect_disable_pip;
            let tab_can_pip = state
                .model
                .tab_videos
                .get(&tab_id)
                .is_some_and(|v| v.can_enter_pip(respect_disable_pip));

            if let Some(pos) = state
                .model
                .media_sessions
                .iter()
                .position(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera)
            {
                let before = state.model.media_sessions[pos].clone();
                let mut became_playing = false;
                {
                    let session = &mut state.model.media_sessions[pos];
                    if let Some(title) = update.title.filter(|t| !t.trim().is_empty()) {
                        session.title = title;
                    } else if session.title.is_empty() {
                        session.title = tab_title;
                    }
                    if let Some(artist) = update.artist {
                        if !artist.trim().is_empty() {
                            session.artist = artist;
                        }
                    } else if session.artist.is_empty() {
                        session.artist = tab_host;
                    }
                    if let Some(album) = update.album {
                        session.album = album;
                    }
                    if let Some(art) = update.artwork_url {
                        session.artwork_url = art;
                    }
                    if let Some(playing) = update.is_playing {
                        if playing && !session.is_playing {
                            became_playing = true;
                            session.dismissed = false;
                        }
                        session.is_playing = playing;
                    }
                    session.is_muted = tab_muted || update.is_muted.unwrap_or(false);
                    if let Some(position) = update.position_secs
                        && position.is_finite()
                    {
                        session.position_secs = position.max(0.0);
                    }
                    if let Some(live) = update.is_live {
                        session.is_live = live;
                    }
                    if let Some(duration) = update.duration_secs {
                        if let Some(d) = duration
                            && (!d.is_finite() || d >= media::LIVESTREAM_DURATION_THRESHOLD_SECS)
                        {
                            session.is_live = true;
                            session.duration_secs = None;
                        } else if !session.is_live {
                            session.duration_secs = duration;
                        }
                    }
                    if session.is_live {
                        session.duration_secs = None;
                    }
                    if let Some(rate) = update.playback_rate
                        && rate.is_finite()
                        && rate > 0.0
                    {
                        session.playback_rate = rate;
                    }
                    if let Some(prev) = update.has_previous {
                        session.has_previous = prev;
                    }
                    if let Some(next) = update.has_next {
                        session.has_next = next;
                    }
                    if let Some(can_seek) = update.can_seek {
                        session.can_seek = can_seek && !session.is_live;
                    } else if session.is_live {
                        session.can_seek = false;
                    }
                    if let Some(supports_pip) = update.supports_pip {
                        session.supports_pip = supports_pip;
                    } else if tab_can_pip {
                        session.supports_pip = true;
                    }
                    if let Some(fs) = update.in_fullscreen {
                        session.in_fullscreen = fs;
                    }
                    session.in_pip = tab_in_pip;
                    if update.confirm_immediately {
                        session.confirmed = true;
                    }
                }
                // Move newly playing session to the end so newest sits at the front of the stack.
                if became_playing && pos + 1 < state.model.media_sessions.len() {
                    let moved = state.model.media_sessions.remove(pos);
                    state.model.media_sessions.push(moved);
                }
                if became_playing {
                    state.pip_auto_suppressed_tabs.remove(&tab_id);
                }
                let after = state
                    .model
                    .media_sessions
                    .iter()
                    .find(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera)
                    .cloned();
                (after.as_ref() != Some(&before) || became_playing).then(|| state.model.media_sessions.clone())
            } else {
                // Only create a brand-new card when audible foreground playback is actually starting.
                if update.update_only || update.is_playing != Some(true) || update.is_muted == Some(true) {
                    return None;
                }
                let id = MediaSessionId(state.next_media_session_id);
                state.next_media_session_id += 1;
                let duration_secs = update.duration_secs.flatten();
                let is_live = update.is_live.unwrap_or_else(|| {
                    duration_secs.is_some_and(|d| !d.is_finite() || d >= media::LIVESTREAM_DURATION_THRESHOLD_SECS)
                });
                let title = update.title.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| {
                    if tab_title.is_empty() {
                        tab_host.clone()
                    } else {
                        tab_title
                    }
                });
                let artist = update.artist.filter(|a| !a.trim().is_empty()).unwrap_or(tab_host);
                let confirmed = update.confirm_immediately;
                state.model.media_sessions.push(MediaSession {
                    id,
                    tab_id,
                    title,
                    artist,
                    album: update.album.unwrap_or_default(),
                    artwork_url: update.artwork_url.flatten(),
                    is_playing: true,
                    is_muted: tab_muted || update.is_muted.unwrap_or(false),
                    position_secs: update.position_secs.unwrap_or(0.0).max(0.0),
                    duration_secs,
                    playback_rate: update
                        .playback_rate
                        .filter(|r| r.is_finite() && *r > 0.0)
                        .unwrap_or(1.0),
                    is_live,
                    has_previous: update.has_previous.unwrap_or(false),
                    has_next: update.has_next.unwrap_or(false),
                    can_seek: update.can_seek.unwrap_or(true),
                    supports_pip: update.supports_pip.unwrap_or(tab_can_pip),
                    confirmed,
                    in_pip: tab_in_pip,
                    in_fullscreen: update.in_fullscreen.unwrap_or(false),
                    dismissed: false,
                    sharing_mic: false,
                    sharing_camera: false,
                    mic_muted: false,
                    camera_muted: false,
                });
                state.pip_auto_suppressed_tabs.remove(&tab_id);
                if !confirmed {
                    let next_gen = state.media_confirm_gen.get(&tab_id).copied().unwrap_or(0) + 1;
                    state.media_confirm_gen.insert(tab_id, next_gen);
                    pending_confirm = Some(next_gen);
                }
                Some(state.model.media_sessions.clone())
            }
        };

        if let Some(sessions) = changed_sessions {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
            self.sync_mpris();
        }
        pending_confirm
    }

    /// Returns the active confirm generation if `tab_id` has an unconfirmed playing media session awaiting its 1 s delay.
    pub fn unconfirmed_media_generation(&self, tab_id: TabId) -> Option<u64> {
        let state = self.lock();
        let has_unconfirmed = state
            .model
            .media_sessions
            .iter()
            .any(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera && !s.confirmed && s.is_playing);
        has_unconfirmed
            .then(|| state.media_confirm_gen.get(&tab_id).copied())
            .flatten()
    }

    /// Confirms a pending media session after Zen's 1 s window (`MEDIA_CONFIRM_DELAY_MS`) if it is still playing.
    ///
    /// If playback already stopped before the timer elapsed (a short notification ping), the unconfirmed session is
    /// discarded instead of revealing a card.
    pub fn feed_media_confirm_after(&self, tab_id: TabId, generation: u64) {
        let changed = {
            let mut state = self.lock();
            if state.media_confirm_gen.get(&tab_id).copied() != Some(generation) {
                return;
            }
            let Some(pos) = state
                .model
                .media_sessions
                .iter()
                .position(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera)
            else {
                return;
            };
            if state.model.media_sessions[pos].confirmed {
                return;
            }
            if state.model.media_sessions[pos].is_playing {
                state.model.media_sessions[pos].confirmed = true;
            } else {
                state.model.media_sessions.remove(pos);
            }
            Some(state.model.media_sessions.clone())
        };
        if let Some(sessions) = changed {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
            self.sync_mpris();
        }
    }

    /// Marks `tab_id`'s media playback as stopped (or removes it when unconfirmed or when no media remains on the page).
    pub fn feed_tab_media_stopped(&self, tab_id: TabId, has_paused_media: bool) {
        let changed = {
            let mut state = self.lock();
            let Some(pos) = state
                .model
                .media_sessions
                .iter()
                .position(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera)
            else {
                return;
            };
            // Invalidate any pending 1 s confirm timer if playback stopped before confirming.
            if !state.model.media_sessions[pos].confirmed || !has_paused_media {
                let next_gen = state.media_confirm_gen.get(&tab_id).copied().unwrap_or(0) + 1;
                state.media_confirm_gen.insert(tab_id, next_gen);
                state.model.media_sessions.remove(pos);
                Some(state.model.media_sessions.clone())
            } else if state.model.media_sessions[pos].is_playing {
                state.model.media_sessions[pos].is_playing = false;
                Some(state.model.media_sessions.clone())
            } else {
                None
            }
        };
        if let Some(sessions) = changed {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
            self.sync_mpris();
        }
    }

    /// Synchronizes a tab's mute state onto its media session card (`view_state_changed`).
    pub fn feed_tab_mute_changed(&self, tab_id: TabId, is_muted: bool) {
        let changed = {
            let mut state = self.lock();
            let mut dirty = false;
            for session in &mut state.model.media_sessions {
                if session.tab_id == tab_id && session.is_muted != is_muted {
                    session.is_muted = is_muted;
                    dirty = true;
                }
            }
            dirty.then(|| state.model.media_sessions.clone())
        };
        if let Some(sessions) = changed {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
        }
    }

    /// Updates per-tab `<video>` playback / PiP eligibility info and reconciles the display wake lock.
    pub fn feed_tab_video_info(&self, tab_id: TabId, info: TabVideoInfo) {
        let (videos_snapshot, sessions_snapshot, visible_playing) = {
            let mut state = self.lock();
            if state.model.tab(tab_id).is_none() {
                return;
            }
            let is_active = state.model.active_tab == Some(tab_id)
                || state.model.fullscreen.dom_fullscreen_tab == Some(tab_id)
                || state
                    .model
                    .active_split_group()
                    .is_some_and(|g| g.tab_ids.contains(&tab_id));
            let visible_playing = is_active && info.has_visible_playing_video;
            let respect = state.model.settings.pip_respect_disable_pip;
            let can_pip = info.can_enter_pip(respect);
            let prev = state.model.tab_videos.get(&tab_id).cloned();
            let videos_changed = prev.as_ref() != Some(&info);
            if videos_changed {
                state.model.tab_videos.insert(tab_id, info);
            }
            let mut sessions_changed = false;
            for session in &mut state.model.media_sessions {
                if session.tab_id == tab_id
                    && !session.sharing_mic
                    && !session.sharing_camera
                    && session.supports_pip != can_pip
                {
                    session.supports_pip = can_pip;
                    sessions_changed = true;
                }
            }
            (
                videos_changed.then(|| state.model.tab_videos.clone()),
                sessions_changed.then(|| state.model.media_sessions.clone()),
                visible_playing,
            )
        };

        if let Some(tab_videos) = videos_snapshot {
            self.bus.publish(Event::TabVideosChanged { tab_videos });
        }
        if let Some(sessions) = sessions_snapshot {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
        }
        if let Some(active) = self.wake_lock.set_tab_playing_visible_video(tab_id, visible_playing) {
            self.set_wake_lock_active(active);
        }
    }

    /// Updates the floating hover PiP toggle over a video `>= 45 s` in the active tab.
    pub fn feed_pip_hover_toggle(&self, hover: Option<PipHoverToggle>) {
        let next = {
            let mut state = self.lock();
            let enabled = state.model.settings.pip_video_toggle_enabled;
            let filtered = if enabled {
                hover.filter(|h| {
                    state
                        .model
                        .pip
                        .as_ref()
                        .is_none_or(|p| p.hidden || p.owner_tab_id != h.tab_id)
                })
            } else {
                None
            };
            if state.model.pip_hover_toggle == filtered {
                return;
            }
            state.model.pip_hover_toggle = filtered.clone();
            filtered
        };
        self.bus.publish(Event::PipHoverToggleChanged { hover: next });
    }

    /// Records the engine's `view_screen_wake_lock_state_changed` notification.
    pub fn feed_engine_wake_lock(&self, view_id: u64, acquired: bool) {
        if let Some(active) = self.wake_lock.set_engine_view_lock(view_id, acquired) {
            self.set_wake_lock_active(active);
        }
    }

    pub(super) fn set_wake_lock_active(&self, active: bool) {
        {
            let mut state = self.lock();
            if state.model.wake_lock_active == active {
                return;
            }
            state.model.wake_lock_active = active;
        }
        self.bus.publish(Event::WakeLockChanged { active });
    }

    /// Records `pip_open` from the Hub and requests the UI to launch the floating PiP window.
    pub fn feed_pip_opened(
        &self,
        pip_view_id: u64,
        owner_tab_id: TabId,
        owner_view_id: u64,
        video_size: (i32, i32),
        opened_by_auto_pip: bool,
    ) {
        let (pip_session, sessions, tab_videos, hover_cleared) = {
            let mut state = self.lock();
            let mut pip = PipSession::new(pip_view_id, owner_tab_id, owner_view_id, video_size);
            pip.opened_by_auto_pip = opened_by_auto_pip;
            pip.is_document = state.document_pip_pending.take() == Some(pip_view_id);
            if pip.is_document {
                pip.window_size = crate::pip::document_window_size(video_size, (1920, 1080));
                pip.is_playing = false;
            }
            let is_document = pip.is_document;
            if let Some(ms) = state
                .model
                .media_sessions
                .iter_mut()
                .find(|s| !is_document && s.tab_id == owner_tab_id && !s.sharing_mic && !s.sharing_camera)
            {
                if !ms.title.is_empty() {
                    pip.title = ms.title.clone();
                }
                pip.is_playing = ms.is_playing;
                pip.is_muted = ms.is_muted;
                pip.position_secs = ms.position_secs;
                pip.duration_secs = ms.duration_secs;
                pip.is_live = ms.is_live;
                pip.playback_rate = ms.playback_rate;
                ms.in_pip = true;
            } else if let Some(tab) = state.model.tab(owner_tab_id)
                && !tab.title.is_empty()
            {
                pip.title = tab.title.clone();
                pip.is_muted = tab.is_muted;
            }
            // NB: A document's window is no video of the tab's.
            if !pip.is_document {
                state.model.tab_videos.entry(owner_tab_id).or_default().is_in_pip = true;
            }
            let hover_cleared = state.model.pip_hover_toggle.take().is_some();
            state.model.pip = Some(pip.clone());
            (
                pip,
                state.model.media_sessions.clone(),
                state.model.tab_videos.clone(),
                hover_cleared,
            )
        };

        let playing = pip_session.is_playing;
        let is_document = pip_session.is_document;
        self.bus.publish(Event::PipChanged { pip: Some(pip_session) });
        self.bus.publish(Event::MediaSessionsChanged { sessions });
        self.bus.publish(Event::TabVideosChanged { tab_videos });
        if hover_cleared {
            self.bus.publish(Event::PipHoverToggleChanged { hover: None });
        }
        if !is_document && let Some(active) = self.wake_lock.set_pip_playing(playing) {
            self.set_wake_lock_active(active);
        }
        self.request_view(ViewRequest::PipWindowOpen {
            pip_view_id,
            owner_view_id,
            video_size,
            is_document,
        });
    }

    /// The Picture-in-Picture window about to open (`pip_open`) shows a document of its own
    /// (`documentPictureInPicture.requestWindow()`).
    pub fn feed_document_pip_pending(&self, pip_view_id: u64) {
        self.lock().document_pip_pending = Some(pip_view_id);
    }

    /// Records `pip_set_video_size` from the Hub.
    pub fn feed_pip_video_size_changed(&self, pip_view_id: u64, video_size: (i32, i32)) {
        let updated = {
            let mut state = self.lock();
            let Some(pip) = state.model.pip.as_mut().filter(|p| p.pip_view_id == pip_view_id) else {
                return;
            };
            if pip.video_size == video_size {
                return;
            }
            pip.video_size = video_size;
            pip.clone()
        };
        self.bus.publish(Event::PipChanged { pip: Some(updated) });
        self.request_view(ViewRequest::PipWindowResize {
            pip_view_id,
            video_size,
        });
    }

    /// Updates the open PiP session's live playback metadata (from Automation World polling of the owner tab).
    #[allow(clippy::too_many_arguments)]
    pub fn feed_pip_playback_state(
        &self,
        owner_tab_id: TabId,
        is_playing: bool,
        is_muted: bool,
        volume: f32,
        position_secs: f32,
        duration_secs: Option<f32>,
        is_live: bool,
        playback_rate: f32,
        has_subtitles: bool,
        subtitles_enabled: bool,
    ) {
        let updated = {
            let mut state = self.lock();
            let session_is_live = state
                .model
                .media_sessions
                .iter()
                .any(|s| s.tab_id == owner_tab_id && !s.sharing_mic && !s.sharing_camera && s.is_live);
            let effective_live = is_live || session_is_live;
            let effective_duration = (!effective_live).then_some(duration_secs).flatten();
            let Some(pip) = state
                .model
                .pip
                .as_mut()
                .filter(|p| !p.hidden && p.owner_tab_id == owner_tab_id)
            else {
                return;
            };
            let changed = pip.is_playing != is_playing
                || pip.is_muted != is_muted
                || (pip.volume - volume).abs() > 0.01
                || (pip.position_secs - position_secs).abs() > 0.25
                || pip.duration_secs != effective_duration
                || pip.is_live != effective_live
                || (pip.playback_rate - playback_rate).abs() > 0.01
                || pip.has_subtitles != has_subtitles
                || pip.subtitles_enabled != subtitles_enabled;
            if !changed {
                return;
            }
            pip.is_playing = is_playing;
            pip.is_muted = is_muted;
            pip.volume = volume.clamp(0.0, 1.0);
            pip.position_secs = position_secs.max(0.0);
            pip.duration_secs = effective_duration;
            pip.is_live = effective_live;
            if playback_rate.is_finite() && playback_rate > 0.0 {
                pip.playback_rate = playback_rate;
            }
            pip.has_subtitles = has_subtitles;
            pip.subtitles_enabled = subtitles_enabled;
            pip.clone()
        };
        let playing = updated.is_playing;
        self.bus.publish(Event::PipChanged { pip: Some(updated) });
        if let Some(active) = self.wake_lock.set_pip_playing(playing) {
            self.set_wake_lock_active(active);
        }
    }

    /// Records the captions the PiP video shows now (Automation World's media snapshot), for the PiP window to draw.
    pub fn feed_pip_subtitle_text(&self, owner_tab_id: TabId, text: String) {
        let updated = {
            let mut state = self.lock();
            let Some(pip) = state
                .model
                .pip
                .as_mut()
                .filter(|p| !p.hidden && p.owner_tab_id == owner_tab_id && p.subtitle_text != text)
            else {
                return;
            };
            pip.subtitle_text = text;
            pip.clone()
        };
        self.bus.publish(Event::PipChanged { pip: Some(updated) });
    }

    /// Records `pip_hide` from the Hub (the PiP window leaves screen while its WebContent finishes closing).
    pub fn feed_pip_hidden(&self, pip_view_id: u64) {
        let (pip_snap, sessions, tab_videos) = {
            let mut state = self.lock();
            let Some(pip) = state.model.pip.as_mut().filter(|p| p.pip_view_id == pip_view_id) else {
                return;
            };
            pip.hidden = true;
            let owner = pip.owner_tab_id;
            let pip_snap = pip.clone();
            for s in &mut state.model.media_sessions {
                if s.tab_id == owner {
                    s.in_pip = false;
                }
            }
            if let Some(v) = state.model.tab_videos.get_mut(&owner) {
                v.is_in_pip = false;
            }
            (
                pip_snap,
                state.model.media_sessions.clone(),
                state.model.tab_videos.clone(),
            )
        };
        self.bus.publish(Event::PipChanged { pip: Some(pip_snap) });
        self.bus.publish(Event::MediaSessionsChanged { sessions });
        self.bus.publish(Event::TabVideosChanged { tab_videos });
        if let Some(active) = self.wake_lock.set_pip_playing(false) {
            self.set_wake_lock_active(active);
        }
        self.request_view(ViewRequest::PipWindowHide { pip_view_id });
    }

    /// Records `pip_close` from the Hub (destroys the PiP window).
    pub fn feed_pip_closed(&self, pip_view_id: u64) {
        let (sessions, tab_videos) = {
            let mut state = self.lock();
            let matches_current = state.model.pip.as_ref().is_some_and(|p| p.pip_view_id == pip_view_id);
            if !matches_current {
                return;
            }
            let owner = state.model.pip.take().map(|p| p.owner_tab_id);
            if let Some(owner) = owner {
                for s in &mut state.model.media_sessions {
                    if s.tab_id == owner {
                        s.in_pip = false;
                    }
                }
                if let Some(v) = state.model.tab_videos.get_mut(&owner) {
                    v.is_in_pip = false;
                }
            }
            (state.model.media_sessions.clone(), state.model.tab_videos.clone())
        };
        self.bus.publish(Event::PipChanged { pip: None });
        self.bus.publish(Event::MediaSessionsChanged { sessions });
        self.bus.publish(Event::TabVideosChanged { tab_videos });
        if let Some(active) = self.wake_lock.set_pip_playing(false) {
            self.set_wake_lock_active(active);
        }
        self.request_view(ViewRequest::PipWindowClose { pip_view_id });
    }

    /// Handles a tab switch for auto-PiP, hover-toggle clearing, and visible-video wake locks.
    pub(crate) fn on_tab_switched_for_media(&self, prev_tab: Option<TabId>, next_tab: Option<TabId>) {
        if prev_tab == next_tab {
            return;
        }
        // Clear any video hover toggle belonging to the tab we left.
        let cleared_hover = {
            let mut state = self.lock();
            if state.model.pip_hover_toggle.is_some() {
                state.model.pip_hover_toggle = None;
                true
            } else {
                false
            }
        };
        if cleared_hover {
            self.bus.publish(Event::PipHoverToggleChanged { hover: None });
        }

        // Update visible-video wake locks when switching tabs.
        if let Some(prev) = prev_tab
            && let Some(active) = self.wake_lock.set_tab_playing_visible_video(prev, false)
        {
            self.set_wake_lock_active(active);
        }
        if let Some(next) = next_tab {
            let next_visible_playing = {
                let state = self.lock();
                state
                    .model
                    .tab_videos
                    .get(&next)
                    .is_some_and(|v| v.has_visible_playing_video)
            };
            if let Some(active) = self.wake_lock.set_tab_playing_visible_video(next, next_visible_playing) {
                self.set_wake_lock_active(active);
            }
        }

        // Check auto-PiP on tab switch (off by default; skips muted videos and muted tabs).
        let auto_pip_target = prev_tab.and_then(|leaving| {
            let state = self.lock();
            let tab = state.model.tab(leaving)?;
            let video_info = state.model.tab_videos.get(&leaving);
            let should = pip::should_auto_pip_on_tab_switch(
                state.model.settings.pip_enable_when_switching_tabs,
                leaving,
                tab.is_muted,
                video_info,
                state.model.pip.as_ref(),
                &state.pip_auto_suppressed_tabs,
            );
            should.then_some(leaving)
        });
        if let Some(leaving) = auto_pip_target
            && let Some(source) = self.current_tab_source()
        {
            let _ = source.pip_toggle_for_tab(leaving, None, true);
        }
    }

    /// Cleans up media sessions, video state, hover toggle, and wake locks when a tab closes or is discarded/unloaded.
    pub(crate) fn on_tab_removed_or_unloaded_for_media(&self, tab_id: TabId, view_id: Option<u64>) {
        let (sessions_snap, videos_snap, hover_cleared) = {
            let mut state = self.lock();
            let before_sessions = state.model.media_sessions.len();
            state.model.media_sessions.retain(|s| s.tab_id != tab_id);
            let sessions_changed = state.model.media_sessions.len() != before_sessions;
            let videos_changed = state.model.tab_videos.remove(&tab_id).is_some();
            let hover_cleared = state
                .model
                .pip_hover_toggle
                .as_ref()
                .is_some_and(|h| h.tab_id == tab_id);
            if hover_cleared {
                state.model.pip_hover_toggle = None;
            }
            state.pip_auto_suppressed_tabs.remove(&tab_id);
            state.media_confirm_gen.remove(&tab_id);
            (
                sessions_changed.then(|| state.model.media_sessions.clone()),
                videos_changed.then(|| state.model.tab_videos.clone()),
                hover_cleared,
            )
        };

        if let Some(sessions) = sessions_snap {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
            self.sync_mpris();
        }
        if let Some(tab_videos) = videos_snap {
            self.bus.publish(Event::TabVideosChanged { tab_videos });
        }
        if hover_cleared {
            self.bus.publish(Event::PipHoverToggleChanged { hover: None });
        }
        if let Some(active) = self.wake_lock.remove_tab_and_view(tab_id, view_id) {
            self.set_wake_lock_active(active);
        }
    }

    /// Switches to `tab_id`'s space if needed (`gZenWorkspaces.switchTabIfNeeded`), then activates `tab_id`.
    pub(crate) fn focus_tab_with_space(&self, tab_id: TabId, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let target_space = {
            let state = self.lock();
            let tab = state.model.tab(tab_id).ok_or_else(|| CommandError::TargetNotFound {
                command: "media.session.focus".to_string(),
                target: format!("tab {}", tab_id.0),
            })?;
            tab.space_id.filter(|sid| state.model.active_space != Some(*sid))
        };
        if let Some(space_id) = target_space {
            self.handle_space_switch(space_id)?;
        }
        match tab_source {
            Some(source) => source.activate_tab(tab_id),
            None => {
                self.feed_tab_activated(Some(tab_id));
                Ok(())
            }
        }
    }

    /// Handles `media.session.*` commands, updating core state and driving the engine/Automation World.
    pub(super) fn handle_media_session_control(
        &self,
        command: &str,
        session_id: MediaSessionId,
        control: MediaControl,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let (changed, tab_id, new_muted, sessions) = {
            let mut state = self.lock();
            let session = state
                .model
                .media_sessions
                .iter_mut()
                .find(|session| session.id == session_id)
                .ok_or_else(|| CommandError::TargetNotFound {
                    command: command.to_string(),
                    target: format!("media session {}", session_id.0),
                })?;
            let changed = media::apply_control(session, control);
            let tab_id = session.tab_id;
            let new_muted = session.is_muted;
            if matches!(control, MediaControl::ToggleMute)
                && let Some(tab) = state.model.tabs.iter_mut().find(|t| t.id == tab_id)
            {
                tab.is_muted = new_muted;
            }
            (changed, tab_id, new_muted, state.model.media_sessions.clone())
        };
        if changed {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
            self.sync_mpris();
        }
        match control {
            MediaControl::Focus => self.focus_tab_with_space(tab_id, tab_source),
            MediaControl::ToggleMute => {
                if let Some(source) = tab_source {
                    source.set_tab_muted(tab_id, new_muted)?;
                } else if let Some(tab) = self.lock().model.tab(tab_id).cloned() {
                    self.bus.publish(Event::TabUpdated { tab });
                }
                Ok(())
            }
            MediaControl::PictureInPicture => self.handle_pip_toggle(Some(tab_id), None, tab_source),
            MediaControl::TogglePlay
            | MediaControl::Previous
            | MediaControl::Next
            | MediaControl::Seek(_)
            | MediaControl::Dismiss => {
                if let Some(source) = tab_source {
                    source.media_session_control(tab_id, control)?;
                }
                Ok(())
            }
            MediaControl::ToggleMic | MediaControl::ToggleCamera => Ok(()),
        }
    }

    /// Dispatches `pip.*` commands.
    pub(super) fn handle_pip_command(
        &self,
        command: Command,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        match command {
            Command::PipToggle { tab_id, video_ref } => self.handle_pip_toggle(tab_id, video_ref, tab_source),
            Command::PipBackToTab => self.handle_pip_back_to_tab(tab_source),
            Command::PipClose { keep_playing } => self.handle_pip_close(keep_playing, tab_source),
            Command::PipControl { action } => self.handle_pip_control(action, tab_source),
            _ => unreachable!("handle_pip_command called with non-pip command"),
        }
    }

    fn handle_pip_toggle(
        &self,
        tab_id: Option<TabId>,
        video_ref: Option<u64>,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        let (target_tab, existing_pip_view) = {
            let mut state = self.lock();
            let target = tab_id
                .or(state.model.active_tab)
                .ok_or_else(|| CommandError::Failed("pip.toggle: no active tab".to_string()))?;
            // Explicit user toggle lifts any previous deliberate-close suppression for this tab.
            state.pip_auto_suppressed_tabs.remove(&target);
            let existing = state
                .model
                .pip
                .as_ref()
                .filter(|p| !p.hidden && p.owner_tab_id == target)
                .map(|p| p.pip_view_id);
            (target, existing)
        };

        if let Some(pip_view_id) = existing_pip_view {
            return self.close_pip_view(pip_view_id, true, tab_source);
        }

        if let Some(source) = tab_source {
            source.pip_toggle_for_tab(target_tab, video_ref, false)
        } else {
            // Standalone stub/gallery path: open a synthetic PiP session directly on the core.
            let owner_view_id = target_tab.0;
            let pip_view_id = 10_000 + target_tab.0;
            self.feed_pip_opened(pip_view_id, target_tab, owner_view_id, (1280, 720), false);
            Ok(())
        }
    }

    fn handle_pip_back_to_tab(&self, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let pip_info = {
            let state = self.lock();
            state
                .model
                .pip
                .as_ref()
                .filter(|p| !p.hidden)
                .map(|p| (p.pip_view_id, p.owner_tab_id))
        };
        let Some((pip_view_id, owner_tab_id)) = pip_info else {
            return Ok(());
        };
        // Switch space first, then activate the owner tab and raise the main browser window.
        let _ = self.focus_tab_with_space(owner_tab_id, tab_source);
        self.request_view(ViewRequest::FocusMainWindow);
        self.close_pip_view(pip_view_id, true, tab_source)
    }

    fn handle_pip_close(&self, keep_playing: bool, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let pip_info = {
            let mut state = self.lock();
            let info = state.model.pip.as_ref().map(|p| (p.pip_view_id, p.owner_tab_id));
            if !keep_playing && let Some((_, owner_tab_id)) = info {
                state.pip_auto_suppressed_tabs.insert(owner_tab_id);
            }
            info
        };
        let Some((pip_view_id, _)) = pip_info else {
            return Ok(());
        };
        self.close_pip_view(pip_view_id, keep_playing, tab_source)
    }

    fn close_pip_view(
        &self,
        pip_view_id: u64,
        keep_playing: bool,
        tab_source: Option<&Arc<dyn TabSource>>,
    ) -> CommandResult {
        if let Some(source) = tab_source {
            source.pip_close(pip_view_id, keep_playing)?;
        } else {
            self.feed_pip_closed(pip_view_id);
        }
        Ok(())
    }

    fn handle_pip_control(&self, action: PipControlAction, tab_source: Option<&Arc<dyn TabSource>>) -> CommandResult {
        let updated = {
            let mut state = self.lock();
            let Some(pip) = state.model.pip.as_mut().filter(|p| !p.hidden) else {
                return Ok(());
            };
            pip.apply_control(action);
            let pip_snap = pip.clone();
            // Keep the owner tab's MediaSession in sync for play/pause/mute/seek.
            let owner = pip_snap.owner_tab_id;
            let mut sessions_changed = false;
            if let Some(ms) = state
                .model
                .media_sessions
                .iter_mut()
                .find(|s| s.tab_id == owner && !s.sharing_mic && !s.sharing_camera)
            {
                match action {
                    PipControlAction::TogglePlay => {
                        ms.is_playing = pip_snap.is_playing;
                        sessions_changed = true;
                    }
                    PipControlAction::ToggleMute | PipControlAction::SetVolume(_) => {
                        ms.is_muted = pip_snap.is_muted;
                        sessions_changed = true;
                    }
                    PipControlAction::SeekBack | PipControlAction::SeekForward | PipControlAction::Seek(_) => {
                        ms.position_secs = pip_snap.position_secs;
                        sessions_changed = true;
                    }
                    PipControlAction::SetPlaybackRate(_) => {
                        ms.playback_rate = pip_snap.playback_rate;
                        sessions_changed = true;
                    }
                    _ => {}
                }
            }
            let sessions_snap = sessions_changed.then(|| state.model.media_sessions.clone());
            (pip_snap, sessions_snap)
        };

        let (pip_snap, sessions_snap) = updated;
        let playing = pip_snap.is_playing;
        let owner = pip_snap.owner_tab_id;
        let pip_view_id = pip_snap.pip_view_id;
        self.bus.publish(Event::PipChanged { pip: Some(pip_snap) });
        if let Some(sessions) = sessions_snap {
            self.bus.publish(Event::MediaSessionsChanged { sessions });
            self.sync_mpris();
        }
        if let Some(active) = self.wake_lock.set_pip_playing(playing) {
            self.set_wake_lock_active(active);
        }
        if let Some(source) = tab_source {
            source.pip_control(owner, pip_view_id, action)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::BrowserCore;
    use crate::model::SpaceId;
    use std::sync::Mutex;

    #[derive(Default)]
    struct RecordingTabSource {
        media_controls: Mutex<Vec<(TabId, MediaControl)>>,
        pip_toggles: Mutex<Vec<(TabId, Option<u64>, bool)>>,
        pip_closes: Mutex<Vec<(u64, bool)>>,
        pip_controls: Mutex<Vec<(TabId, u64, PipControlAction)>>,
        activated: Mutex<Vec<TabId>>,
        muted: Mutex<Vec<(TabId, bool)>>,
    }

    impl TabSource for RecordingTabSource {
        fn new_tab(&self, _url: Option<&str>, _after: Option<TabId>, _activate: bool) -> CommandResult {
            Ok(())
        }
        fn close_tab(&self, _tab_id: TabId, _force: bool) -> CommandResult {
            Ok(())
        }
        fn activate_tab(&self, tab_id: TabId) -> CommandResult {
            self.activated.lock().unwrap().push(tab_id);
            Ok(())
        }
        fn navigate_back(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn navigate_forward(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn reload(&self, _tab_id: TabId, _bypass_cache: bool) -> CommandResult {
            Ok(())
        }
        fn stop_loading(&self, _tab_id: TabId) -> CommandResult {
            Ok(())
        }
        fn load_url(&self, _tab_id: TabId, _input: &str) -> CommandResult {
            Ok(())
        }
        fn set_tab_muted(&self, tab_id: TabId, muted: bool) -> CommandResult {
            self.muted.lock().unwrap().push((tab_id, muted));
            Ok(())
        }
        fn media_session_control(&self, tab_id: TabId, control: MediaControl) -> CommandResult {
            self.media_controls.lock().unwrap().push((tab_id, control));
            Ok(())
        }
        fn pip_toggle_for_tab(&self, tab_id: TabId, video_ref: Option<u64>, auto_pip: bool) -> CommandResult {
            self.pip_toggles.lock().unwrap().push((tab_id, video_ref, auto_pip));
            Ok(())
        }
        fn pip_close(&self, pip_view_id: u64, video_keeps_playing: bool) -> CommandResult {
            self.pip_closes.lock().unwrap().push((pip_view_id, video_keeps_playing));
            Ok(())
        }
        fn pip_control(&self, owner_tab_id: TabId, pip_view_id: u64, action: PipControlAction) -> CommandResult {
            self.pip_controls
                .lock()
                .unwrap()
                .push((owner_tab_id, pip_view_id, action));
            Ok(())
        }
    }

    #[test]
    fn short_sound_under_1s_never_shows_card_and_confirmed_media_shows_after_1s() {
        let core = StubBackend::new();
        let bg_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| Some(t.id) != core.model().active_tab)
            .unwrap()
            .id;

        // Short notification ping starts, then stops before 1 s confirm fires.
        let gen1 = core
            .feed_tab_media_playback(
                bg_tab,
                MediaPlaybackUpdate {
                    title: Some("Ping".to_string()),
                    is_playing: Some(true),
                    ..Default::default()
                },
            )
            .expect("new real session returns confirm generation");
        assert!(media::visible_sessions(&core.model()).is_empty());

        core.feed_tab_media_stopped(bg_tab, false);
        core.feed_media_confirm_after(bg_tab, gen1);
        assert!(core.model().media_sessions.is_empty());

        // Real playback stays playing through the 1 s confirm.
        let gen2 = core
            .feed_tab_media_playback(
                bg_tab,
                MediaPlaybackUpdate {
                    title: Some("Symphony".to_string()),
                    artist: Some("Orchestra".to_string()),
                    is_playing: Some(true),
                    duration_secs: Some(Some(180.0)),
                    ..Default::default()
                },
            )
            .expect("second session returns confirm generation");
        assert!(media::visible_sessions(&core.model()).is_empty());

        core.feed_media_confirm_after(bg_tab, gen2);
        let model = core.model();
        let visible = media::visible_sessions(&model);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].title, "Symphony");
    }

    #[test]
    fn focus_switches_space_and_close_pauses_media() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingTabSource::default());
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);

        // Find a tab in Space 2 while Space 1 is active.
        assert_eq!(core.model().active_space, Some(SpaceId(1)));
        let space2_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| t.space_id == Some(SpaceId(2)))
            .unwrap()
            .id;

        core.feed_tab_media_playback(
            space2_tab,
            MediaPlaybackUpdate {
                title: Some("Space 2 Track".to_string()),
                is_playing: Some(true),
                confirm_immediately: true,
                ..Default::default()
            },
        );
        let session_id = core.model().media_sessions[0].id;

        // Focus switches to Space 2 AND activates the tab.
        core.invoke(Command::MediaSessionControl {
            session_id,
            control: MediaControl::Focus,
        })
        .unwrap();
        assert_eq!(core.model().active_space, Some(SpaceId(2)));
        assert_eq!(*source.activated.lock().unwrap(), vec![space2_tab]);

        // Close pauses playback and hides the card.
        core.invoke(Command::MediaSessionControl {
            session_id,
            control: MediaControl::Dismiss,
        })
        .unwrap();
        let s = &core.model().media_sessions[0];
        assert!(!s.is_playing);
        assert!(s.dismissed);
        assert!(
            source
                .media_controls
                .lock()
                .unwrap()
                .contains(&(space2_tab, MediaControl::Dismiss))
        );
    }

    #[test]
    fn tab_unload_and_close_remove_media_session() {
        let core = StubBackend::new();
        let sub = core.subscribe();
        let mut view_model = core.model();
        let bg_tab = view_model
            .tabs
            .iter()
            .find(|t| Some(t.id) != view_model.active_tab)
            .unwrap()
            .id;

        core.feed_tab_media_playback(
            bg_tab,
            MediaPlaybackUpdate {
                title: Some("Playing".to_string()),
                is_playing: Some(true),
                confirm_immediately: true,
                ..Default::default()
            },
        );
        while let Ok(ev) = sub.try_recv() {
            view_model.apply_event(&ev);
        }
        assert_eq!(view_model.media_sessions.len(), 1);

        // Discarding/unloading the tab removes its media card in both core and view model.
        core.invoke(Command::TabUnload { tab_id: Some(bg_tab) }).unwrap();
        while let Ok(ev) = sub.try_recv() {
            view_model.apply_event(&ev);
        }
        assert!(core.model().media_sessions.is_empty());
        assert!(view_model.media_sessions.is_empty());
    }

    #[test]
    fn pip_back_to_tab_switches_space_and_auto_pip_skips_muted_and_deliberate_close() {
        let core = StubBackend::new();
        let source = Arc::new(RecordingTabSource::default());
        core.attach_tab_source(Arc::clone(&source) as Arc<dyn TabSource>);

        let space1_tab = core.model().active_tab.unwrap();
        let space2_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| t.space_id == Some(SpaceId(2)))
            .unwrap()
            .id;

        // Open PiP owned by a Space 2 tab while on Space 1.
        core.feed_pip_opened(555, space2_tab, space2_tab.0, (1280, 720), false);
        assert!(core.model().pip.is_some());
        assert!(core.model().wake_lock_active);

        // Back to tab switches to Space 2, activates owner tab, and closes PiP keeping playback running.
        core.invoke(Command::PipBackToTab).unwrap();
        assert_eq!(core.model().active_space, Some(SpaceId(2)));
        assert_eq!(*source.pip_closes.lock().unwrap(), vec![(555, true)]);
        core.feed_pip_closed(555);
        assert!(core.model().pip.is_none());
        assert!(!core.model().wake_lock_active);

        // Enable auto-PiP on tab switch and test skipping muted & deliberate close.
        core.invoke(Command::SettingsSet {
            key: "pip.enable_when_switching_tabs".to_string(),
            value: "true".to_string(),
        })
        .unwrap();
        core.feed_tab_activated(Some(space1_tab));
        core.feed_tab_video_info(
            space1_tab,
            TabVideoInfo {
                eligible_pip_count: 1,
                has_playing_video: true,
                has_unmuted_playing_video: true,
                has_visible_playing_video: true,
                ..Default::default()
            },
        );
        // Switching away from space1_tab triggers auto-PiP.
        core.feed_tab_activated(Some(space2_tab));
        assert_eq!(*source.pip_toggles.lock().unwrap(), vec![(space1_tab, None, true)]);

        // Simulate auto-PiP opening, then user deliberately closing it -> suppresses next auto-PiP.
        core.feed_pip_opened(556, space1_tab, space1_tab.0, (1280, 720), true);
        core.invoke(Command::PipClose { keep_playing: false }).unwrap();
        core.feed_pip_closed(556);
        source.pip_toggles.lock().unwrap().clear();

        core.feed_tab_activated(Some(space1_tab));
        core.feed_tab_activated(Some(space2_tab));
        assert!(source.pip_toggles.lock().unwrap().is_empty());
    }

    #[test]
    fn media_snapshot_does_not_clear_mediasession_livestream() {
        let core = StubBackend::new();
        let tab_id = core.model().active_tab.unwrap();
        // MediaSession marks the stream live (e.g. setPositionState({ duration: Infinity / >= 900000 })).
        core.feed_tab_media_playback(
            tab_id,
            MediaPlaybackUpdate {
                title: Some("Zendia Radio Live".to_string()),
                is_playing: Some(true),
                duration_secs: Some(None),
                is_live: Some(true),
                can_seek: Some(false),
                confirm_immediately: true,
                ..Default::default()
            },
        );
        // Subsequent DOM MediaSnapshot reports the finite buffer duration (15 s) with is_live = None.
        core.feed_tab_media_playback(
            tab_id,
            MediaPlaybackUpdate {
                is_playing: Some(true),
                position_secs: Some(3.0),
                duration_secs: Some(Some(15.0)),
                is_live: None,
                ..Default::default()
            },
        );
        let session = core
            .model()
            .media_sessions
            .iter()
            .find(|s| s.tab_id == tab_id)
            .unwrap()
            .clone();
        assert!(session.is_live, "DOM snapshot must not clear MediaSession live mode");
        assert_eq!(session.duration_secs, None);
        assert!(!session.can_seek);
    }

    #[test]
    fn muted_silent_and_background_media_do_not_create_cards_but_muting_existing_updates_it() {
        use zendia_automation::AutomationResponse;

        let core = StubBackend::new();
        let active_tab = core.model().active_tab.unwrap();
        let bg_tab = core
            .model()
            .tabs
            .iter()
            .find(|t| t.id != active_tab)
            .unwrap()
            .id;

        let snapshot = |is_muted, has_audio, is_background, volume| AutomationResponse::MediaSnapshot {
            title: Some("Flow Background".to_string()),
            artist: Some("labs.google".to_string()),
            album: None,
            artwork_src: None,
            playback_state: "playing".to_string(),
            has_media: true,
            is_playing: true,
            is_muted,
            has_audio,
            is_background,
            volume,
            position_secs: 2.0,
            duration_secs: Some(12.0),
            is_live: false,
            playback_rate: 1.0,
            eligible_pip_count: 0,
            disabled_pip_count: 0,
            has_playing_video: true,
            has_unmuted_playing_video: !is_muted && volume > 0.0,
            has_visible_playing_video: true,
            is_in_pip: false,
            in_fullscreen: false,
            video_width: 1920,
            video_height: 1080,
            has_subtitles: false,
            subtitles_enabled: false,
            subtitle_text: String::new(),
            pip_video_present: false,
        };

        // Muted, silent (no audio track), and ambient background videos never create a card.
        core.feed_automation_response(bg_tab, snapshot(true, true, false, 1.0));
        core.feed_automation_response(bg_tab, snapshot(false, false, false, 1.0));
        core.feed_automation_response(bg_tab, snapshot(false, true, true, 1.0));
        core.feed_automation_response(bg_tab, snapshot(false, true, false, 0.0));
        assert!(core.model().media_sessions.is_empty());

        // Real audible playback creates exactly one session.
        core.feed_tab_media_playback(
            bg_tab,
            MediaPlaybackUpdate {
                title: Some("Real Track".to_string()),
                is_playing: Some(true),
                is_muted: Some(false),
                confirm_immediately: true,
                ..Default::default()
            },
        );
        assert_eq!(media::visible_sessions(&core.model()).len(), 1);

        // Muting an existing session keeps the card and marks it muted.
        core.feed_automation_response(bg_tab, snapshot(true, true, false, 1.0));
        let model = core.model();
        let sessions = media::visible_sessions(&model);
        assert_eq!(sessions.len(), 1);
        assert!(sessions[0].is_muted);
    }

    #[test]
    fn real_audible_tab_plus_background_video_tab_shows_only_one_visible_session() {
        use zendia_automation::AutomationResponse;

        let core = StubBackend::new();
        let tabs: Vec<TabId> = core.model().tabs.iter().map(|t| t.id).collect();
        let active_tab = tabs[0];
        let music_tab = tabs[1];
        let flow_tab = tabs[2];
        core.feed_tab_activated(Some(active_tab));

        core.feed_tab_media_playback(
            music_tab,
            MediaPlaybackUpdate {
                title: Some("Album Track".to_string()),
                is_playing: Some(true),
                is_muted: Some(false),
                confirm_immediately: true,
                ..Default::default()
            },
        );
        core.feed_automation_response(
            flow_tab,
            AutomationResponse::MediaSnapshot {
                title: Some("Google Flow Background".to_string()),
                artist: Some("labs.google".to_string()),
                album: None,
                artwork_src: None,
                playback_state: "playing".to_string(),
                has_media: true,
                is_playing: true,
                is_muted: false,
                has_audio: true,
                is_background: true,
                volume: 1.0,
                position_secs: 4.0,
                duration_secs: Some(10.0),
                is_live: false,
                playback_rate: 1.0,
                eligible_pip_count: 0,
                disabled_pip_count: 0,
                has_playing_video: true,
                has_unmuted_playing_video: true,
                has_visible_playing_video: true,
                is_in_pip: false,
                in_fullscreen: false,
                video_width: 1920,
                video_height: 1080,
                has_subtitles: false,
                subtitles_enabled: false,
                subtitle_text: String::new(),
                pip_video_present: false,
            },
        );

        let model = core.model();
        let visible = media::visible_sessions(&model);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].tab_id, music_tab);
    }
}
