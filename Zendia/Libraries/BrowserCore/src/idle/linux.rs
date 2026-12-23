/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Idle time and the lock on Linux; see `idle.rs`.

use super::{IdleSource, MIN_IDLE, Wake};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry::WlRegistry, wl_seat::WlSeat};
use wayland_client::{Connection as WaylandConnection, Dispatch, Proxy as _, QueueHandle, delegate_noop};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};
use x11rb::connection::Connection as _;
use x11rb::protocol::screensaver::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use zbus::MatchRule;
use zbus::blocking::{Connection, MessageIterator, Proxy, fdo::DBusProxy};

pub(super) fn source(nudge: Sender<Wake>) -> Option<Box<dyn IdleSource>> {
    let on_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|name| !name.is_empty());
    let clock = on_wayland
        .then(|| wayland(nudge.clone()))
        .flatten()
        .or_else(mutter)
        // XWayland only knows of input to X11 windows.
        .or_else(|| if on_wayland { None } else { x11() })?;
    Some(Box::new(LinuxSource {
        clock,
        lock: watch_lock(nudge),
    }))
}

enum Clock {
    /// When the user last did something, while they are idle.
    Wayland(Arc<Mutex<Option<Instant>>>),
    Mutter(Connection),
    X11(RustConnection, u32),
}

struct LinuxSource {
    clock: Clock,
    lock: Arc<LockState>,
}

impl IdleSource for LinuxSource {
    fn idle(&mut self) -> Duration {
        match &self.clock {
            Clock::Wayland(since) => since
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .map_or(Duration::ZERO, |since| since.elapsed()),
            Clock::Mutter(conn) => mutter_idle(conn).unwrap_or_default(),
            Clock::X11(conn, root) => x11_idle(conn, *root).unwrap_or_default(),
        }
    }

    fn locked(&mut self) -> bool {
        self.lock.session.load(Ordering::Relaxed) || self.lock.screen_saver.load(Ordering::Relaxed)
    }

    fn tells(&self) -> bool {
        matches!(self.clock, Clock::Wayland(_))
    }
}

// ---- Wayland: ext-idle-notify-v1 ------------------------------------------------------------------------------------

struct WaylandState {
    since: Arc<Mutex<Option<Instant>>>,
    nudge: Sender<Wake>,
}

impl Dispatch<ExtIdleNotificationV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
        let since = match event {
            ext_idle_notification_v1::Event::Idled => Instant::now().checked_sub(MIN_IDLE),
            ext_idle_notification_v1::Event::Resumed => None,
            _ => return,
        };
        *state.since.lock().unwrap_or_else(|e| e.into_inner()) = since;
        let _ = state.nudge.send(Wake::Changed);
    }
}

impl Dispatch<WlRegistry, GlobalListContents> for WaylandState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &WaylandConnection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(WaylandState: ignore WlSeat);
delegate_noop!(WaylandState: ExtIdleNotifierV1);

fn wayland(nudge: Sender<Wake>) -> Option<Clock> {
    let conn = WaylandConnection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<WaylandState>(&conn).ok()?;
    let handle = queue.handle();
    let notifier: ExtIdleNotifierV1 = globals.bind(&handle, 1..=2, ()).ok()?;
    let seat: WlSeat = globals.bind(&handle, 1..=1, ()).ok()?;
    let timeout = MIN_IDLE.as_millis() as u32;
    // Version 2 can go by the user's input alone, as Chrome does: someone who watches a video is idle.
    let _notification = if notifier.version() >= 2 {
        notifier.get_input_idle_notification(timeout, &seat, &handle, ())
    } else {
        notifier.get_idle_notification(timeout, &seat, &handle, ())
    };
    let since = Arc::new(Mutex::new(None));
    let mut state = WaylandState {
        since: Arc::clone(&since),
        nudge,
    };
    queue.roundtrip(&mut state).ok()?;
    std::thread::Builder::new()
        .name("zendia-idle-wayland".into())
        .spawn(move || while queue.blocking_dispatch(&mut state).is_ok() {})
        .ok()?;
    Some(Clock::Wayland(since))
}

// ---- GNOME ----------------------------------------------------------------------------------------------------------

fn mutter() -> Option<Clock> {
    let conn = crate::bounded::session_bus().ok()?;
    mutter_idle(&conn).map(|_| Clock::Mutter(conn))
}

