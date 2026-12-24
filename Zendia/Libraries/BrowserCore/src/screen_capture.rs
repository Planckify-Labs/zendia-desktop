/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Screen sharing (`getDisplayMedia()`): the desktop's ScreenCast portal (`org.freedesktop.portal.ScreenCast`) asks
//! the user what to share (a screen or a window, in the desktop's own picker, as Firefox on Wayland does), and hands
//! over a PipeWire stream of it: the connection to the PipeWire daemon and the stream's node. The engine's camera
//! process reads frames from it as a camera's. Closing the session ends the sharing.
//!
//! macOS (ScreenCaptureKit) and Windows (Windows.Graphics.Capture) plug in here later.

/// What the user chose to share, while the portal session lasts.
#[cfg(target_os = "linux")]
pub struct ScreenCastSession {
    /// Keeps the session: the portal closes it when this connection goes.
    _connection: zbus::blocking::Connection,
    session_handle: String,
    /// The PipeWire stream of the screen or window.
    pub node_id: u32,
    /// A connection to the PipeWire daemon that may read that stream (and only that).
    pub pipewire_fd: std::os::fd::OwnedFd,
    /// The size of what is shared, when the portal said.
    pub size: Option<(i32, i32)>,
}

#[cfg(target_os = "linux")]
impl std::fmt::Debug for ScreenCastSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenCastSession")
            .field("session_handle", &self.session_handle)
            .field("node_id", &self.node_id)
            .field("size", &self.size)
            .finish()
    }
}

/// Why sharing did not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenCastError {
    /// The user closed the desktop's picker.
    Cancelled,
    /// No portal answers, or it failed.
    Unavailable(String),
}

#[cfg(target_os = "linux")]
mod portal {
    use super::{ScreenCastError, ScreenCastSession};
    use std::collections::HashMap;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    const DESTINATION: &str = "org.freedesktop.portal.Desktop";
    const PATH: &str = "/org/freedesktop/portal/desktop";
    const INTERFACE: &str = "org.freedesktop.portal.ScreenCast";

    fn failed(error: impl std::fmt::Display) -> ScreenCastError {
        ScreenCastError::Unavailable(error.to_string())
    }

