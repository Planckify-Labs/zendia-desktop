/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Geolocation backend interface and platform providers: GeoClue2 over D-Bus on Linux, stubs for macOS (Core
//! Location) and Windows (Windows Location), plus an injectable provider for tests.
//!
//! Request/watch multiplexing follows upstream `UI/Qt/GeolocationProviderQt.cpp`: one-shot `request_position` calls
//! complete on the next fix or error, while `start_watching` subscribers stay active until stopped or denied.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

/// Geographic coordinates matching `Core::GeolocationCoordinates`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeolocationCoordinates {
    pub latitude: f64,
    pub longitude: f64,
    pub accuracy: f64,
    pub altitude: Option<f64>,
    pub altitude_accuracy: Option<f64>,
    pub heading: Option<f64>,
    pub speed: Option<f64>,
}

/// Error kind matching `Core::GeolocationError::Type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeolocationErrorKind {
    PermissionDenied,
    PositionUnavailable,
    Timeout,
}

/// Geolocation failure matching `Core::GeolocationError`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeolocationError {
    pub kind: GeolocationErrorKind,
    pub message: String,
}

/// OS-level geolocation authorization state matching `Core::GeolocationAuthorization`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeolocationAuthorization {
    NotDetermined,
    Authorized,
    Denied,
    Unknown,
}

/// Asynchronous response emitted by a [`GeolocationBackend`].
#[derive(Clone, Debug, PartialEq)]
pub enum GeolocationResponse {
    Position {
        id: u64,
        coordinates: GeolocationCoordinates,
    },
    Error {
        id: u64,
        error: GeolocationError,
    },
    AuthorizationChanged(GeolocationAuthorization),
}

pub type GeolocationCallback = Arc<dyn Fn(GeolocationResponse) + Send + Sync>;

/// Cross-platform OS geolocation interface answering the Hub's `geolocation_*` requests.
pub trait GeolocationBackend: Send + Sync {
    /// Whether this platform has a usable location source (reported to the Hub as `UIInfo::has_location_source`).
    fn is_available(&self) -> bool;

    /// Current OS-level authorization state.
    fn authorization(&self) -> GeolocationAuthorization;

    /// Installs the response callback and readies the provider (`geolocation_start`).
    fn start(&self, callback: GeolocationCallback);

    /// Requests a single position fix for `id` (`geolocation_request_position`).
    fn request_position(&self, id: u64);

    /// Cancels an in-flight one-shot request (`geolocation_cancel_position_request`).
    fn cancel_position_request(&self, id: u64);

    /// Starts continuous position updates for `id` (`geolocation_start_watching`).
    fn start_watching(&self, id: u64);

    /// Stops continuous position updates for `id` (`geolocation_stop_watching`).
    fn stop_watching(&self, id: u64);
}

/// Pure request/watch multiplexer matching `GeolocationProviderQt.cpp`.
#[derive(Clone, Debug, Default)]
pub struct GeolocationTracker {
    pending_requests: BTreeSet<u64>,
    watchers: BTreeSet<u64>,
    last_position: Option<GeolocationCoordinates>,
}

impl GeolocationTracker {
    /// Registers a one-shot request. Returns `(should_start_client, cached_position_if_active)`.
    pub fn add_request(&mut self, id: u64) -> (bool, Option<GeolocationCoordinates>) {
        let was_idle = self.is_idle();
        if !was_idle && let Some(coords) = self.last_position {
            return (false, Some(coords));
        }
        self.pending_requests.insert(id);
        (was_idle, None)
    }

    /// Cancels a pending one-shot request. Returns `true` if the tracker is now idle and the client should stop.
    pub fn cancel_request(&mut self, id: u64) -> bool {
        let removed = self.pending_requests.remove(&id);
        let idle = removed && self.is_idle();
        if idle {
            self.last_position = None;
        }
        idle
    }

    /// Registers a continuous watcher. Returns `(should_start_client, cached_position_if_active)`.
    pub fn add_watch(&mut self, id: u64) -> (bool, Option<GeolocationCoordinates>) {
        let was_idle = self.is_idle();
        self.watchers.insert(id);
        let immediate = (!was_idle).then_some(self.last_position).flatten();
        (was_idle, immediate)
    }

