/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Media playback, MediaSession, Picture-in-Picture, and Screen Wake Lock bridging for [`HubTabAdapter`].

use super::HubTabAdapter;
use crate::hub;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use zendia_automation::{AutomationRequest, AutomationResponse};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::commands::{Command, CommandResult};
use zendia_browser_core::media::{LIVESTREAM_DURATION_THRESHOLD_SECS, MEDIA_CONFIRM_DELAY_MS, MediaControl};
use zendia_browser_core::model::TabId;
use zendia_browser_core::pip::{
    PIP_AUTO_CLOSE_TIMEOUT_MS, PIP_SEEK_STEP_SECS, PIP_TOGGLE_MIN_VIDEO_SECS, PipControlAction,
};
use zendia_browser_core::stub::MediaPlaybackUpdate;
use zendia_browser_core::tab_source::TabUpdate;

/// Mutable media, PiP, and MediaSession tracking state inside [`HubTabAdapter`].
#[derive(Default)]
pub(super) struct MediaAdapterState {
    /// Hub views currently reporting `PlayingAudio`.
    pub audible_views: HashSet<u64>,
    /// Most recent tab that started audible playback, used to attribute the engine's global MediaSession.
    pub last_audible_tab: Option<TabId>,
    /// Tab currently attributed to the engine's single global `media_session_update` stream.
    pub global_session_tab: Option<TabId>,
    /// Actions supported by the engine's current global `MediaSessionState`.
    pub global_supported_actions: HashSet<Web_Bindings_MediaSessionAction>,
    /// Active Picture-in-Picture Hub views mapped to their owner tab.
    pub pip_views: HashMap<u64, TabId>,
    /// Tab for which auto-PiP was most recently requested, consumed when `pip_open` arrives.
    pub pending_auto_pip_tab: Option<TabId>,
    /// Last 1 s confirm generation scheduled per tab so duplicate signals never spawn duplicate timers.
    pub scheduled_confirm_gen: HashMap<TabId, u64>,
    /// Monotonic counter invalidating pending 1 s PiP auto-close timers.
    pub pip_auto_close_gen: u64,
    /// True while a 1 s PiP auto-close timer is already running so repeated 1 Hz snapshots do not reset it.
    pub pip_auto_close_armed: bool,
    /// Sequence counter for temporary artwork PNG files exported for MPRIS `mpris:artUrl`.
    pub artwork_seq: u64,
    /// Previous temporary artwork PNG file path so old files are cleaned up on update/shutdown.
    pub last_artwork_path: Option<PathBuf>,
    /// Guard ensuring [`HubTabAdapter::start_media_poller`] spawns only one background thread.
    pub poller_started: bool,
}

