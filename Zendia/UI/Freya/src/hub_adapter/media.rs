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
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};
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
    /// The actions of each view's own Media Session (`zendia_view_media_session_update`), while it has one.
    pub session_actions: HashMap<u64, HashSet<Web_Bindings_MediaSessionAction>>,
    /// Active Picture-in-Picture Hub views mapped to their owner tab.
    pub pip_views: HashMap<u64, TabId>,
    /// Tab for which auto-PiP was most recently requested, consumed when `pip_open` arrives.
    pub pending_auto_pip_tab: Option<TabId>,
    /// The Picture-in-Picture views that show a document of their own, not a video.
    pub document_pip_views: std::collections::HashSet<u64>,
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
    /// Guard ensuring the lazy media poller thread is spawned at most once.
    pub poller_started: bool,
    /// Weak reference to [`HubTabAdapter`] stored by [`HubTabAdapter::start_media_poller`] so the
    /// poller thread is only spawned on demand once a media session or PiP becomes active.
    pub poller_adapter: Option<Weak<HubTabAdapter>>,
    /// Condvar pair waking the parked media poller when media/PiP activity starts or shuts down.
    pub poller_wake: Arc<(Mutex<bool>, Condvar)>,
}

/// How often a view that plays is asked how far it is.
const MEDIA_POLL_INTERVAL: Duration = Duration::from_secs(1);

/// When each polled view was last asked.
///
/// NB: Each answer wakes the poller, as it may be the first news of a view that plays. Waking up must therefore not be
///     a reason to ask again: that had the UI, the Hub and the page ask and answer each other without a pause.
#[derive(Default)]
struct MediaPolls {
    asked: HashMap<u64, Instant>,
}

impl MediaPolls {
    /// The `views` to ask now, and how long until the next one is due.
    fn due(&mut self, views: &HashSet<u64>, now: Instant) -> (Vec<u64>, Duration) {
        self.asked.retain(|view_id, _| views.contains(view_id));
        let mut due = Vec::new();
        let mut wait = MEDIA_POLL_INTERVAL;
        for &view_id in views {
            let left = self.asked.get(&view_id).map_or(Duration::ZERO, |asked| {
                MEDIA_POLL_INTERVAL.saturating_sub(now.saturating_duration_since(*asked))
            });
            if left.is_zero() {
                self.asked.insert(view_id, now);
                due.push(view_id);
            } else {
                wait = wait.min(left);
            }
        }
        (due, wait)
    }
}

impl Drop for MediaAdapterState {
    fn drop(&mut self) {
        if let Some(path) = self.last_artwork_path.take() {
            let _ = std::fs::remove_file(path);
        }
        let (lock, cvar) = &*self.poller_wake;
        *lock.lock().unwrap_or_else(|error| error.into_inner()) = true;
        cvar.notify_all();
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
            self.post_automation(view_id, request.clone(), false);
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
            self.wake_media_poller();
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
        state.session_actions.remove(&view_id);
        state.scheduled_confirm_gen.remove(&tab_id);
    }

