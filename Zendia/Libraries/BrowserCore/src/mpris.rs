/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! System now-playing integration (MPRIS on Linux, stubs behind one cross-platform trait for macOS and Windows).
//!
//! Fed from the browser core's front media session (including playback in the active tab, background tabs, or PiP)
//! and routes media-key / desktop widget buttons back into the core.

use crate::model::{MediaSession, MediaSessionId};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Playback status reported to the platform's media controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MprisPlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl MprisPlaybackStatus {
    pub fn as_mpris_str(self) -> &'static str {
        match self {
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }
}

/// Snapshot of the active media session published to the OS now-playing surface.
#[derive(Clone, Debug, PartialEq)]
pub struct MprisSnapshot {
    pub session_id: MediaSessionId,
    pub status: MprisPlaybackStatus,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// `file://...` or `https://...` artwork URL when available.
    pub artwork_url: Option<String>,
    /// Track duration in microseconds, or `None` for live streams / unknown duration.
    pub length_us: Option<i64>,
    /// Playback position in microseconds at `updated_at`.
    pub position_us: i64,
    pub rate: f64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
    pub can_control: bool,
    pub updated_at: Instant,
}

impl MprisSnapshot {
    /// Builds a platform snapshot from a core [`MediaSession`].
    pub fn from_session(session: &MediaSession) -> Self {
        let seekable = crate::media::has_seekable_duration(session);
        let length_us = seekable
            .then_some(session.duration_secs)
            .flatten()
            .map(|secs| (f64::from(secs) * 1_000_000.0).round() as i64);
        let position_us = (f64::from(session.position_secs.max(0.0)) * 1_000_000.0).round() as i64;
        Self {
            session_id: session.id,
            status: if session.is_playing {
                MprisPlaybackStatus::Playing
            } else {
                MprisPlaybackStatus::Paused
            },
            title: session.title.clone(),
            artist: session.artist.clone(),
            album: session.album.clone(),
            artwork_url: session.artwork_url.clone(),
            length_us,
            position_us,
            rate: f64::from(if session.playback_rate > 0.0 {
                session.playback_rate
            } else {
                1.0
            }),
            can_go_next: session.has_next,
            can_go_previous: session.has_previous,
            can_play: true,
            can_pause: true,
            can_seek: seekable && session.can_seek,
            can_control: true,
            updated_at: Instant::now(),
        }
    }

    /// Extrapolated playback position in microseconds at `now`.
    pub fn position_at(&self, now: Instant) -> i64 {
        let mut pos = self.position_us;
        if self.status == MprisPlaybackStatus::Playing && now >= self.updated_at {
            let elapsed_us = now.duration_since(self.updated_at).as_micros() as f64;
            pos += (elapsed_us * self.rate).round() as i64;
        }
        if let Some(len) = self.length_us {
            pos.clamp(0, len.max(0))
        } else {
            pos.max(0)
        }
    }

    /// Compares metadata and capabilities (ignoring small clock-drift in `updated_at` / extrapolated position).
    pub fn same_metadata_and_caps(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.status == other.status
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.artwork_url == other.artwork_url
            && self.length_us == other.length_us
            && (self.rate - other.rate).abs() < 0.001
            && self.can_go_next == other.can_go_next
            && self.can_go_previous == other.can_go_previous
            && self.can_play == other.can_play
            && self.can_pause == other.can_pause
            && self.can_seek == other.can_seek
            && self.can_control == other.can_control
    }

    pub fn track_object_path(&self) -> String {
        format!("/org/zendia/MediaSession/{}", self.session_id.0)
    }
}

/// Incoming media control command from desktop media keys or an MPRIS client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprisCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekOffsetUs(i64),
    SetPositionUs(i64),
    Raise,
    Quit,
}

/// Callback invoked when the OS media widget or hardware media keys trigger an action.
pub type MprisHandler = Arc<dyn Fn(MprisCommand) + Send + Sync>;

