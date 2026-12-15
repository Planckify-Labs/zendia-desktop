/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Screen wake lock coordination behind one cross-platform backend trait.
//!
//! Keeps the display awake whenever any view holds an engine wake lock (`view_screen_wake_lock_state_changed`) or
//! plays a visible/fullscreen video (including an open Picture-in-Picture window). On Linux this talks to the XDG
//! desktop portal (`org.freedesktop.portal.Inhibit`, flag `8` = Idle) over the session bus; macOS and Windows plug
//! into the same [`ScreenWakeLockBackend`] trait.

use crate::model::TabId;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// XDG Desktop Portal `Inhibit` flag: inhibit the session being marked as idle (screensaver / display sleep).
pub const XDG_INHIBIT_FLAG_IDLE: u32 = 8;

/// Platform-specific display sleep inhibitor.
pub trait ScreenWakeLockBackend: Send + Sync {
    /// Inhibits display sleep for `reason`. Called only when transitioning from inactive to active.
    fn acquire(&self, reason: &str);
    /// Releases the active display sleep inhibition. Called only when transitioning from active to inactive.
    fn release(&self);
}

/// No-op wake lock backend used in headless tests, the gallery, and platforms not wired yet (macOS / Windows).
#[derive(Default)]
pub struct NoopWakeLockBackend;

impl ScreenWakeLockBackend for NoopWakeLockBackend {
    fn acquire(&self, _reason: &str) {}
    fn release(&self) {}
}

/// Returns the default platform wake lock backend for the live browser window.
pub fn platform_wake_lock_backend() -> Arc<dyn ScreenWakeLockBackend> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(LinuxPortalWakeLockBackend::new())
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows_wake::WindowsWakeLockBackend::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        Arc::new(NoopWakeLockBackend)
    }
}

#[cfg(target_os = "windows")]
mod windows_wake {
    use super::ScreenWakeLockBackend;
    use std::sync::{Mutex, mpsc};
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    enum Req {
        Acquire,
        Release,
    }

    /// Windows wake lock backend using `SetThreadExecutionState` on a dedicated thread
    /// (execution state flags are thread-local in Win32).
    pub struct WindowsWakeLockBackend {
        tx: Mutex<Option<mpsc::Sender<Req>>>,
    }

    impl WindowsWakeLockBackend {
        pub fn new() -> Self {
            let (tx, rx) = mpsc::channel::<Req>();
            let _ = std::thread::Builder::new()
                .name("zendia-win-wake-lock".into())
                .spawn(move || {
                    while let Ok(req) = rx.recv() {
                        let flags = match req {
                            Req::Acquire => ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED,
                            Req::Release => ES_CONTINUOUS,
                        };
                        // SAFETY: `SetThreadExecutionState` is a pure Win32 power-state hint for this thread.
                        unsafe {
                            SetThreadExecutionState(flags);
                        }
                    }
                    unsafe {
                        SetThreadExecutionState(ES_CONTINUOUS);
                    }
                });
            Self {
                tx: Mutex::new(Some(tx)),
            }
        }
    }