    fn token() -> String {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        format!(
            "zendia_{}_{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        )
    }

    /// Calls a portal method that answers with a request, and waits for the request's Response.
    fn call_and_wait<B>(
        connection: &Connection,
        method: &str,
        body: &B,
        handle_token: &str,
    ) -> Result<HashMap<String, OwnedValue>, ScreenCastError>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        let unique = connection
            .unique_name()
            .map(|name| name.as_str().trim_start_matches(':').replace('.', "_"))
            .ok_or_else(|| failed("no unique name on the session bus"))?;
        let request_path = format!("{PATH}/request/{unique}/{handle_token}");
        // NB: The Response may come right after the call returns, so the signal is listened for before calling.
        let request =
            Proxy::new(connection, DESTINATION, request_path, "org.freedesktop.portal.Request").map_err(failed)?;
        let mut responses = request.receive_signal("Response").map_err(failed)?;
        let screencast = Proxy::new(connection, DESTINATION, PATH, INTERFACE).map_err(failed)?;
        let _: OwnedObjectPath = screencast.call(method, body).map_err(failed)?;
        let message = responses.next().ok_or_else(|| failed("the portal sent no response"))?;
        let (response, results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize().map_err(failed)?;
        match response {
            0 => Ok(results),
            1 => Err(ScreenCastError::Cancelled),
            _ => Err(failed(format!("{method} failed"))),
        }
    }

    pub fn start() -> Result<ScreenCastSession, ScreenCastError> {
        let connection = Connection::session().map_err(failed)?;

        // 1. A session.
        let handle_token = token();
        let session_token = token();
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("handle_token", Value::from(handle_token.as_str()));
        options.insert("session_handle_token", Value::from(session_token.as_str()));
        let results = call_and_wait(&connection, "CreateSession", &(options,), &handle_token)?;
        let session_handle: String = results
            .get("session_handle")
            .and_then(|value| String::try_from(value.clone()).ok())
            .ok_or_else(|| failed("no session handle"))?;
        let session_path = OwnedObjectPath::try_from(session_handle.clone()).map_err(failed)?;

        // 2. What may be shared: a screen or a window, one of them, the pointer drawn in.
        let handle_token = token();
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("handle_token", Value::from(handle_token.as_str()));
        options.insert("types", Value::from(1u32 | 2u32));
        options.insert("multiple", Value::from(false));
        options.insert("cursor_mode", Value::from(2u32));
        call_and_wait(&connection, "SelectSources", &(&session_path, options), &handle_token)?;

        // 3. The desktop's picker.
        let handle_token = token();
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("handle_token", Value::from(handle_token.as_str()));
        let results = call_and_wait(&connection, "Start", &(&session_path, "", options), &handle_token)?;
        let streams: Vec<(u32, HashMap<String, OwnedValue>)> = results
            .get("streams")
            .and_then(|value| <Vec<(u32, HashMap<String, OwnedValue>)>>::try_from(value.clone()).ok())
            .ok_or_else(|| failed("no streams"))?;
        let (node_id, properties) = streams.into_iter().next().ok_or_else(|| failed("no stream"))?;
        let size = properties
            .get("size")
            .and_then(|value| <(i32, i32)>::try_from(value.clone()).ok());

        // 4. The connection to PipeWire that may read it.
        let screencast = Proxy::new(&connection, DESTINATION, PATH, INTERFACE).map_err(failed)?;
        let options: HashMap<&str, Value> = HashMap::new();
        let fd: zbus::zvariant::OwnedFd = screencast
            .call("OpenPipeWireRemote", &(&session_path, options))
            .map_err(failed)?;

        Ok(ScreenCastSession {
            _connection: connection,
            session_handle,
            node_id,
            pipewire_fd: fd.into(),
            size,
        })
    }

    pub fn open_camera_remote() -> Result<std::os::fd::OwnedFd, ScreenCastError> {
        const CAMERA_INTERFACE: &str = "org.freedesktop.portal.Camera";
        let connection = Connection::session().map_err(failed)?;

        // 1. Request camera permission through the Flatpak portal (shows portal prompt when undetermined).
        let handle_token = token();
        let mut options: HashMap<&str, Value> = HashMap::new();
        options.insert("handle_token", Value::from(handle_token.as_str()));
        let unique = connection
            .unique_name()
            .map(|name| name.as_str().trim_start_matches(':').replace('.', "_"))
            .ok_or_else(|| failed("no unique name on the session bus"))?;
        let request_path = format!("{PATH}/request/{unique}/{handle_token}");
        let request =
            Proxy::new(&connection, DESTINATION, request_path, "org.freedesktop.portal.Request").map_err(failed)?;
        let mut responses = request.receive_signal("Response").map_err(failed)?;
        let camera = Proxy::new(&connection, DESTINATION, PATH, CAMERA_INTERFACE).map_err(failed)?;
        let _: OwnedObjectPath = camera.call("AccessCamera", &(options,)).map_err(failed)?;
        let message = responses
            .next()
            .ok_or_else(|| failed("the camera portal sent no response"))?;
        let (response, _results): (u32, HashMap<String, OwnedValue>) = message.body().deserialize().map_err(failed)?;
        match response {
            0 => {}
            1 => return Err(ScreenCastError::Cancelled),
            _ => return Err(failed("AccessCamera failed")),
        }

        // 2. Open the camera-filtered PipeWire remote descriptor.
        let empty_opts: HashMap<&str, Value> = HashMap::new();
        let fd: zbus::zvariant::OwnedFd = camera.call("OpenPipeWireRemote", &(empty_opts,)).map_err(failed)?;
        Ok(fd.into())
    }

    pub fn close(session: &ScreenCastSession) {
        if let Ok(proxy) = Proxy::new(
            &session._connection,
            DESTINATION,
            session.session_handle.as_str(),
            "org.freedesktop.portal.Session",
        ) {
            let _: Result<(), _> = proxy.call("Close", &());
        }
    }
}

/// Asks the desktop what to share and opens it (blocks while the desktop's picker is up: call it off the UI thread).
#[cfg(target_os = "linux")]
pub fn start_screen_cast() -> Result<ScreenCastSession, ScreenCastError> {
    portal::start()
}

/// Requests camera access via `org.freedesktop.portal.Camera` (for Flatpak) and returns a PipeWire remote descriptor.
/// Call off the UI thread as `AccessCamera` may present a desktop portal dialog.
#[cfg(target_os = "linux")]
pub fn open_camera_portal_remote() -> Result<std::os::fd::OwnedFd, ScreenCastError> {
    portal::open_camera_remote()
}

#[cfg(target_os = "linux")]
impl Drop for ScreenCastSession {
    fn drop(&mut self) {
        portal::close(self);
    }
}

/// Lists capturable Windows monitors and top-level windows for the Liquid Glass screen-sharing picker.
///
/// Monitor IDs use `"monitor:0x<hmonitor>"` (or `"monitor-index:0"` fallback) and window IDs use
/// `"window:0x<hwnd>"`, matching `Services/CameraServer/WindowsDisplayStream.cpp`.
pub fn enumerate_windows_display_sources() -> Vec<crate::permissions::MediaDeviceChoice> {
    #[cfg(target_os = "windows")]
    {
        windows_sources::enumerate()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

#[cfg(target_os = "windows")]
mod windows_sources {
    use crate::permissions::MediaDeviceChoice;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, IsIconic,
        IsWindowVisible, WS_EX_TOOLWINDOW,
    };
    use windows_sys::core::BOOL;

    const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

    struct MonitorCollector {
        items: Vec<(bool, MediaDeviceChoice)>,
    }

    unsafe extern "system" fn enum_monitor_proc(
        monitor: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let collector = unsafe { &mut *(lparam as *mut MonitorCollector) };
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
            let width = (info.rcMonitor.right - info.rcMonitor.left).max(1);
            let height = (info.rcMonitor.bottom - info.rcMonitor.top).max(1);
            let primary = (info.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0;
            let idx = collector.items.len() + 1;
            let label = if primary {
                format!("Entire Screen {idx} ({width}\u{00d7}{height}, Primary)")
            } else {
                format!("Entire Screen {idx} ({width}\u{00d7}{height})")
            };
            collector.items.push((
                primary,
                MediaDeviceChoice {
                    id: format!("monitor:0x{:x}", monitor as usize),
                    label,
                },
            ));
        }
        1
    }

    unsafe extern "system" fn enum_window_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let out = unsafe { &mut *(lparam as *mut Vec<MediaDeviceChoice>) };
        if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
            return 1;
        }
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        if (ex_style & WS_EX_TOOLWINDOW) != 0 {
            return 1;
        }
        // Skip UWP/system cloaked windows (hidden virtual desktop or background Store apps).
        let mut cloaked: u32 = 0;
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if hr == 0 && cloaked != 0 {
            return 1;
        }

        let mut rect: RECT = unsafe { std::mem::zeroed() };
        if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
            return 1;
        }
        if (rect.right - rect.left) < 64 || (rect.bottom - rect.top) < 64 {
            return 1;
        }