impl Drop for MediaAdapterState {
    fn drop(&mut self) {
        if let Some(path) = self.last_artwork_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl HubTabAdapter {
    /// Returns whether `view_id` is an active Picture-in-Picture Hub view.
    pub fn has_pip_view(&self, view_id: u64) -> bool {
        self.media_state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .pip_views
            .contains_key(&view_id)
    }

    /// Current Automation World configuration for the video hover PiP toggle.
    pub(super) fn pip_config(&self) -> AutomationRequest {
        let settings = self.core.model().settings;
        AutomationRequest::PipConfig {
            video_toggle_enabled: settings.pip_video_toggle_enabled,
            respect_disable_pip: settings.pip_respect_disable_pip,
            min_video_secs: PIP_TOGGLE_MIN_VIDEO_SECS,
        }
    }

    /// Pushes updated PiP hover-toggle settings to every open tab's Automation World.
    pub fn push_pip_config(&self) {
        let request = self.pip_config();
        let views: Vec<u64> = self.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
        for view_id in views {
            self.post_automation(view_id, request.clone(), true);
        }
    }

    /// Arms a single 1 s confirmation timer if `tab_id` has an unconfirmed playing media session.
    pub(super) fn ensure_media_confirm_scheduled(&self, tab_id: TabId) {
        let Some(generation) = self.core.unconfirmed_media_generation(tab_id) else {
            return;
        };
        let should_spawn = {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            if state.scheduled_confirm_gen.get(&tab_id).copied() == Some(generation) {
                false
            } else {
                state.scheduled_confirm_gen.insert(tab_id, generation);
                true
            }
        };
        if !should_spawn {
            return;
        }
        let core = Arc::clone(&self.core);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(MEDIA_CONFIRM_DELAY_MS));
            core.feed_media_confirm_after(tab_id, generation);
        });
    }

    /// Handles audio playback indicator transitions from `ViewTabIndicatorChange(PlayingAudio)` or `ViewStateChanged`.
    pub(super) fn on_audio_indicator_changed(&self, view_id: u64, playing: bool) {
        if !self.has_view(view_id) || self.is_auxiliary_view(view_id) || self.has_pip_view(view_id) {
            return;
        }
        let tab_id = self.tab_id_for_view(view_id);
        let changed = {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            if playing {
                state.last_audible_tab = Some(tab_id);
                state.audible_views.insert(view_id)
            } else {
                state.audible_views.remove(&view_id)
            }
        };
        if !changed {
            return;
        }
        self.core.feed_tab_updated(
            tab_id,
            TabUpdate {
                is_audible: Some(playing),
                ..TabUpdate::default()
            },
        );
        if playing {
            let _ = self.core.feed_tab_media_playback(
                tab_id,
                MediaPlaybackUpdate {
                    is_playing: Some(true),
                    ..Default::default()
                },
            );
            self.ensure_media_confirm_scheduled(tab_id);
        } else {
            // Unconfirmed sessions (< 1 s ping) are discarded immediately; confirmed sessions pause until probed.
            self.core.feed_tab_media_stopped(tab_id, true);
        }
        self.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
    }

    /// Mirrors `plays_audio_indicator_visible` and `page_mute_state` from `Hub_ViewState`.
    pub(super) fn sync_view_audio_and_mute(&self, view_id: u64, state: &Hub_ViewState) {
        if !self.has_view(view_id) || self.is_auxiliary_view(view_id) || self.has_pip_view(view_id) {
            return;
        }
        let tab_id = self.tab_id_for_view(view_id);
        let is_muted = state.page_mute_state == Web_HTML_MuteState::Muted;
        self.core.feed_tab_mute_changed(tab_id, is_muted);
        self.on_audio_indicator_changed(view_id, state.plays_audio_indicator_visible);
    }

    /// Cleans up per-view media tracking when a tab view closes, unloads, or crashes.
    pub(super) fn clear_view_media_tracking(&self, view_id: u64, tab_id: TabId) {
        let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
        state.audible_views.remove(&view_id);
        if state.last_audible_tab == Some(tab_id) {
            state.last_audible_tab = None;
        }
        if state.global_session_tab == Some(tab_id) {
            state.global_session_tab = None;
            state.global_supported_actions.clear();
        }
        state.scheduled_confirm_gen.remove(&tab_id);
    }

    /// Handles Ladybird's global `MediaSessionUpdate` Hub message and attributes it to the best-matching tab.
    pub fn on_media_session_update(&self, session: Option<Web_MediaSession_MediaSessionState>) {
        let Some(session) = session else {
            let prev_tab = {
                let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
                state.global_supported_actions.clear();
                state.global_session_tab.take()
            };
            if let Some(tab_id) = prev_tab
                && let Ok(view_id) = self.view_id_for_tab(tab_id, "media.snapshot")
            {
                self.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
            }
            return;
        };
        if session.playback_state == Web_Bindings_MediaSessionPlaybackState::None {
            let prev_tab = {
                let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
                state.global_supported_actions.clear();
                state.global_session_tab.take()
            };
            if let Some(tab_id) = prev_tab
                && let Ok(view_id) = self.view_id_for_tab(tab_id, "media.snapshot")
            {
                self.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
            }
            return;
        }

        let is_playing = session.playback_state == Web_Bindings_MediaSessionPlaybackState::Playing;
        let title = session
            .title
            .as_str()
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let artist = session
            .artist
            .as_str()
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let album = session
            .album
            .as_str()
            .ok()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let Some(tab_id) = self.attribute_global_media_session(is_playing, title.as_deref()) else {
            return;
        };

        let supported: HashSet<Web_Bindings_MediaSessionAction> = session.supported_actions.iter().copied().collect();
        let has_previous = supported.contains(&Web_Bindings_MediaSessionAction::Previoustrack);
        let has_next = supported.contains(&Web_Bindings_MediaSessionAction::Nexttrack);
        let has_seek_action = supported.contains(&Web_Bindings_MediaSessionAction::Seekto)
            || supported.contains(&Web_Bindings_MediaSessionAction::Seekbackward)
            || supported.contains(&Web_Bindings_MediaSessionAction::Seekforward);

        let (position_secs, duration_secs, playback_rate, is_live, can_seek) = if let Some(pos) =
            session.position.as_ref()
        {
            let live = !pos.duration.is_finite() || pos.duration >= f64::from(LIVESTREAM_DURATION_THRESHOLD_SECS);
            let dur = if live || pos.duration <= 0.0 {
                None
            } else {
                Some(pos.duration as f32)
            };
            let rate = (pos.playback_rate.is_finite() && pos.playback_rate > 0.0).then_some(pos.playback_rate as f32);
            let position = (pos.position.is_finite() && pos.position >= 0.0).then_some(pos.position as f32);
            (position, Some(dur), rate, Some(live), Some(!live))
        } else {
            (None, None, None, None, has_seek_action.then_some(true))
        };

        let artwork_url = session
            .artwork
            .and_then(|bmp| bmp.0)
            .and_then(|bitmap| self.write_artwork_bitmap(&bitmap));

        {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            state.global_session_tab = Some(tab_id);
            state.global_supported_actions = supported;
        }

        let _ = self.core.feed_tab_media_playback(
            tab_id,
            MediaPlaybackUpdate {
                title,
                artist,
                album,
                artwork_url: artwork_url.map(Some),
                is_playing: Some(is_playing),
                position_secs,
                duration_secs,
                playback_rate,
                is_live,
                has_previous: Some(has_previous),
                has_next: Some(has_next),
                can_seek,
                ..Default::default()
            },
        );
        if is_playing {
            self.ensure_media_confirm_scheduled(tab_id);
        }
    }

    fn attribute_global_media_session(&self, is_playing: bool, session_title: Option<&str>) -> Option<TabId> {
        let model = self.core.model();
        let state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
        let has_tab = |tid: TabId| model.tab(tid).is_some();
        let is_audible = |tid: TabId| {
            model
                .tab(tid)
                .and_then(|t| t.view_id)
                .is_some_and(|vid| state.audible_views.contains(&vid))
        };

        if let Some(tid) = state.last_audible_tab
            && has_tab(tid)
            && is_audible(tid)
        {
            return Some(tid);
        }
        if let Some(tid) = state.global_session_tab
            && has_tab(tid)
            && (!is_playing || is_audible(tid) || model.media_sessions.iter().any(|s| s.tab_id == tid))
        {
            return Some(tid);
        }
        if let Some(vid) = state.audible_views.iter().next().copied() {
            let tid = self.tab_id_for_view(vid);
            if has_tab(tid) {
                return Some(tid);
            }
        }
        if let Some(title) = session_title
            && let Some(tab) = model
                .tabs
                .iter()
                .find(|t| !t.title.is_empty() && t.title.eq_ignore_ascii_case(title))
        {
            return Some(tab.id);
        }
        if let Some(session) = model.media_sessions.last()
            && has_tab(session.tab_id)
        {
            return Some(session.tab_id);
        }
        model.active_tab.filter(|&tid| has_tab(tid))
    }

    fn write_artwork_bitmap(&self, bitmap: &SharedBitmap) -> Option<String> {
        let (width, height, rgba) = crate::frames::read_bitmap_as_rgba(bitmap)?;
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let (path, old_path) = {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            state.artwork_seq = state.artwork_seq.wrapping_add(1);
            let path = dir.join(format!(
                "zendia-mpris-art-{}-{}.png",
                std::process::id(),
                state.artwork_seq
            ));
            let old = state.last_artwork_path.replace(path.clone());
            (path, old)
        };
        if let Some(old) = old_path {
            let _ = std::fs::remove_file(old);
        }
        let file = std::fs::File::create(&path).ok()?;
        let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
        url::Url::from_file_path(&path).ok().map(String::from)
    }

    /// Forwards `ViewScreenWakeLockStateChanged` from Hub to the wake-lock coordinator.
    pub fn on_screen_wake_lock_state_changed(&self, view_id: u64, state: Web_ScreenWakeLockState) {
        self.core
            .feed_engine_wake_lock(view_id, state == Web_ScreenWakeLockState::Acquired);
    }

    /// Handles `PipOpen` from Hub: registers the PiP view, configures CPU backing-store presentation, and asks the
    /// UI to open the floating PiP window.
    pub fn on_pip_open(&self, view_id: u64, owner_view_id: u64, video_size: Gfx_IntSize) {
        let owner_tab_id = self.tab_id_for_view(owner_view_id);
        let opened_by_auto_pip = {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            state.pip_views.insert(view_id, owner_tab_id);
            state.pip_auto_close_gen = state.pip_auto_close_gen.wrapping_add(1);
            state.pip_auto_close_armed = false;
            state.pending_auto_pip_tab.take() == Some(owner_tab_id)
        };

        let (_, device_pixel_ratio) = self.viewport();
        let dpr = if device_pixel_ratio > 0.0 {
            device_pixel_ratio
        } else {
            1.0
        };
        let initial = zendia_browser_core::pip::initial_size((video_size.width, video_size.height), (1920, 1080));
        let hub = hub::connection();
        hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
            view_id,
            presents_from_cpu_memory: true,
        });
        hub.post_or_log(server::ViewSetHostsRemoteLayer {
            view_id,
            hosts_remote_layer: false,
        });
        hub.post_or_log(server::ViewSetViewport {
            view_id,
            size: Web_DevicePixelSize {
                width: (f64::from(initial.0) * dpr).round() as i32,
                height: (f64::from(initial.1) * dpr).round() as i32,
            },
            device_pixel_ratio: dpr,
        });
        hub.post_or_log(server::ViewSetCurrentTabOfWindow {
            view_id,
            current_tab_of_window: true,
        });
        hub.post_or_log(server::ViewSetSystemVisibilityState {
            view_id,
            visibility_state: Web_HTML_VisibilityState::Visible,
        });

        self.core.feed_pip_opened(
            view_id,
            owner_tab_id,
            owner_view_id,
            (video_size.width, video_size.height),
            opened_by_auto_pip,
        );
        self.post_automation(owner_view_id, AutomationRequest::MediaSnapshot, false);
    }

    /// Handles `PipSetVideoSize` from Hub.
    pub fn on_pip_set_video_size(&self, view_id: u64, video_size: Gfx_IntSize) {
        self.core
            .feed_pip_video_size_changed(view_id, (video_size.width, video_size.height));
    }

    /// Handles `PipHide` from Hub.
    pub fn on_pip_hide(&self, view_id: u64) {
        self.core.feed_pip_hidden(view_id);
    }

    /// Handles `PipClose` from Hub.
    pub fn on_pip_close(&self, view_id: u64) {
        {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            state.pip_views.remove(&view_id);
            state.pip_auto_close_gen = state.pip_auto_close_gen.wrapping_add(1);
            state.pip_auto_close_armed = false;
        }
        self.core.feed_pip_closed(view_id);
    }

    /// Handles `ViewPictureInPictureControlActivated` (if Compositor overlay controls are ever activated).
    pub fn on_pip_control_activated(&self, _view_id: u64, control: Compositing_PictureInPictureControl) {
        let cmd = match control {
            Compositing_PictureInPictureControl::BackToTab => Command::PipBackToTab,
            Compositing_PictureInPictureControl::Close => Command::PipClose { keep_playing: false },
        };
        let _ = self.core.invoke(cmd);
    }

    /// Post-processes unsolicited media/PiP automation responses (1 s confirm timer and 1 s PiP auto-close).
    pub(super) fn on_media_automation_event(self: &Arc<Self>, view_id: u64, response: &AutomationResponse) {
        let tab_id = self.tab_id_for_view(view_id);
        match response {
            AutomationResponse::MediaSnapshot { pip_video_present, .. } => {
                self.ensure_media_confirm_scheduled(tab_id);
                let pip_owner_matches = self
                    .core
                    .model()
                    .pip
                    .as_ref()
                    .is_some_and(|p| !p.hidden && p.owner_tab_id == tab_id);
                if pip_owner_matches {
                    if *pip_video_present {
                        let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
                        state.pip_auto_close_gen = state.pip_auto_close_gen.wrapping_add(1);
                        state.pip_auto_close_armed = false;
                    } else {
                        self.schedule_pip_auto_close(tab_id);
                    }
                }
            }
            AutomationResponse::PipVideoGone => {
                let pip_owner_matches = self
                    .core
                    .model()
                    .pip
                    .as_ref()
                    .is_some_and(|p| !p.hidden && p.owner_tab_id == tab_id);
                if pip_owner_matches {
                    self.schedule_pip_auto_close(tab_id);
                }
            }
            _ => {}
        }
    }

    fn schedule_pip_auto_close(self: &Arc<Self>, owner_tab_id: TabId) {
        let Some(generation) = ({
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            if state.pip_auto_close_armed {
                None
            } else {
                state.pip_auto_close_armed = true;
                state.pip_auto_close_gen = state.pip_auto_close_gen.wrapping_add(1);
                Some(state.pip_auto_close_gen)
            }
        }) else {
            return;
        };
        let adapter = Arc::clone(self);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(PIP_AUTO_CLOSE_TIMEOUT_MS));
            let still_current = {
                let mut state = adapter.media_state.lock().unwrap_or_else(|error| error.into_inner());
                if state.pip_auto_close_gen == generation {
                    state.pip_auto_close_armed = false;
                    true
                } else {
                    false
                }
            };
            if !still_current {
                return;
            }
            let pip_still_for_tab = adapter
                .core
                .model()
                .pip
                .as_ref()
                .is_some_and(|p| !p.hidden && p.owner_tab_id == owner_tab_id);
            if !pip_still_for_tab {
                return;
            }
            // Re-check whether a SPA swapped the video back in before closing.
            let still_present = matches!(
                adapter.eval_automation_sync(
                    owner_tab_id,
                    AutomationRequest::MediaSnapshot,
                    Duration::from_millis(400),
                ),
                Ok(AutomationResponse::MediaSnapshot {
                    pip_video_present: true,
                    ..
                })
            );
            if !still_present {
                let _ = adapter.core.invoke(Command::PipClose { keep_playing: false });
            }
        });
    }

    /// Starts the lightweight 1 Hz background poller that refreshes playback position/state ONLY while a media
    /// session or Picture-in-Picture window is active.
    pub fn start_media_poller(self: &Arc<Self>) {
        {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            if state.poller_started {
                return;
            }
            state.poller_started = true;
        }
        let weak = Arc::downgrade(self);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let Some(adapter) = weak.upgrade() else {
                    break;
                };
                let model = adapter.core.model();
                let mut views_to_poll: HashSet<u64> = HashSet::new();
                if let Some(pip) = model.pip.as_ref().filter(|p| !p.hidden) {
                    views_to_poll.insert(pip.owner_view_id);
                }
                for session in &model.media_sessions {
                    if !session.dismissed
                        && !session.sharing_mic
                        && !session.sharing_camera
                        && session.is_playing
                        && let Some(view_id) = model.tab(session.tab_id).and_then(|t| t.view_id)
                    {
                        views_to_poll.insert(view_id);
                    }
                }
                if let Some(active) = model.active_tab
                    && model.tab_videos.get(&active).is_some_and(|v| v.has_playing_video)
                    && let Some(view_id) = model.tab(active).and_then(|t| t.view_id)
                {
                    views_to_poll.insert(view_id);
                }
                for view_id in views_to_poll {
                    adapter.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
                }
            }
        });
    }

    /// Implementation of [`TabSource::media_session_control`].
    pub(super) fn send_media_session_control(&self, tab_id: TabId, control: MediaControl) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "media.session")?;
        let (is_global, supported) = {
            let state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            (
                state.global_session_tab == Some(tab_id),
                state.global_supported_actions.clone(),
            )
        };
        // Note: `media::apply_control` has already updated `session.is_playing` to the target state before calling us.
        let target_playing = self
            .core
            .model()
            .media_sessions
            .iter()
            .find(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera)
            .is_some_and(|s| s.is_playing);

        match control {
            MediaControl::TogglePlay => {
                if is_global {
                    let action = if target_playing {
                        Web_Bindings_MediaSessionAction::Play
                    } else {
                        Web_Bindings_MediaSessionAction::Pause
                    };
                    hub::connection().post_or_log(server::MediaSessionAction {
                        action,
                        seek_offset: None,
                        seek_time: None,
                        fast_seek: None,
                    });
                } else {
                    self.post_automation(
                        view_id,
                        AutomationRequest::MediaElementControl {
                            action: if target_playing { "play" } else { "pause" }.to_string(),
                            video_ref: None,
                            value: None,
                            text: None,
                        },
                        false,
                    );
                }
            }
            MediaControl::Previous => {
                if is_global && supported.contains(&Web_Bindings_MediaSessionAction::Previoustrack) {
                    hub::connection().post_or_log(server::MediaSessionAction {
                        action: Web_Bindings_MediaSessionAction::Previoustrack,
                        seek_offset: None,
                        seek_time: None,
                        fast_seek: None,
                    });
                } else {
                    self.post_automation(
                        view_id,
                        AutomationRequest::MediaElementControl {
                            action: zendia_automation::media_action::SEEK_OFFSET.to_string(),
                            video_ref: None,
                            value: Some(-10.0),
                            text: None,
                        },
                        false,
                    );
                }
            }
            MediaControl::Next => {
                if is_global && supported.contains(&Web_Bindings_MediaSessionAction::Nexttrack) {
                    hub::connection().post_or_log(server::MediaSessionAction {
                        action: Web_Bindings_MediaSessionAction::Nexttrack,
                        seek_offset: None,
                        seek_time: None,
                        fast_seek: None,
                    });
                } else {
                    self.post_automation(
                        view_id,
                        AutomationRequest::MediaElementControl {
                            action: zendia_automation::media_action::SEEK_OFFSET.to_string(),
                            video_ref: None,
                            value: Some(10.0),
                            text: None,
                        },
                        false,
                    );
                }
            }
            MediaControl::Seek(position_secs) => {
                if is_global && supported.contains(&Web_Bindings_MediaSessionAction::Seekto) {
                    hub::connection().post_or_log(server::MediaSessionAction {
                        action: Web_Bindings_MediaSessionAction::Seekto,
                        seek_offset: None,
                        seek_time: Some(f64::from(position_secs)),
                        fast_seek: Some(false),
                    });
                } else {
                    self.post_automation(
                        view_id,
                        AutomationRequest::MediaElementControl {
                            action: zendia_automation::media_action::SEEK_TO.to_string(),
                            video_ref: None,
                            value: Some(f64::from(position_secs)),
                            text: None,
                        },
                        false,
                    );
                }
            }
            MediaControl::Dismiss => {
                if is_global {
                    hub::connection().post_or_log(server::MediaSessionAction {
                        action: Web_Bindings_MediaSessionAction::Pause,
                        seek_offset: None,
                        seek_time: None,
                        fast_seek: None,
                    });
                }
                self.post_automation(
                    view_id,
                    AutomationRequest::MediaElementControl {
                        action: zendia_automation::media_action::PAUSE.to_string(),
                        video_ref: None,
                        value: None,
                        text: None,
                    },
                    false,
                );
            }
            MediaControl::ToggleMute => {
                hub::connection().post_or_log(server::ViewTogglePageMuteState { view_id });
            }
            MediaControl::Focus
            | MediaControl::PictureInPicture
            | MediaControl::ToggleMic
            | MediaControl::ToggleCamera => {}
        }
        Ok(())
    }

    /// Implementation of [`TabSource::pip_toggle_for_tab`].
    ///
    /// Runs `enter_pip` in the activation world: the engine gives the page user activation first (the user pressed
    /// Zendia's own Picture-in-Picture control), so `requestPictureInPicture()` passes its gesture check without a
    /// synthetic click.
    pub(super) fn request_pip_toggle_for_tab(
        &self,
        tab_id: TabId,
        video_ref: Option<u64>,
        auto_pip: bool,
    ) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "pip.toggle")?;
        if auto_pip {
            self.media_state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .pending_auto_pip_tab = Some(tab_id);
        }
        let request = AutomationRequest::MediaElementControl {
            action: zendia_automation::media_action::ENTER_PIP.to_string(),
            video_ref,
            value: None,
            text: None,
        };
        self.post_automation_in_world(
            view_id,
            request,
            false,
            None,
            zendia_automation::AUTOMATION_ACTIVATION_WORLD_NAME,
        );
        Ok(())
    }

    /// Implementation of [`TabSource::pip_close`].
    pub(super) fn send_pip_close(&self, pip_view_id: u64, video_keeps_playing: bool) -> CommandResult {
        hub::connection().post_or_log(server::PipDidClose {
            view_id: pip_view_id,
            video_keeps_playing,
        });
        Ok(())
    }

    /// Implementation of [`TabSource::pip_control`].
    pub(super) fn send_pip_control(
        &self,
        owner_tab_id: TabId,
        _pip_view_id: u64,
        action: PipControlAction,
    ) -> CommandResult {
        let view_id = self.view_id_for_tab(owner_tab_id, "pip.control")?;
        let request = match action {
            PipControlAction::TogglePlay => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::TOGGLE_PLAY.to_string(),
                video_ref: None,
                value: None,
                text: None,
            },
            PipControlAction::SeekBack => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::SEEK_OFFSET.to_string(),
                video_ref: None,
                value: Some(-f64::from(PIP_SEEK_STEP_SECS)),
                text: None,
            },
            PipControlAction::SeekForward => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::SEEK_OFFSET.to_string(),
                video_ref: None,
                value: Some(f64::from(PIP_SEEK_STEP_SECS)),
                text: None,
            },
            PipControlAction::Seek(position_secs) => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::SEEK_TO.to_string(),
                video_ref: None,
                value: Some(f64::from(position_secs)),
                text: None,
            },
            PipControlAction::ToggleMute => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::TOGGLE_MUTE.to_string(),
                video_ref: None,
                value: None,
                text: None,
            },
            PipControlAction::SetVolume(volume) => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::SET_VOLUME.to_string(),
                video_ref: None,
                value: Some(f64::from(volume)),
                text: None,
            },
            PipControlAction::SetPlaybackRate(rate) => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::SET_PLAYBACK_RATE.to_string(),
                video_ref: None,
                value: Some(f64::from(rate)),
                text: None,
            },
            PipControlAction::ToggleSubtitles => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::TOGGLE_SUBTITLES.to_string(),
                video_ref: None,
                value: None,
                text: None,
            },
            PipControlAction::SetSubtitleSize(size) => AutomationRequest::MediaElementControl {
                action: zendia_automation::media_action::SET_SUBTITLE_SIZE.to_string(),
                video_ref: None,
                value: None,
                text: Some(size.as_str().to_string()),
            },
            PipControlAction::ToggleFullscreen => return Ok(()),
        };
        self.post_automation(view_id, request, false);
        Ok(())
    }
}