    /// Removes a watcher. Returns `true` if the tracker is now idle and the client should stop.
    pub fn remove_watch(&mut self, id: u64) -> bool {
        let removed = self.watchers.remove(&id);
        let idle = removed && self.is_idle();
        if idle {
            self.last_position = None;
        }
        idle
    }

    /// Consumes a position update, returning `(target_ids, should_stop_client)`.
    pub fn on_position(&mut self, coords: GeolocationCoordinates) -> (Vec<u64>, bool) {
        self.last_position = Some(coords);
        let mut targets: Vec<u64> = std::mem::take(&mut self.pending_requests).into_iter().collect();
        targets.extend(self.watchers.iter().copied());
        let idle = self.is_idle();
        if idle {
            self.last_position = None;
        }
        (targets, idle)
    }

    /// Consumes an error, returning `(target_ids, should_stop_client)`.
    ///
    /// Matches `GeolocationProviderQt::did_error`: `PermissionDenied` terminates all active watchers too.
    pub fn on_error(&mut self, kind: GeolocationErrorKind) -> (Vec<u64>, bool) {
        let mut targets: Vec<u64> = std::mem::take(&mut self.pending_requests).into_iter().collect();
        if kind == GeolocationErrorKind::PermissionDenied {
            targets.extend(std::mem::take(&mut self.watchers));
        } else {
            targets.extend(self.watchers.iter().copied());
        }
        let idle = self.is_idle();
        if idle {
            self.last_position = None;
        }
        (targets, idle)
    }

    pub fn is_idle(&self) -> bool {
        self.pending_requests.is_empty() && self.watchers.is_empty()
    }
}

/// Converts GeoClue2's raw `org.freedesktop.GeoClue2.Location` properties into [`GeolocationCoordinates`].
///
/// GeoClue2 encodes unknown altitude as `-f64::MAX` and unknown speed/heading as `-1.0`.
pub fn coordinates_from_geoclue(
    latitude: f64,
    longitude: f64,
    accuracy: f64,
    altitude: f64,
    speed: f64,
    heading: f64,
) -> Option<GeolocationCoordinates> {
    if !latitude.is_finite() || !longitude.is_finite() || !(-90.0..=90.0).contains(&latitude) {
        return None;
    }
    if !(-180.0..=180.0).contains(&longitude) {
        return None;
    }
    Some(GeolocationCoordinates {
        latitude,
        longitude,
        accuracy: if accuracy.is_finite() && accuracy >= 0.0 {
            accuracy
        } else {
            0.0
        },
        altitude: (altitude.is_finite() && altitude > -1.0e300).then_some(altitude),
        altitude_accuracy: None,
        heading: (heading.is_finite() && heading >= 0.0).then_some(heading),
        speed: (speed.is_finite() && speed >= 0.0).then_some(speed),
    })
}

/// Injectable geolocation provider for deterministic tests and headless harnesses.
pub struct MockGeolocationBackend {
    result: Mutex<Result<GeolocationCoordinates, GeolocationError>>,
    callback: Mutex<Option<GeolocationCallback>>,
    tracker: Mutex<GeolocationTracker>,
}

impl MockGeolocationBackend {
    pub fn with_coordinates(coords: GeolocationCoordinates) -> Self {
        Self {
            result: Mutex::new(Ok(coords)),
            callback: Mutex::new(None),
            tracker: Mutex::new(GeolocationTracker::default()),
        }
    }

    pub fn set_coordinates(&self, coords: GeolocationCoordinates) {
        *self.result.lock().unwrap_or_else(|e| e.into_inner()) = Ok(coords);
        let targets = {
            let mut tracker = self.tracker.lock().unwrap_or_else(|e| e.into_inner());
            tracker.on_position(coords).0
        };
        if let Some(cb) = self.callback.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            for id in targets {
                cb(GeolocationResponse::Position {
                    id,
                    coordinates: coords,
                });
            }
        }
    }
}

impl GeolocationBackend for MockGeolocationBackend {
    fn is_available(&self) -> bool {
        true
    }

    fn authorization(&self) -> GeolocationAuthorization {
        GeolocationAuthorization::Authorized
    }