/// Cross-platform now-playing backend (MPRIS on Linux, `MPNowPlayingInfoCenter` on macOS, SMTC on Windows).
pub trait MediaPlatformBackend: Send + Sync {
    fn update(&self, state: Option<MprisSnapshot>);
}

/// No-op backend for headless tests, gallery, and platforms not yet wired.
#[derive(Default)]
pub struct NoopMediaPlatformBackend;

impl MediaPlatformBackend for NoopMediaPlatformBackend {
    fn update(&self, _state: Option<MprisSnapshot>) {}
}

/// Creates the platform's now-playing backend, forwarding incoming controls to `handler`.
pub fn platform_media_backend(handler: MprisHandler) -> Arc<dyn MediaPlatformBackend> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(LinuxMprisBackend::new(handler))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = handler;
        Arc::new(NoopMediaPlatformBackend)
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{MediaPlatformBackend, MprisCommand, MprisHandler, MprisPlaybackStatus, MprisSnapshot};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Instant;
    use zbus::interface;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";

    struct SharedState {
        snapshot: Option<MprisSnapshot>,
    }

    struct MediaPlayer2Root {
        handler: MprisHandler,
    }

    #[interface(name = "org.mpris.MediaPlayer2")]
    impl MediaPlayer2Root {
        fn raise(&self) {
            (self.handler)(MprisCommand::Raise);
        }

        fn quit(&self) {
            (self.handler)(MprisCommand::Quit);
        }

        #[zbus(property)]
        fn can_quit(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn can_raise(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn has_track_list(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn identity(&self) -> String {
            "Zendia".to_string()
        }

        #[zbus(property)]
        fn desktop_entry(&self) -> String {
            "zendia".to_string()
        }

        #[zbus(property)]
        fn supported_uri_schemes(&self) -> Vec<String> {
            Vec::new()
        }

        #[zbus(property)]
        fn supported_mime_types(&self) -> Vec<String> {
            Vec::new()
        }
    }

    struct MediaPlayer2Player {
        shared: Arc<Mutex<SharedState>>,
        handler: MprisHandler,
    }

    impl MediaPlayer2Player {
        fn snapshot(&self) -> Option<MprisSnapshot> {
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone()
        }
    }

    #[interface(name = "org.mpris.MediaPlayer2.Player")]
    impl MediaPlayer2Player {
        fn next(&self) {
            (self.handler)(MprisCommand::Next);
        }

        fn previous(&self) {
            (self.handler)(MprisCommand::Previous);
        }

        fn pause(&self) {
            (self.handler)(MprisCommand::Pause);
        }

        fn play_pause(&self) {
            (self.handler)(MprisCommand::PlayPause);
        }

        fn stop(&self) {
            (self.handler)(MprisCommand::Stop);
        }

        fn play(&self) {
            (self.handler)(MprisCommand::Play);
        }

        fn seek(&self, offset: i64) {
            (self.handler)(MprisCommand::SeekOffsetUs(offset));
        }

        fn set_position(&self, _track_id: OwnedObjectPath, position: i64) {
            (self.handler)(MprisCommand::SetPositionUs(position.max(0)));
        }

        fn open_uri(&self, _uri: String) {}

        #[zbus(signal)]
        async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

        #[zbus(property)]
        fn playback_status(&self) -> String {
            self.snapshot()
                .map(|s| s.status)
                .unwrap_or(MprisPlaybackStatus::Stopped)
                .as_mpris_str()
                .to_string()
        }

        #[zbus(property)]
        fn loop_status(&self) -> String {
            "None".to_string()
        }

        #[zbus(property)]
        fn rate(&self) -> f64 {
            self.snapshot().map(|s| s.rate).unwrap_or(1.0)
        }

        #[zbus(property)]
        fn shuffle(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, OwnedValue> {
            let mut map: HashMap<String, OwnedValue> = HashMap::new();
            let Some(snap) = self.snapshot() else {
                if let Ok(path) = ObjectPath::try_from("/org/mpris/MediaPlayer2/TrackList/NoTrack")
                    && let Ok(val) = OwnedValue::try_from(Value::from(path))
                {
                    map.insert("mpris:trackid".to_string(), val);
                }
                return map;
            };
            let track_path = snap.track_object_path();
            if let Ok(path) = ObjectPath::try_from(track_path.as_str())
                && let Ok(val) = OwnedValue::try_from(Value::from(path))
            {
                map.insert("mpris:trackid".to_string(), val);
            }
            if !snap.title.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(snap.title.as_str()))
            {
                map.insert("xesam:title".to_string(), val);
            }
            if !snap.artist.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(vec![snap.artist.clone()]))
            {
                map.insert("xesam:artist".to_string(), val);
            }
            if !snap.album.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(snap.album.as_str()))
            {
                map.insert("xesam:album".to_string(), val);
            }
            if let Some(length_us) = snap.length_us
                && let Ok(val) = OwnedValue::try_from(Value::from(length_us))
            {
                map.insert("mpris:length".to_string(), val);
            }
            if let Some(art) = &snap.artwork_url
                && !art.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(art.as_str()))
            {
                map.insert("mpris:artUrl".to_string(), val);
            }
            map
        }

        #[zbus(property)]
        fn volume(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn position(&self) -> i64 {
            self.snapshot().map(|s| s.position_at(Instant::now())).unwrap_or(0)
        }

        #[zbus(property)]
        fn minimum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn maximum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn can_go_next(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_go_next)
        }

        #[zbus(property)]
        fn can_go_previous(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_go_previous)
        }

        #[zbus(property)]
        fn can_play(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_play)
        }

        #[zbus(property)]
        fn can_pause(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_pause)
        }

        #[zbus(property)]
        fn can_seek(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_seek)
        }

        #[zbus(property)]
        fn can_control(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_control)
        }
    }

    /// Linux MPRIS2 D-Bus backend owning `org.mpris.MediaPlayer2.zendia.instance<pid>` on the session bus.
    pub struct LinuxMprisBackend {
        tx: Mutex<Option<mpsc::Sender<Option<MprisSnapshot>>>>,
    }

    impl LinuxMprisBackend {
        pub fn new(handler: MprisHandler) -> Self {
            let (tx, rx) = mpsc::channel::<Option<MprisSnapshot>>();
            let _ = std::thread::Builder::new()
                .name("zendia-mpris".into())
                .spawn(move || run_server(handler, rx));
            Self {
                tx: Mutex::new(Some(tx)),
            }
        }
    }

    impl MediaPlatformBackend for LinuxMprisBackend {
        fn update(&self, state: Option<MprisSnapshot>) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(state);
            }
        }
    }

    fn run_server(handler: MprisHandler, rx: mpsc::Receiver<Option<MprisSnapshot>>) {
        let shared = Arc::new(Mutex::new(SharedState { snapshot: None }));
        let bus_name = format!("org.mpris.MediaPlayer2.zendia.instance{}", std::process::id());
        let root = MediaPlayer2Root {
            handler: Arc::clone(&handler),
        };
        let player = MediaPlayer2Player {
            shared: Arc::clone(&shared),
            handler,
        };
        let Ok(builder) = zbus::blocking::connection::Builder::session() else {
            return;
        };
        let Ok(builder) = builder.name(bus_name.as_str()) else {
            return;
        };
        let Ok(builder) = builder.serve_at(MPRIS_PATH, root) else {
            return;
        };
        let Ok(builder) = builder.serve_at(MPRIS_PATH, player) else {
            return;
        };
        let Ok(conn) = builder.build() else {
            return;
        };

        let mut last: Option<MprisSnapshot> = None;
        while let Ok(next) = rx.recv() {
            let seek_jumped = match (&last, &next) {
                (Some(prev), Some(curr)) if prev.session_id == curr.session_id => {
                    let expected = prev.position_at(curr.updated_at);
                    (curr.position_us - expected).abs() > 1_500_000
                }
                _ => false,
            };
            let meta_changed = match (&last, &next) {
                (None, None) => false,
                (Some(a), Some(b)) => !a.same_metadata_and_caps(b),
                _ => true,
            };
            {
                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.snapshot = next.clone();
            }
            if let Ok(iface_ref) = conn.object_server().interface::<_, MediaPlayer2Player>(MPRIS_PATH) {
                let emitter = iface_ref.signal_emitter();
                if meta_changed {
                    let iface = iface_ref.get();
                    zbus::block_on(async {
                        let _ = iface.playback_status_changed(emitter).await;
                        let _ = iface.metadata_changed(emitter).await;
                        let _ = iface.rate_changed(emitter).await;
                        let _ = iface.can_go_next_changed(emitter).await;
                        let _ = iface.can_go_previous_changed(emitter).await;
                        let _ = iface.can_play_changed(emitter).await;
                        let _ = iface.can_pause_changed(emitter).await;
                        let _ = iface.can_seek_changed(emitter).await;
                        let _ = iface.can_control_changed(emitter).await;
                    });
                }
                if seek_jumped && let Some(curr) = &next {
                    let _ = zbus::block_on(MediaPlayer2Player::seeked(emitter, curr.position_us));
                }
            }
            last = next;
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::LinuxMprisBackend;

/// Deduplicating coordinator feeding the active platform backend from the core's front media session.
pub struct MprisCoordinator {
    backend: Mutex<Arc<dyn MediaPlatformBackend>>,
    last: Mutex<Option<MprisSnapshot>>,
}

impl Default for MprisCoordinator {
    fn default() -> Self {
        Self::new(Arc::new(NoopMediaPlatformBackend))
    }
}

impl MprisCoordinator {
    pub fn new(backend: Arc<dyn MediaPlatformBackend>) -> Self {
        Self {
            backend: Mutex::new(backend),
            last: Mutex::new(None),
        }
    }

    pub fn attach_backend(&self, backend: Arc<dyn MediaPlatformBackend>) {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&backend);
        let current = self.last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        backend.update(current);
    }

    pub fn publish(&self, snapshot: Option<MprisSnapshot>) {
        let should_push = {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            let changed = match (&*last, &snapshot) {
                (None, None) => false,
                (Some(prev), Some(curr)) => {
                    !prev.same_metadata_and_caps(curr)
                        || (curr.position_us - prev.position_at(curr.updated_at)).abs() > 1_000_000
                }
                _ => true,
            };
            if changed {
                *last = snapshot.clone();
            }
            changed
        };
        if should_push {
            let backend = Arc::clone(&self.backend.lock().unwrap_or_else(|e| e.into_inner()));
            backend.update(snapshot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::sample_session;
    use crate::model::TabId;
    use std::time::Duration;

    #[test]
    fn snapshot_extrapolates_position_while_playing_only() {
        let mut session = sample_session(MediaSessionId(1), TabId(2));
        session.position_secs = 10.0;
        session.duration_secs = Some(20.0);
        session.playback_rate = 1.0;
        session.is_playing = true;
        let snap = MprisSnapshot::from_session(&session);
        assert_eq!(snap.length_us, Some(20_000_000));
        assert_eq!(snap.position_at(snap.updated_at + Duration::from_secs(3)), 13_000_000);
        assert_eq!(snap.position_at(snap.updated_at + Duration::from_secs(30)), 20_000_000);

        session.is_playing = false;
        let paused = MprisSnapshot::from_session(&session);
        assert_eq!(
            paused.position_at(paused.updated_at + Duration::from_secs(5)),
            10_000_000
        );
    }

    #[test]
    fn live_stream_snapshot_hides_length_and_disables_seek() {
        let mut session = sample_session(MediaSessionId(2), TabId(3));
        session.duration_secs = Some(crate::media::LIVESTREAM_DURATION_THRESHOLD_SECS);
        let snap = MprisSnapshot::from_session(&session);
        assert_eq!(snap.length_us, None);
        assert!(!snap.can_seek);
    }
}