fn mutter_idle(conn: &Connection) -> Option<Duration> {
    let reply = conn.call_method(
        Some("org.gnome.Mutter.IdleMonitor"),
        "/org/gnome/Mutter/IdleMonitor/Core",
        Some("org.gnome.Mutter.IdleMonitor"),
        "GetIdletime",
        &(),
    );
    reply.ok()?.body().deserialize().ok().map(Duration::from_millis)
}

// ---- X11 ------------------------------------------------------------------------------------------------------------

fn x11() -> Option<Clock> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen)?.root;
    x11_idle(&conn, root).map(|_| Clock::X11(conn, root))
}

fn x11_idle(conn: &RustConnection, root: u32) -> Option<Duration> {
    let info = conn.screensaver_query_info(root).ok()?.reply().ok()?;
    Some(Duration::from_millis(info.ms_since_user_input.into()))
}

// ---- The lock -------------------------------------------------------------------------------------------------------

const LOGIND: &str = "org.freedesktop.login1";
const LOGIND_SESSION: &str = "org.freedesktop.login1.Session";
/// The desktops' screen savers, which lock the screen: KDE and others, and GNOME.
const SCREEN_SAVERS: [(&str, &str); 2] = [
    ("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver"),
    ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver"),
];

#[derive(Default)]
struct LockState {
    session: AtomicBool,
    screen_saver: AtomicBool,
}

/// Keeps track of the lock. Each service has a thread, which sleeps until the service says something.
fn watch_lock(nudge: Sender<Wake>) -> Arc<LockState> {
    let state = Arc::new(LockState::default());
    let session = (Arc::clone(&state), nudge.clone());
    spawn("zendia-idle-lock", move || watch_logind(&session.0, &session.1));
    for (name, path) in SCREEN_SAVERS {
        let (state, nudge) = (Arc::clone(&state), nudge.clone());
        spawn("zendia-idle-saver", move || {
            watch_screen_saver(name, path, &state, &nudge)
        });
    }
    state
}

fn spawn(name: &str, body: impl FnOnce() -> Option<()> + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(body);
}

fn set(flag: &AtomicBool, value: bool, nudge: &Sender<Wake>) {
    if flag.swap(value, Ordering::Relaxed) != value {
        let _ = nudge.send(Wake::Changed);
    }
}

fn watch_logind(state: &LockState, nudge: &Sender<Wake>) -> Option<()> {
    let conn = Connection::system().ok()?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(LOGIND)
        .and_then(|b| b.interface("org.freedesktop.DBus.Properties"))
        .and_then(|b| b.member("PropertiesChanged"))
        .and_then(|b| b.arg(0, LOGIND_SESSION))
        .ok()?
        .build();
    let changes = MessageIterator::for_match_rule(rule, &conn, Some(16)).ok()?;
    let session = Proxy::new(&conn, LOGIND, "/org/freedesktop/login1/session/auto", LOGIND_SESSION).ok()?;
    // Asked each time: "auto" is the user's own session, and the signal may be about another.
    let locked = || {
        let reply = session.connection().call_method(
            Some(LOGIND),
            "/org/freedesktop/login1/session/auto",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(LOGIND_SESSION, "LockedHint"),
        );
        let value: zbus::zvariant::OwnedValue = reply.ok()?.body().deserialize().ok()?;
        bool::try_from(value).ok()
    };
    set(&state.session, locked().unwrap_or(false), nudge);
    for _ in changes.flatten() {
        set(&state.session, locked().unwrap_or(false), nudge);
    }
    Some(())
}

fn watch_screen_saver(name: &str, path: &str, state: &LockState, nudge: &Sender<Wake>) -> Option<()> {
    let conn = Connection::session().ok()?;
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .interface(name)
        .and_then(|b| b.member("ActiveChanged"))
        .ok()?
        .build();
    let changes = MessageIterator::for_match_rule(rule, &conn, Some(16)).ok()?;
    // Only a service that runs: asking would start it.
    let runs = DBusProxy::new(&conn)
        .ok()?
        .name_has_owner(name.try_into().ok()?)
        .unwrap_or(false);
    if runs {
        let reply = conn.call_method(Some(name), path, Some(name), "GetActive", &()).ok();
        if reply.and_then(|r| r.body().deserialize::<bool>().ok()) == Some(true) {
            set(&state.screen_saver, true, nudge);
        }
    }
    for change in changes.flatten() {
        if let Ok(active) = change.body().deserialize::<bool>() {
            set(&state.screen_saver, active, nudge);
        }
    }
    Some(())
}