    fn start(&self, callback: GeolocationCallback) {
        *self.callback.lock().unwrap_or_else(|e| e.into_inner()) = Some(callback);
    }

    fn request_position(&self, id: u64) {
        let res = self.result.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(cb) = self.callback.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            match res {
                Ok(coordinates) => cb(GeolocationResponse::Position { id, coordinates }),
                Err(error) => cb(GeolocationResponse::Error { id, error }),
            }
        }
    }

    fn cancel_position_request(&self, id: u64) {
        self.tracker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .cancel_request(id);
    }

    fn start_watching(&self, id: u64) {
        let _ = self.tracker.lock().unwrap_or_else(|e| e.into_inner()).add_watch(id);
        self.request_position(id);
    }

    fn stop_watching(&self, id: u64) {
        self.tracker.lock().unwrap_or_else(|e| e.into_inner()).remove_watch(id);
    }
}

/// Parses `ZENDIA_GEOCLUE_MOCK="lat,lon[,acc]"` when explicitly requested for isolated testing.
fn mock_from_env() -> Option<Arc<dyn GeolocationBackend>> {
    let raw = std::env::var("ZENDIA_GEOCLUE_MOCK").ok()?;
    let parts: Vec<&str> = raw.split(',').map(str::trim).collect();
    let lat: f64 = parts.first()?.parse().ok()?;
    let lon: f64 = parts.get(1)?.parse().ok()?;
    let acc: f64 = parts.get(2).and_then(|s| s.parse().ok()).unwrap_or(15.0);
    let coords = coordinates_from_geoclue(lat, lon, acc, f64::MIN, -1.0, -1.0)?;
    Some(Arc::new(MockGeolocationBackend::with_coordinates(coords)))
}

/// Creates the platform's default [`GeolocationBackend`].
pub fn create_platform_geolocation_backend() -> Arc<dyn GeolocationBackend> {
    if let Some(mock) = mock_from_env() {
        return mock;
    }
    #[cfg(target_os = "linux")]
    {
        Arc::new(linux::GeoClue2Backend::new())
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::CoreLocationBackend)
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsLocationBackend)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        Arc::new(UnavailableGeolocationBackend)
    }
}