    /// Handles `zendia_view_media_session_update`: the view's own Media Session (its tab's card), or none any more.
    ///
    /// The engine's global `media_session_update` (one "now playing" for the system) is not used: the card is per tab,
    /// and MPRIS is fed from the cards by the core.
    pub fn on_view_media_session_update(&self, view_id: u64, session: Option<Web_MediaSession_MediaSessionState>) {
        if !self.has_view(view_id) || self.is_auxiliary_view(view_id) || self.has_pip_view(view_id) {
            return;
        }
        let tab_id = self.tab_id_for_view(view_id);
        let session = session.filter(|s| s.playback_state != Web_Bindings_MediaSessionPlaybackState::None);
        let Some(session) = session else {
            let had_session = self
                .media_state
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .session_actions
                .remove(&view_id)
                .is_some();
            // The page's media elements take over the card (`MediaSnapshot`).
            if had_session {
                self.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
            }
            return;
        };

        let is_playing = session.playback_state == Web_Bindings_MediaSessionPlaybackState::Playing;
        let text = |value: &libipc_rust::wire::Utf8String| {
            value
                .as_str()
                .ok()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        let (title, artist, album) = (text(&session.title), text(&session.artist), text(&session.album));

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

        self.media_state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .session_actions
            .insert(view_id, supported);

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
            self.wake_media_poller();
        }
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
    /// The Picture-in-Picture window about to open shows a document of its own (`zendia_pip_is_document`).
    pub fn on_pip_is_document(&self, view_id: u64) {
        self.media_state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .document_pip_views
            .insert(view_id);
        self.core.feed_document_pip_pending(view_id);
    }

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
        let is_document = self
            .media_state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .document_pip_views
            .contains(&view_id);
        let initial = if is_document {
            zendia_browser_core::pip::document_window_size((video_size.width, video_size.height), (1920, 1080))
        } else {
            zendia_browser_core::pip::initial_size((video_size.width, video_size.height), (1920, 1080))
        };
        let hub = hub::connection();
        hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
            view_id,
            presents_from_cpu_memory: true,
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
        // A document Picture-in-Picture window shows a page, not a video: there's no video whose going away closes it.
        if !is_document {
            self.post_automation(owner_view_id, AutomationRequest::MediaSnapshot, false);
        }
        self.wake_media_poller();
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
            state.document_pip_views.remove(&view_id);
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
                self.wake_media_poller();
                let pip_owner_matches = self
                    .core
                    .model()
                    .pip
                    .as_ref()
                    .is_some_and(|p| !p.hidden && !p.is_document && p.owner_tab_id == tab_id);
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
                    .is_some_and(|p| !p.hidden && !p.is_document && p.owner_tab_id == tab_id);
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
                .is_some_and(|p| !p.hidden && !p.is_document && p.owner_tab_id == owner_tab_id);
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

    /// Registers the adapter for demand-driven 1 Hz media/PiP polling.
    ///
    /// No background thread is spawned until a media session or Picture-in-Picture window actually becomes active,
    /// and the thread parks indefinitely on a [`Condvar`] whenever nothing needs polling (0 idle wakeups).
    pub fn start_media_poller(self: &Arc<Self>) {
        let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
        state.poller_adapter = Some(Arc::downgrade(self));
    }

    /// Spawns (once) or wakes the demand-driven media/PiP poller thread.
    pub(super) fn wake_media_poller(&self) {
        let (spawn_args, wake) = {
            let mut state = self.media_state.lock().unwrap_or_else(|error| error.into_inner());
            let wake = Arc::clone(&state.poller_wake);
            let spawn_args = if !state.poller_started {
                if let Some(weak) = state.poller_adapter.clone() {
                    state.poller_started = true;
                    Some((weak, Arc::clone(&wake)))
                } else {
                    None
                }
            } else {
                None
            };
            (spawn_args, wake)
        };
        if let Some((weak, poller_wake)) = spawn_args {
            let _ = std::thread::Builder::new()
                .name("zendia-media-poller".into())
                .spawn(move || {
                    let mut polls = MediaPolls::default();
                    loop {
                        let Some(adapter) = weak.upgrade() else {
                            break;
                        };
                        let views_to_poll = {
                            let model = adapter.core.model();
                            let active_tab = model.active_tab;
                            let mut views: HashSet<u64> = HashSet::new();
                            if let Some(pip) = model.pip.as_ref().filter(|p| !p.hidden) {
                                views.insert(pip.owner_view_id);
                            }
                            // Background-tab media cards display live progress in the sidebar; the active tab's card is
                            // hidden (and play/pause/ended/durationchange DOM events push state transitions immediately),
                            // so avoid polling the active tab every second unless Picture-in-Picture is open for it.
                            for session in &model.media_sessions {
                                if !session.dismissed
                                    && !session.sharing_mic
                                    && !session.sharing_camera
                                    && session.is_playing
                                    && Some(session.tab_id) != active_tab
                                    && let Some(view_id) = model.tab(session.tab_id).and_then(|t| t.view_id)
                                {
                                    views.insert(view_id);
                                }
                            }
                            views
                        };
                        if views_to_poll.is_empty() {
                            drop(adapter);
                            let (lock, cvar) = &*poller_wake;
                            let mut woken = lock.lock().unwrap_or_else(|error| error.into_inner());
                            while !*woken {
                                woken = cvar.wait(woken).unwrap_or_else(|error| error.into_inner());
                            }
                            *woken = false;
                            continue;
                        }
                        let (due, wait) = polls.due(&views_to_poll, Instant::now());
                        for view_id in due {
                            adapter.post_automation(view_id, AutomationRequest::MediaSnapshot, false);
                        }
                        drop(adapter);
                        let (lock, cvar) = &*poller_wake;
                        let woken = lock.lock().unwrap_or_else(|error| error.into_inner());
                        let (mut guard, _) = cvar
                            .wait_timeout_while(woken, wait, |flag| !*flag)
                            .unwrap_or_else(|error| error.into_inner());
                        *guard = false;
                    }
                });
        } else {
            let (lock, cvar) = &*wake;
            *lock.lock().unwrap_or_else(|error| error.into_inner()) = true;
            cvar.notify_one();
        }
    }

    /// Implementation of [`TabSource::media_session_control`].
    ///
    /// A control goes to the tab's own Media Session when the page handles that action, otherwise to its media
    /// elements in the Automation World.
    pub(super) fn send_media_session_control(&self, tab_id: TabId, control: MediaControl) -> CommandResult {
        let view_id = self.view_id_for_tab(tab_id, "media.session")?;
        let supported = self
            .media_state
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .session_actions
            .get(&view_id)
            .cloned()
            .unwrap_or_default();
        // Note: `media::apply_control` has already updated `session.is_playing` to the target state before calling us.
        let target_playing = self
            .core
            .model()
            .media_sessions
            .iter()
            .find(|s| s.tab_id == tab_id && !s.sharing_mic && !s.sharing_camera)
            .is_some_and(|s| s.is_playing);

        let session_action = |action: Web_Bindings_MediaSessionAction, seek_time: Option<f64>| {
            if !supported.contains(&action) {
                return false;
            }
            hub::connection().post_or_log(server::ZendiaViewMediaSessionAction {
                view_id,
                action,
                seek_offset: None,
                seek_time,
                fast_seek: seek_time.map(|_| false),
            });
            true
        };
        let element_control = |action: &str, value: Option<f64>| {
            self.post_automation(
                view_id,
                AutomationRequest::MediaElementControl {
                    action: action.to_string(),
                    video_ref: None,
                    value,
                    text: None,
                },
                false,
            );
        };

        match control {
            MediaControl::TogglePlay => {
                let action = if target_playing {
                    Web_Bindings_MediaSessionAction::Play
                } else {
                    Web_Bindings_MediaSessionAction::Pause
                };
                if !session_action(action, None) {
                    let name = if target_playing {
                        zendia_automation::media_action::PLAY
                    } else {
                        zendia_automation::media_action::PAUSE
                    };
                    element_control(name, None);
                }
                if target_playing {
                    self.wake_media_poller();
                }
            }
            MediaControl::Previous => {
                if !session_action(Web_Bindings_MediaSessionAction::Previoustrack, None) {
                    element_control(zendia_automation::media_action::SEEK_OFFSET, Some(-10.0));
                }
            }
            MediaControl::Next => {
                if !session_action(Web_Bindings_MediaSessionAction::Nexttrack, None) {
                    element_control(zendia_automation::media_action::SEEK_OFFSET, Some(10.0));
                }
            }
            MediaControl::Seek(position_secs) => {
                if !session_action(Web_Bindings_MediaSessionAction::Seekto, Some(f64::from(position_secs))) {
                    element_control(zendia_automation::media_action::SEEK_TO, Some(f64::from(position_secs)));
                }
            }
            MediaControl::Dismiss => {
                session_action(Web_Bindings_MediaSessionAction::Pause, None);
                element_control(zendia_automation::media_action::PAUSE, None);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_does_not_bring_the_next_question_forward() {
        let mut polls = MediaPolls::default();
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let one = HashSet::from([1]);
        assert_eq!(polls.due(&one, start), (vec![1], MEDIA_POLL_INTERVAL));
        assert_eq!(polls.due(&one, after(5)), (vec![], Duration::from_millis(995)));
        assert_eq!(polls.due(&one, after(1000)), (vec![1], MEDIA_POLL_INTERVAL));

        // One that begins to play is asked at once, and the other when it is due.
        let two = HashSet::from([1, 2]);
        assert_eq!(polls.due(&two, after(1400)), (vec![2], Duration::from_millis(600)));
        assert_eq!(polls.due(&two, after(2000)), (vec![1], Duration::from_millis(400)));

        // One that stopped is forgotten, so that it is asked at once when it plays again.
        assert_eq!(polls.due(&HashSet::new(), after(2100)).0, Vec::<u64>::new());
        assert_eq!(polls.due(&one, after(2200)).0, vec![1]);
    }
}