        let text_len = unsafe { GetWindowTextLengthW(hwnd) };
        if text_len <= 0 {
            return 1;
        }
        let mut buf = vec![0u16; (text_len as usize) + 1];
        let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if copied <= 0 {
            return 1;
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize]).trim().to_string();
        if title.is_empty() || title == "Program Manager" {
            return 1;
        }
        out.push(MediaDeviceChoice {
            id: format!("window:0x{:x}", hwnd as usize),
            label: format!("Window: {title}"),
        });
        1
    }

    pub fn enumerate() -> Vec<MediaDeviceChoice> {
        let mut monitors = MonitorCollector { items: Vec::new() };
        unsafe {
            EnumDisplayMonitors(
                std::ptr::null_mut(),
                std::ptr::null(),
                Some(enum_monitor_proc),
                (&mut monitors as *mut MonitorCollector) as LPARAM,
            );
        }
        // Put the primary monitor first.
        monitors.items.sort_by_key(|(primary, _)| !*primary);

        let mut out: Vec<MediaDeviceChoice> = monitors.items.into_iter().map(|(_, choice)| choice).collect();
        if out.is_empty() {
            out.push(MediaDeviceChoice {
                id: "monitor-index:0".to_string(),
                label: "Entire Screen (Primary)".to_string(),
            });
        }

        let mut windows = Vec::new();
        unsafe {
            EnumWindows(
                Some(enum_window_proc),
                (&mut windows as *mut Vec<MediaDeviceChoice>) as LPARAM,
            );
        }
        out.extend(windows.into_iter().take(24));
        out
    }
}