/// Checks quickly whether a platform geolocation source is available (used when building `Hub::UIInfo`).
pub fn is_platform_geolocation_available() -> bool {
    if mock_from_env().is_some() {
        return true;
    }
    #[cfg(target_os = "linux")]
    {
        linux::GeoClue2Backend::probe_available()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Fallback provider when a platform has no geolocation service.
#[allow(dead_code)]
pub struct UnavailableGeolocationBackend;

impl GeolocationBackend for UnavailableGeolocationBackend {
    fn is_available(&self) -> bool {
        false
    }

    fn authorization(&self) -> GeolocationAuthorization {
        GeolocationAuthorization::Unknown
    }

    fn start(&self, _callback: GeolocationCallback) {}

    fn request_position(&self, _id: u64) {}

    fn cancel_position_request(&self, _id: u64) {}

    fn start_watching(&self, _id: u64) {}

    fn stop_watching(&self, _id: u64) {}
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    /// Stub for macOS Core Location (`CLLocationManager`).
    pub struct CoreLocationBackend;

    impl GeolocationBackend for CoreLocationBackend {
        fn is_available(&self) -> bool {
            false
        }

        fn authorization(&self) -> GeolocationAuthorization {
            GeolocationAuthorization::Unknown
        }

        fn start(&self, _callback: GeolocationCallback) {}
        fn request_position(&self, _id: u64) {}
        fn cancel_position_request(&self, _id: u64) {}
        fn start_watching(&self, _id: u64) {}
        fn stop_watching(&self, _id: u64) {}
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;

    /// Stub for Windows Location API (`Windows.Devices.Geolocation.Geolocator`).
    pub struct WindowsLocationBackend;

    impl GeolocationBackend for WindowsLocationBackend {
        fn is_available(&self) -> bool {
            false
        }

        fn authorization(&self) -> GeolocationAuthorization {
            GeolocationAuthorization::Unknown
        }

        fn start(&self, _callback: GeolocationCallback) {}
        fn request_position(&self, _id: u64) {}
        fn cancel_position_request(&self, _id: u64) {}
        fn start_watching(&self, _id: u64) {}
        fn stop_watching(&self, _id: u64) {}
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::sync::mpsc;
    use zbus::MatchRule;
    use zbus::blocking::{Connection, MessageIterator, Proxy};
    use zbus::zvariant::OwnedObjectPath;

    const BUS_NAME: &str = "org.freedesktop.GeoClue2";
    const MANAGER_PATH: &str = "/org/freedesktop/GeoClue2/Manager";
    const MANAGER_IFACE: &str = "org.freedesktop.GeoClue2.Manager";
    const CLIENT_IFACE: &str = "org.freedesktop.GeoClue2.Client";
    const LOCATION_IFACE: &str = "org.freedesktop.GeoClue2.Location";
    const ACCURACY_EXACT: u32 = 8;

    /// Connects to the GeoClue2 bus: honors `ZENDIA_GEOCLUE_BUS` (`"session"` or an explicit D-Bus address) for
    /// isolated test runs, and otherwise connects to the system bus (which itself respects `DBUS_SYSTEM_BUS_ADDRESS`).
    fn connect_geoclue_bus() -> Result<Connection, String> {
        if let Ok(target) = std::env::var("ZENDIA_GEOCLUE_BUS") {
            let trimmed = target.trim();
            if trimmed.eq_ignore_ascii_case("session") {
                return Connection::session().map_err(|e| e.to_string());
            }
            if !trimmed.is_empty() {
                return zbus::blocking::connection::Builder::address(trimmed)
                    .and_then(|b| b.build())
                    .map_err(|e| e.to_string());
            }
        }
        Connection::system().map_err(|e| e.to_string())
    }

    enum WorkerCmd {
        RequestPosition(u64),
        CancelRequest(u64),
        StartWatch(u64),
        StopWatch(u64),
    }

    struct SharedState {
        tracker: GeolocationTracker,
        callback: Option<GeolocationCallback>,
        authorization: GeolocationAuthorization,
        active_client: Option<OwnedObjectPath>,
    }

    /// Linux GeoClue2 D-Bus geolocation provider.
    pub struct GeoClue2Backend {
        shared: Arc<Mutex<SharedState>>,
        tx: Mutex<Option<mpsc::Sender<WorkerCmd>>>,
    }

    impl GeoClue2Backend {
        pub fn new() -> Self {
            let authorization = if Self::probe_available() {
                GeolocationAuthorization::Authorized
            } else {
                GeolocationAuthorization::Unknown
            };
            Self {
                shared: Arc::new(Mutex::new(SharedState {
                    tracker: GeolocationTracker::default(),
                    callback: None,
                    authorization,
                    active_client: None,
                })),
                tx: Mutex::new(None),
            }
        }

        pub fn probe_available() -> bool {
            let Ok(conn) = connect_geoclue_bus() else {
                return false;
            };
            let Ok(dbus) = Proxy::new(
                &conn,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
            ) else {
                return false;
            };
            if dbus.call::<_, _, bool>("NameHasOwner", &(BUS_NAME,)).unwrap_or(false) {
                return true;
            }
            dbus.call::<_, _, Vec<String>>("ListActivatableNames", &())
                .map(|names| names.iter().any(|n| n == BUS_NAME))
                .unwrap_or(false)
        }

        fn send_cmd(&self, cmd: WorkerCmd) {
            let mut tx_guard = self.tx.lock().unwrap_or_else(|e| e.into_inner());
            if tx_guard.is_none() {
                let (tx, rx) = mpsc::channel::<WorkerCmd>();
                let shared = Arc::clone(&self.shared);
                let _ = std::thread::Builder::new()
                    .name("zendia-geoclue2".into())
                    .spawn(move || run_worker(rx, shared));
                *tx_guard = Some(tx);
            }
            if let Some(tx) = tx_guard.as_ref() {
                let _ = tx.send(cmd);
            }
        }
    }

    impl GeolocationBackend for GeoClue2Backend {
        fn is_available(&self) -> bool {
            Self::probe_available()
        }

        fn authorization(&self) -> GeolocationAuthorization {
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).authorization
        }

        fn start(&self, callback: GeolocationCallback) {
            let auth = {
                let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
                shared.callback = Some(Arc::clone(&callback));
                shared.authorization
            };
            callback(GeolocationResponse::AuthorizationChanged(auth));
        }

        fn request_position(&self, id: u64) {
            self.send_cmd(WorkerCmd::RequestPosition(id));
        }

        fn cancel_position_request(&self, id: u64) {
            self.send_cmd(WorkerCmd::CancelRequest(id));
        }

        fn start_watching(&self, id: u64) {
            self.send_cmd(WorkerCmd::StartWatch(id));
        }

        fn stop_watching(&self, id: u64) {
            self.send_cmd(WorkerCmd::StopWatch(id));
        }
    }

    fn emit_error(shared: &Arc<Mutex<SharedState>>, kind: GeolocationErrorKind, message: impl Into<String>) {
        let error = GeolocationError {
            kind,
            message: message.into(),
        };
        let (targets, cb) = {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            let (targets, _) = guard.tracker.on_error(kind);
            if kind == GeolocationErrorKind::PermissionDenied {
                guard.authorization = GeolocationAuthorization::Denied;
            }
            (targets, guard.callback.clone())
        };
        if let Some(cb) = cb {
            if kind == GeolocationErrorKind::PermissionDenied {
                cb(GeolocationResponse::AuthorizationChanged(
                    GeolocationAuthorization::Denied,
                ));
            }
            for id in targets {
                cb(GeolocationResponse::Error {
                    id,
                    error: error.clone(),
                });
            }
        }
    }

    fn deliver_location_path(conn: &Connection, shared: &Arc<Mutex<SharedState>>, path: &OwnedObjectPath) -> bool {
        if path.as_str() == "/" || path.as_str().is_empty() {
            return false;
        }
        let Ok(loc) = Proxy::new(conn, BUS_NAME, path.as_str(), LOCATION_IFACE) else {
            return false;
        };
        let Ok(lat) = loc.get_property::<f64>("Latitude") else {
            return false;
        };
        let Ok(lon) = loc.get_property::<f64>("Longitude") else {
            return false;
        };
        let acc = loc.get_property::<f64>("Accuracy").unwrap_or(0.0);
        let alt = loc.get_property::<f64>("Altitude").unwrap_or(f64::MIN);
        let speed = loc.get_property::<f64>("Speed").unwrap_or(-1.0);
        let heading = loc.get_property::<f64>("Heading").unwrap_or(-1.0);
        let Some(coords) = coordinates_from_geoclue(lat, lon, acc, alt, speed, heading) else {
            return false;
        };
        let (targets, should_stop, cb) = {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            let (targets, should_stop) = guard.tracker.on_position(coords);
            (targets, should_stop, guard.callback.clone())
        };
        if let Some(cb) = cb {
            for id in targets {
                cb(GeolocationResponse::Position {
                    id,
                    coordinates: coords,
                });
            }
        }
        should_stop
    }

    fn stop_active_client(conn: &Connection, shared: &Arc<Mutex<SharedState>>) {
        let client_path = shared.lock().unwrap_or_else(|e| e.into_inner()).active_client.take();
        if let Some(path) = client_path {
            let _ = conn.call_method(Some(BUS_NAME), path.as_str(), Some(CLIENT_IFACE), "Stop", &());
        }
    }

    fn start_client(conn: &Connection, shared: &Arc<Mutex<SharedState>>) {
        let manager = match Proxy::new(conn, BUS_NAME, MANAGER_PATH, MANAGER_IFACE) {
            Ok(proxy) => proxy,
            Err(e) => {
                emit_error(
                    shared,
                    GeolocationErrorKind::PositionUnavailable,
                    format!("GeoClue2 manager unavailable: {e}"),
                );
                return;
            }
        };

        let client_path: OwnedObjectPath = match manager.call("GetClient", &()) {
            Ok(path) => path,
            Err(e) => {
                let text = e.to_string();
                let kind = if text.contains("AccessDenied") || text.contains("NotAuthorized") {
                    GeolocationErrorKind::PermissionDenied
                } else {
                    GeolocationErrorKind::PositionUnavailable
                };
                emit_error(shared, kind, format!("GeoClue2 GetClient failed: {text}"));
                return;
            }
        };

        let client = match Proxy::new(conn, BUS_NAME, client_path.as_str(), CLIENT_IFACE) {
            Ok(proxy) => proxy,
            Err(e) => {
                emit_error(
                    shared,
                    GeolocationErrorKind::PositionUnavailable,
                    format!("GeoClue2 client proxy failed: {e}"),
                );
                return;
            }
        };

        let _ = client.set_property("DesktopId", "zendia");
        let _ = client.set_property("RequestedAccuracyLevel", ACCURACY_EXACT);

        shared.lock().unwrap_or_else(|e| e.into_inner()).active_client = Some(client_path.clone());

        // Subscribe to LocationUpdated before Start() so an immediate fix is never missed.
        if let Ok(rule) = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(CLIENT_IFACE)
            .and_then(|b| b.member("LocationUpdated"))
            .and_then(|b| b.path(client_path.as_str()))
            .map(|b| b.build())
            && let Ok(iter) = MessageIterator::for_match_rule(rule, conn, Some(32))
        {
            let sig_conn = conn.clone();
            let sig_shared = Arc::clone(shared);
            let sig_client_path = client_path.clone();
            let _ = std::thread::Builder::new()
                .name("zendia-geoclue2-sig".into())
                .spawn(move || {
                    for msg in iter.flatten() {
                        let active = sig_shared
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .active_client
                            .as_ref()
                            == Some(&sig_client_path);
                        if !active {
                            break;
                        }
                        if let Ok((_old, new_loc)) = msg.body().deserialize::<(OwnedObjectPath, OwnedObjectPath)>() {
                            let should_stop = deliver_location_path(&sig_conn, &sig_shared, &new_loc);
                            if should_stop {
                                stop_active_client(&sig_conn, &sig_shared);
                                break;
                            }
                        }
                    }
                });
        }

        if let Err(e) = client.call::<_, _, ()>("Start", &()) {
            shared.lock().unwrap_or_else(|e| e.into_inner()).active_client = None;
            let text = e.to_string();
            let kind = if text.contains("AccessDenied") || text.contains("NotAuthorized") {
                GeolocationErrorKind::PermissionDenied
            } else {
                GeolocationErrorKind::PositionUnavailable
            };
            emit_error(shared, kind, format!("GeoClue2 Start failed: {text}"));
            return;
        }

        // Some GeoClue2 providers already have a cached Location property immediately on Start().
        if let Ok(existing_loc) = client.get_property::<OwnedObjectPath>("Location")
            && existing_loc.as_str() != "/"
            && deliver_location_path(conn, shared, &existing_loc)
        {
            stop_active_client(conn, shared);
        }
    }

    fn run_worker(rx: mpsc::Receiver<WorkerCmd>, shared: Arc<Mutex<SharedState>>) {
        let mut conn: Option<Connection> = None;

        while let Ok(cmd) = rx.recv() {
            match cmd {
                WorkerCmd::RequestPosition(id) => {
                    let (should_start, immediate, cb) = {
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let (should_start, immediate) = guard.tracker.add_request(id);
                        (should_start, immediate, guard.callback.clone())
                    };
                    if let Some(coordinates) = immediate {
                        if let Some(cb) = cb {
                            cb(GeolocationResponse::Position { id, coordinates });
                        }
                        continue;
                    }
                    if should_start {
                        if conn.is_none() {
                            match connect_geoclue_bus() {
                                Ok(c) => conn = Some(c),
                                Err(e) => {
                                    emit_error(
                                        &shared,
                                        GeolocationErrorKind::PositionUnavailable,
                                        format!("No D-Bus for GeoClue2: {e}"),
                                    );
                                    continue;
                                }
                            }
                        }
                        if let Some(c) = conn.as_ref() {
                            start_client(c, &shared);
                        }
                    }
                }
                WorkerCmd::CancelRequest(id) => {
                    let should_stop = shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .tracker
                        .cancel_request(id);
                    if should_stop && let Some(c) = conn.as_ref() {
                        stop_active_client(c, &shared);
                    }
                }
                WorkerCmd::StartWatch(id) => {
                    let (should_start, immediate, cb) = {
                        let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                        let (should_start, immediate) = guard.tracker.add_watch(id);
                        (should_start, immediate, guard.callback.clone())
                    };
                    if let Some(coordinates) = immediate
                        && let Some(cb) = cb
                    {
                        cb(GeolocationResponse::Position { id, coordinates });
                    }
                    if should_start {
                        if conn.is_none() {
                            match connect_geoclue_bus() {
                                Ok(c) => conn = Some(c),
                                Err(e) => {
                                    emit_error(
                                        &shared,
                                        GeolocationErrorKind::PositionUnavailable,
                                        format!("No D-Bus for GeoClue2: {e}"),
                                    );
                                    continue;
                                }
                            }
                        }
                        if let Some(c) = conn.as_ref() {
                            start_client(c, &shared);
                        }
                    }
                }
                WorkerCmd::StopWatch(id) => {
                    let should_stop = shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .tracker
                        .remove_watch(id);
                    if should_stop && let Some(c) = conn.as_ref() {
                        stop_active_client(c, &shared);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_coords() -> GeolocationCoordinates {
        GeolocationCoordinates {
            latitude: 37.7749,
            longitude: -122.4194,
            accuracy: 12.5,
            altitude: Some(18.0),
            altitude_accuracy: None,
            heading: Some(90.0),
            speed: Some(1.5),
        }
    }

    #[test]
    fn tracker_multiplexes_one_shot_and_watch_requests() {
        let mut tracker = GeolocationTracker::default();
        assert_eq!(tracker.add_request(1), (true, None));
        assert_eq!(tracker.add_watch(2), (false, None));

        let (targets, stop) = tracker.on_position(sample_coords());
        assert_eq!(targets, vec![1, 2]);
        assert!(!stop, "watch 2 keeps the client running");

        // Second one-shot while watcher is active gets the cached fix immediately.
        assert_eq!(tracker.add_request(3), (false, Some(sample_coords())));

        // Stopping the last watcher stops the client.
        assert!(tracker.remove_watch(2));
        assert!(tracker.is_idle());
    }

    #[test]
    fn tracker_clears_watchers_on_permission_denied() {
        let mut tracker = GeolocationTracker::default();
        tracker.add_watch(10);
        tracker.add_request(11);

        let (targets, stop) = tracker.on_error(GeolocationErrorKind::PositionUnavailable);
        assert_eq!(targets, vec![11, 10]);
        assert!(!stop, "transient error leaves watcher running");

        let (targets, stop) = tracker.on_error(GeolocationErrorKind::PermissionDenied);
        assert_eq!(targets, vec![10]);
        assert!(stop, "PermissionDenied stops watchers");
    }

    #[test]
    fn converts_geoclue_sentinels_to_options() {
        let c = coordinates_from_geoclue(48.8566, 2.3522, 20.0, -f64::MAX, -1.0, -1.0).unwrap();
        assert_eq!(c.latitude, 48.8566);
        assert_eq!(c.longitude, 2.3522);
        assert_eq!(c.accuracy, 20.0);
        assert_eq!(c.altitude, None);
        assert_eq!(c.speed, None);
        assert_eq!(c.heading, None);

        assert!(coordinates_from_geoclue(95.0, 0.0, 1.0, 0.0, 0.0, 0.0).is_none());
    }

    #[test]
    fn mock_backend_delivers_coordinates_to_requests_and_watchers() {
        let received = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&received);
        let backend = MockGeolocationBackend::with_coordinates(sample_coords());
        backend.start(Arc::new(move |resp| {
            sink.lock().unwrap().push(resp);
        }));
        backend.request_position(1);
        backend.start_watching(2);
        let updated = GeolocationCoordinates {
            latitude: 51.5074,
            longitude: -0.1278,
            ..sample_coords()
        };
        backend.set_coordinates(updated);

        let got = received.lock().unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(
            got[0],
            GeolocationResponse::Position {
                id: 1,
                coordinates: sample_coords(),
            }
        );
        assert_eq!(
            got[2],
            GeolocationResponse::Position {
                id: 2,
                coordinates: updated,
            }
        );
    }
}