    impl Drop for WindowsWakeLockBackend {
        fn drop(&mut self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(Req::Release);
            }
        }
    }

    impl ScreenWakeLockBackend for WindowsWakeLockBackend {
        fn acquire(&self, _reason: &str) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(Req::Acquire);
            }
        }

        fn release(&self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(Req::Release);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{ScreenWakeLockBackend, XDG_INHIBIT_FLAG_IDLE};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, mpsc};

    enum Request {
        Acquire(String),
        Release,
    }

    /// Linux wake lock backend speaking `org.freedesktop.portal.Inhibit` on the session D-Bus.
    ///
    /// Runs on a dedicated worker thread so D-Bus I/O never stalls the UI or Hub thread, and always respects
    /// `DBUS_SESSION_BUS_ADDRESS` (including private test buses).
    pub struct LinuxPortalWakeLockBackend {
        tx: Mutex<Option<mpsc::Sender<Request>>>,
    }

    impl Default for LinuxPortalWakeLockBackend {
        fn default() -> Self {
            Self::new()
        }
    }

    impl LinuxPortalWakeLockBackend {
        pub fn new() -> Self {
            let (tx, rx) = mpsc::channel::<Request>();
            let _ = std::thread::Builder::new()
                .name("zendia-wake-lock".into())
                .spawn(move || run_worker(rx));
            Self {
                tx: Mutex::new(Some(tx)),
            }
        }
    }

    impl Drop for LinuxPortalWakeLockBackend {
        fn drop(&mut self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(Request::Release);
            }
        }
    }

    impl ScreenWakeLockBackend for LinuxPortalWakeLockBackend {
        fn acquire(&self, reason: &str) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(Request::Acquire(reason.to_string()));
            }
        }

        fn release(&self) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(Request::Release);
            }
        }
    }

    fn run_worker(rx: mpsc::Receiver<Request>) {
        use zbus::zvariant::{OwnedObjectPath, Value};

        let Ok(conn) = zbus::blocking::Connection::session() else {
            return;
        };
        let counter = AtomicU64::new(1);
        let mut active_handle: Option<OwnedObjectPath> = None;

        while let Ok(req) = rx.recv() {
            match req {
                Request::Acquire(reason) => {
                    if active_handle.is_some() {
                        continue;
                    }
                    let token = format!("zendia_wakelock_{}", counter.fetch_add(1, Ordering::Relaxed));
                    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
                    options.insert("handle_token", Value::from(token.as_str()));
                    options.insert("reason", Value::from(reason.as_str()));
                    match conn.call_method(
                        Some("org.freedesktop.portal.Desktop"),
                        "/org/freedesktop/portal/desktop",
                        Some("org.freedesktop.portal.Inhibit"),
                        "Inhibit",
                        &("", XDG_INHIBIT_FLAG_IDLE, options),
                    ) {
                        Ok(reply) => {
                            if let Ok(path) = reply.body().deserialize::<OwnedObjectPath>() {
                                active_handle = Some(path);
                            }
                        }
                        Err(err) => {
                            eprintln!("zendia: XDG Inhibit portal acquire failed: {err}");
                        }
                    }
                }
                Request::Release => {
                    if let Some(handle) = active_handle.take() {
                        let _ = conn.call_method(
                            Some("org.freedesktop.portal.Desktop"),
                            handle.as_str(),
                            Some("org.freedesktop.portal.Request"),
                            "Close",
                            &(),
                        );
                    }
                }
            }
        }

        if let Some(handle) = active_handle.take() {
            let _ = conn.call_method(
                Some("org.freedesktop.portal.Desktop"),
                handle.as_str(),
                Some("org.freedesktop.portal.Request"),
                "Close",
                &(),
            );
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::LinuxPortalWakeLockBackend;

#[derive(Default)]
struct WakeLockState {
    engine_views: HashSet<u64>,
    playing_video_tabs: HashSet<TabId>,
    pip_playing: bool,
    held: bool,
}

/// Coordinates engine wake lock signals and visible playing video state into a single deduplicated inhibitor call.
pub struct WakeLockCoordinator {
    state: Mutex<WakeLockState>,
    backend: Mutex<Arc<dyn ScreenWakeLockBackend>>,
}

impl Default for WakeLockCoordinator {
    fn default() -> Self {
        Self::new(Arc::new(NoopWakeLockBackend))
    }
}

impl WakeLockCoordinator {
    pub fn new(backend: Arc<dyn ScreenWakeLockBackend>) -> Self {
        Self {
            state: Mutex::new(WakeLockState::default()),
            backend: Mutex::new(backend),
        }
    }

    /// Replaces the platform backend, re-applying the active inhibition if currently held.
    pub fn attach_backend(&self, backend: Arc<dyn ScreenWakeLockBackend>) {
        let held = self.state.lock().unwrap_or_else(|e| e.into_inner()).held;
        let old = {
            let mut slot = self.backend.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::replace(&mut *slot, Arc::clone(&backend))
        };
        if held {
            old.release();
            backend.acquire("Video playback");
        }
    }

    /// Records `view_screen_wake_lock_state_changed` from the engine. Returns `Some(active)` when aggregate state changes.
    pub fn set_engine_view_lock(&self, view_id: u64, acquired: bool) -> Option<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if acquired {
            state.engine_views.insert(view_id);
        } else {
            state.engine_views.remove(&view_id);
        }
        self.reconcile(&mut state)
    }

    /// Records whether `tab_id` currently has a visible or fullscreen playing video. Returns `Some(active)` on transition.
    pub fn set_tab_playing_visible_video(&self, tab_id: TabId, playing_visible: bool) -> Option<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if playing_visible {
            state.playing_video_tabs.insert(tab_id);
        } else {
            state.playing_video_tabs.remove(&tab_id);
        }
        self.reconcile(&mut state)
    }

    /// Records whether an open Picture-in-Picture window is actively playing video. Returns `Some(active)` on transition.
    pub fn set_pip_playing(&self, playing: bool) -> Option<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.pip_playing = playing;
        self.reconcile(&mut state)
    }

    /// Clears wake lock sources belonging to a closed or unloaded tab/view. Returns `Some(active)` on transition.
    pub fn remove_tab_and_view(&self, tab_id: TabId, view_id: Option<u64>) -> Option<bool> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.playing_video_tabs.remove(&tab_id);
        if let Some(vid) = view_id {
            state.engine_views.remove(&vid);
        }
        self.reconcile(&mut state)
    }

    pub fn is_active(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).held
    }

    fn reconcile(&self, state: &mut WakeLockState) -> Option<bool> {
        let desired = !state.engine_views.is_empty() || !state.playing_video_tabs.is_empty() || state.pip_playing;
        if desired == state.held {
            return None;
        }
        state.held = desired;
        let backend = Arc::clone(&self.backend.lock().unwrap_or_else(|e| e.into_inner()));
        if desired {
            backend.acquire("Video playback");
        } else {
            backend.release();
        }
        Some(desired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Default)]
    struct CountingBackend {
        acquires: AtomicUsize,
        releases: AtomicUsize,
    }

    impl ScreenWakeLockBackend for CountingBackend {
        fn acquire(&self, _reason: &str) {
            self.acquires.fetch_add(1, Ordering::SeqCst);
        }
        fn release(&self) {
            self.releases.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn wake_lock_deduplicates_across_engine_video_and_pip() {
        let backend = Arc::new(CountingBackend::default());
        let coord = WakeLockCoordinator::new(Arc::clone(&backend) as Arc<dyn ScreenWakeLockBackend>);

        assert!(!coord.is_active());
        // First source acquires once.
        assert_eq!(coord.set_engine_view_lock(10, true), Some(true));
        assert_eq!(backend.acquires.load(Ordering::SeqCst), 1);

        // Second & third sources do not re-acquire.
        assert_eq!(coord.set_tab_playing_visible_video(TabId(1), true), None);
        assert_eq!(coord.set_pip_playing(true), None);
        assert_eq!(backend.acquires.load(Ordering::SeqCst), 1);
        assert_eq!(backend.releases.load(Ordering::SeqCst), 0);

        // Removing engine & video locks still keeps wake lock active while PiP plays.
        assert_eq!(coord.remove_tab_and_view(TabId(1), Some(10)), None);
        assert!(coord.is_active());
        assert_eq!(backend.releases.load(Ordering::SeqCst), 0);

        // Stopping PiP releases once.
        assert_eq!(coord.set_pip_playing(false), Some(false));
        assert!(!coord.is_active());
        assert_eq!(backend.releases.load(Ordering::SeqCst), 1);
    }
}
