// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The desktop around the browser. For downloads: notifications, the "finished" sound, overall progress on the
//! taskbar or dock, running a program, sleep, hibernate and shut down, and timers that wake the computer. Linux talks
//! to the session bus and systemd; elsewhere these say they are not available. For the theme, on Linux: the desktop's
//! light or dark color scheme, as it changes.

use crate::downloads::scheduler::{WhenDone, on_calendar};

/// The name Zendia's desktop entry and icon are installed under: what a window's application id, a notification and
/// a dock entry have to say for the desktop to find the icon. A Flatpak's are named after the package.
pub fn app_id() -> String {
    app_id_for(std::env::var("FLATPAK_ID").ok())
}

fn app_id_for(flatpak_id: Option<String>) -> String {
    flatpak_id
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| "zendia".to_owned())
}

/// Maps `org.freedesktop.appearance color-scheme` values: `1` is dark and `2` is light. `0`, and by the portal's rules
/// every value it does not define, states no preference.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn freedesktop_color_scheme_prefers_dark(scheme: u32) -> Option<bool> {
    match scheme {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn portal_prefers_dark(value: &zbus::zvariant::Value<'_>) -> Option<bool> {
    match value {
        zbus::zvariant::Value::U32(scheme) => freedesktop_color_scheme_prefers_dark(*scheme),
        zbus::zvariant::Value::Value(inner) => portal_prefers_dark(inner),
        _ => None,
    }
}

/// Watches the desktop's color scheme through the settings portal: `on_change` gets the scheme it states now, if it
/// states one, and then every change, with `None` for no preference. Returns only when the session bus is gone, so
/// run it on a background thread.
#[cfg(target_os = "linux")]
pub fn watch_system_color_scheme(mut on_change: impl FnMut(Option<bool>)) -> zbus::Result<()> {
    use zbus::blocking::Proxy;
    use zbus::zvariant::{OwnedValue, Value};

    const APPEARANCE: &str = "org.freedesktop.appearance";
    const COLOR_SCHEME: &str = "color-scheme";

    let conn = crate::bounded::session_bus()?;
    let portal = Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    // NB: Listening starts before the scheme is read, so a change in between is not lost.
    let changes = portal.receive_signal_with_args("SettingChanged", &[(0, APPEARANCE), (1, COLOR_SCHEME)])?;
    let key = (APPEARANCE, COLOR_SCHEME);
    let initial = match portal.call::<_, _, OwnedValue>("ReadOne", &key) {
        Ok(value) => portal_prefers_dark(&value),
        Err(_) => match portal.call::<_, _, OwnedValue>("Read", &key) {
            Ok(value) => portal_prefers_dark(&value),
            Err(_) => None,
        },
    };
    if initial.is_some() {
        on_change(initial);
    }

    for message in changes {
        let body = message.body();
        if let Ok((APPEARANCE, COLOR_SCHEME, value)) = body.deserialize::<(&str, &str, Value<'_>)>() {
            on_change(portal_prefers_dark(&value));
        }
    }
    Ok(())
}

/// Work for the session bus.
#[cfg(target_os = "linux")]
type BusJob = Box<dyn FnOnce(&zbus::blocking::Connection) + Send>;

/// Hands `job` to the one thread that talks to the session bus. Callers include the threads that read the download
/// and torrent servers, and a bus that never answers (a notification service that cannot start, say) must not stop
/// them, so nothing here waits for the bus.
#[cfg(target_os = "linux")]
fn on_session_bus(job: BusJob) -> Result<(), String> {
    use std::sync::{Mutex, OnceLock, mpsc};
    static JOBS: OnceLock<Mutex<mpsc::Sender<BusJob>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<BusJob>();
        let _ = std::thread::Builder::new()
            .name("zendia-desktop".into())
            .spawn(move || {
                let Ok(conn) = zbus::blocking::Connection::session() else {
                    return;
                };
                while let Ok(job) = rx.recv() {
                    job(&conn);
                }
            });
        Mutex::new(tx)
    });
    jobs.lock()
        .unwrap_or_else(|e| e.into_inner())
        .send(job)
        .map_err(|_| "no session bus".to_string())
}

/// Shows a desktop notification (freedesktop Notifications). It is sent in the background.
pub fn notify(title: &str, body: &str) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let (title, body) = (title.to_string(), body.to_string());
        on_session_bus(Box::new(move |conn| {
            use std::collections::HashMap;
            use zbus::zvariant::Value;
            let hints: HashMap<&str, Value> = HashMap::from([("category", Value::from("transfer.complete"))]);
            let _ = conn.call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    "Zendia",
                    0u32,
                    "folder-download",
                    title.as_str(),
                    body.as_str(),
                    Vec::<&str>::new(),
                    hints,
                    -1i32,
                ),
            );
        }))
    }
    #[cfg(target_os = "windows")]
    {
        crate::notifications::send_simple_windows_toast(title, body);
        return Ok(());
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (title, body);
        Err("Notifications are not available on this system yet".to_string())
    }
}

/// Plays the theme's "complete" sound, through whichever player the system has.
pub fn play_finished_sound() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Diagnostics::Debug::MessageBeep;
        // MB_OK = 0x00000000
        unsafe {
            MessageBeep(0);
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        return run_program("/usr/bin/afplay", &["/System/Library/Sounds/Glass.aiff".to_string()]);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let sound = "/usr/share/sounds/freedesktop/stereo/complete.oga";
        let attempts: [(&str, Vec<&str>); 3] = [
            (
                "canberra-gtk-play",
                vec!["--id", "complete", "--description", "Download finished"],
            ),
            ("pw-play", vec![sound]),
            ("paplay", vec![sound]),
        ];
        for (program, args) in attempts {
            if std::process::Command::new(program)
                .args(&args)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .is_ok()
            {
                return Ok(());
            }
        }
        Err("No sound player was found".to_string())
    }
}

/// Runs a program with arguments, without a shell, detached from Zendia.
pub fn run_program(program: &str, args: &[String]) -> Result<(), String> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    zendia_service::detach_from_terminal(&mut cmd);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.spawn().map(|_| ()).map_err(|e| format!("{program}: {e}"))
}

#[cfg(target_os = "windows")]
static WINDOWS_PRIMARY_HWND: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Records the active top-level Win32 `HWND` so Windows Taskbar progress (`ITaskbarList3`) knows which taskbar button
/// to update. No-op on non-Windows platforms.
pub fn set_primary_window_hwnd(hwnd: isize) {
    #[cfg(target_os = "windows")]
    {
        if hwnd != 0 {
            WINDOWS_PRIMARY_HWND.store(hwnd, std::sync::atomic::Ordering::Relaxed);
        }
    }
    #[cfg(not(target_os = "windows"))]
    let _ = hwnd;
}

#[cfg(target_os = "windows")]
mod windows_taskbar {
    use std::ffi::c_void;
    use std::sync::{Mutex, OnceLock, mpsc};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows_sys::core::{GUID, HRESULT};

    const CLSID_TASKBAR_LIST: GUID = GUID {
        data1: 0x56fd_f344,
        data2: 0xfd6d,
        data3: 0x11d0,
        data4: [0x95, 0x8a, 0x00, 0x60, 0x97, 0xc9, 0xa0, 0x90],
    };
    const IID_ITASKBAR_LIST3: GUID = GUID {
        data1: 0xea1a_fb91,
        data2: 0x9e28,
        data3: 0x4b86,
        data4: [0x90, 0xe9, 0x9e, 0x9f, 0x8a, 0x5e, 0xef, 0xaf],
    };

    const TBPF_NOPROGRESS: i32 = 0x0;
    const TBPF_INDETERMINATE: i32 = 0x1;
    const TBPF_NORMAL: i32 = 0x2;

    #[repr(C)]
    struct ITaskbarList3Vtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        hr_init: unsafe extern "system" fn(*mut c_void) -> HRESULT,
        add_tab: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,
        delete_tab: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,
        activate_tab: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,
        set_active_alt: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,
        mark_fullscreen_window: unsafe extern "system" fn(*mut c_void, HWND, i32) -> HRESULT,
        set_progress_value: unsafe extern "system" fn(*mut c_void, HWND, u64, u64) -> HRESULT,
        set_progress_state: unsafe extern "system" fn(*mut c_void, HWND, i32) -> HRESULT,
    }

    #[repr(C)]
    struct ITaskbarList3 {
        vtbl: *const ITaskbarList3Vtbl,
    }

    pub fn update(hwnd_raw: isize, progress: Option<f32>, running: u32) {
        if hwnd_raw == 0 {
            return;
        }
        static TX: OnceLock<Mutex<mpsc::Sender<(isize, Option<f32>, u32)>>> = OnceLock::new();
        let tx = TX.get_or_init(|| {
            let (tx, rx) = mpsc::channel::<(isize, Option<f32>, u32)>();
            let _ = std::thread::Builder::new()
                .name("zendia-win-taskbar".into())
                .spawn(move || unsafe {
                    let _ = CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
                    let mut raw: *mut c_void = std::ptr::null_mut();
                    let hr = CoCreateInstance(
                        &CLSID_TASKBAR_LIST,
                        std::ptr::null_mut(),
                        CLSCTX_INPROC_SERVER,
                        &IID_ITASKBAR_LIST3,
                        &mut raw,
                    );
                    if hr < 0 || raw.is_null() {
                        return;
                    }
                    let tbl = raw as *mut ITaskbarList3;
                    if ((*(*tbl).vtbl).hr_init)(raw) < 0 {
                        ((*(*tbl).vtbl).release)(raw);
                        return;
                    }
                    while let Ok((hwnd_val, prog, count)) = rx.recv() {
                        if hwnd_val == 0 {
                            continue;
                        }
                        let hwnd = hwnd_val as HWND;
                        if count == 0 && prog.is_none() {
                            let _ = ((*(*tbl).vtbl).set_progress_state)(raw, hwnd, TBPF_NOPROGRESS);
                        } else if let Some(p) = prog {
                            let completed = (p.clamp(0.0, 1.0) * 10_000.0).round() as u64;
                            let _ = ((*(*tbl).vtbl).set_progress_state)(raw, hwnd, TBPF_NORMAL);
                            let _ = ((*(*tbl).vtbl).set_progress_value)(raw, hwnd, completed, 10_000);
                        } else {
                            let _ = ((*(*tbl).vtbl).set_progress_state)(raw, hwnd, TBPF_INDETERMINATE);
                        }
                    }
                    ((*(*tbl).vtbl).release)(raw);
                });
            Mutex::new(tx)
        });
        let _ = tx
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .send((hwnd_raw, progress, running));
    }
}

/// Overall progress on the dock or taskbar (Unity LauncherEntry on Linux, `ITaskbarList3` on Windows).
pub fn taskbar_progress(progress: Option<f32>, running: u32) {
    #[cfg(target_os = "linux")]
    {
        let _ = on_session_bus(Box::new(move |conn| {
            use std::collections::HashMap;
            use zbus::zvariant::Value;
            let mut props: HashMap<&str, Value> = HashMap::new();
            props.insert(
                "progress",
                Value::from(f64::from(progress.unwrap_or(0.0).clamp(0.0, 1.0))),
            );
            props.insert("progress-visible", Value::from(progress.is_some()));
            props.insert("count", Value::from(i64::from(running)));
            props.insert("count-visible", Value::from(running > 0));
            let _ = conn.emit_signal(
                None::<&str>,
                "/com/zendia/Downloads",
                "com.canonical.Unity.LauncherEntry",
                "Update",
                &(format!("application://{}.desktop", app_id()), props),
            );
        }));
    }
    #[cfg(target_os = "windows")]
    {
        let hwnd = WINDOWS_PRIMARY_HWND.load(std::sync::atomic::Ordering::Relaxed);
        windows_taskbar::update(hwnd, progress, running);
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    let _ = (progress, running);
}

/// The system command for a power action, or `None` for actions Zendia does itself.
pub fn power_command(action: WhenDone) -> Option<(&'static str, &'static [&'static str])> {
    #[cfg(target_os = "windows")]
    {
        return match action {
            WhenDone::Sleep => Some(("rundll32.exe", &["powrprof.dll,SetSuspendState", "0,1,0"])),
            WhenDone::Hibernate => Some(("shutdown.exe", &["/h"])),
            WhenDone::ShutDown => Some(("shutdown.exe", &["/s", "/t", "0"])),
            _ => None,
        };
    }
    #[cfg(target_os = "macos")]
    {
        return match action {
            WhenDone::Sleep => Some(("/usr/bin/pmset", &["sleepnow"])),
            WhenDone::Hibernate => Some(("/usr/bin/pmset", &["sleepnow"])),
            WhenDone::ShutDown => Some(("/usr/bin/osascript", &["-e", "tell app \"System Events\" to shut down"])),
            _ => None,
        };
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    match action {
        WhenDone::Sleep => Some(("systemctl", &["suspend"])),
        WhenDone::Hibernate => Some(("systemctl", &["hibernate"])),
        WhenDone::ShutDown => Some(("systemctl", &["poweroff"])),
        _ => None,
    }
}

/// Asks the system to sleep, hibernate or shut down (logind on Linux, Win32 power APIs on Windows).
pub fn power_action(action: WhenDone) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    if action == WhenDone::Sleep {
        // Call `powrprof.dll!SetSuspendState(FALSE, FALSE, FALSE)` directly so Windows enters Sleep rather than
        // hibernating (which `rundll32 powrprof.dll,SetSuspendState` triggers due to rundll32's calling convention).
        if let Ok(lib) = unsafe { libloading::Library::new("powrprof.dll") }
            && let Ok(func) = unsafe { lib.get::<unsafe extern "system" fn(u8, u8, u8) -> u8>(b"SetSuspendState\0") }
        {
            let ok = unsafe { func(0, 0, 0) };
            if ok != 0 {
                return Ok(());
            }
            return Err("Windows SetSuspendState(Sleep) failed".to_string());
        }
    }
    let (program, args) = power_command(action).ok_or("not a system action")?;
    let mut cmd = std::process::Command::new(program);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let status = cmd.status().map_err(|e| e.to_string())?;
    status
        .success()
        .then_some(())
        .ok_or_else(|| format!("{program} {} failed ({status})", args.join(" ")))
}

/// The unit name of a queue's wake timer.
pub fn wake_unit(queue_id: &str) -> String {
    let safe: String = queue_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("zendia-wake-{safe}")
}

/// Sets (or with `None` removes) a timer that wakes the computer for a queue's start.
pub fn schedule_wake(queue_id: &str, at_unix: Option<u64>) -> Result<String, String> {
    #[cfg(target_os = "windows")]
    {
        return windows_schedule_wake(queue_id, at_unix);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let unit = wake_unit(queue_id);
        let limit = std::time::Duration::from_secs(5);
        let _ = crate::bounded::output_within(
            std::process::Command::new("systemctl").args(["--user", "stop", &format!("{unit}.timer")]),
            limit,
        );
        let Some(at) = at_unix else {
            return Ok("The wake timer was removed".to_string());
        };
        let when = on_calendar(at);
        let output = crate::bounded::output_within(
            std::process::Command::new("systemd-run").args([
                "--user",
                &format!("--unit={unit}"),
                &format!("--on-calendar={when}"),
                "--timer-property=WakeSystem=yes",
                "--timer-property=AccuracySec=1s",
                "/bin/true",
            ]),
            limit,
        )
        .map_err(|e| {
            format!("systemd-run is not available ({e}). To wake the computer, run: sudo rtcwake -m no -t {at}")
        })?;
        if output.status.success() {
            Ok(format!("The computer wakes at {when}"))
        } else {
            Err(format!(
                "The system did not allow a wake timer ({}). To wake the computer, run: sudo rtcwake -m no -t {at}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
}

#[cfg(target_os = "windows")]
fn windows_schedule_wake(queue_id: &str, at_unix: Option<u64>) -> Result<String, String> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_MANUAL_RESET, CreateWaitableTimerExW, SetWaitableTimer,
    };

    const TIMER_ALL_ACCESS: u32 = 0x001F_0003;
    static TIMERS: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    let map = TIMERS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = guard.remove(queue_id) {
        unsafe { CloseHandle(old as HANDLE) };
    }
    let Some(at) = at_unix else {
        return Ok("The wake timer was removed".to_string());
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let delta_secs = at.saturating_sub(now);
    let handle = unsafe {
        CreateWaitableTimerExW(
            std::ptr::null(),
            std::ptr::null(),
            CREATE_WAITABLE_TIMER_MANUAL_RESET,
            TIMER_ALL_ACCESS,
        )
    };
    if handle.is_null() {
        return Err("Windows CreateWaitableTimerExW failed".to_string());
    }
    // Negative 100ns ticks = relative due time; fResume = 1 wakes the system from sleep.
    let due_time: i64 = -((delta_secs as i64).saturating_mul(10_000_000).max(10_000_000));
    let ok = unsafe { SetWaitableTimer(handle, &due_time, 0, None, std::ptr::null(), 1) };
    if ok == 0 {
        unsafe { CloseHandle(handle) };
        return Err("Windows SetWaitableTimer(fResume=TRUE) failed".to_string());
    }
    guard.insert(queue_id.to_string(), handle as usize);
    Ok(format!("The computer wakes at {}", on_calendar(at)))
}

/// Formats a macOS `dict://` URL for looking up `term` in Dictionary.app.
pub fn format_dictionary_lookup_url(term: &str) -> Option<String> {
    let trimmed = term.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut encoded = String::with_capacity(trimmed.len() + 7);
    encoded.push_str("dict://");
    for byte in trimmed.as_bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            encoded.push(*byte as char);
        } else {
            encoded.push('%');
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            encoded.push(HEX[(*byte >> 4) as usize] as char);
            encoded.push(HEX[(*byte & 0x0f) as usize] as char);
        }
    }
    Some(encoded)
}

/// Opens the macOS system Dictionary for `term` (`page.look_up`).
pub fn look_up_in_dictionary(term: &str) -> Result<(), String> {
    let url = format_dictionary_lookup_url(term).ok_or_else(|| "No text selected to look up".to_string())?;
    #[cfg(target_os = "macos")]
    {
        run_program("/usr/bin/open", &[url])
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = url;
        Err("Dictionary Look Up is only available on macOS".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_id_names_the_installed_desktop_entry() {
        assert_eq!(app_id_for(None), "zendia");
        assert_eq!(app_id_for(Some(String::new())), "zendia");
        assert_eq!(app_id_for(Some("com.planckify.zendia".into())), "com.planckify.zendia");
    }

    #[test]
    fn dictionary_lookup_url_percent_encodes_terms() {
        assert_eq!(
            format_dictionary_lookup_url("Ladybird").as_deref(),
            Some("dict://Ladybird")
        );
        assert_eq!(
            format_dictionary_lookup_url("  hello world? ").as_deref(),
            Some("dict://hello%20world%3F")
        );
        assert_eq!(format_dictionary_lookup_url("   "), None);
    }

    #[test]
    fn power_commands_and_wake_units() {
        let (sleep, shut_down): ((&str, &[&str]), (&str, &[&str])) = if cfg!(target_os = "windows") {
            (
                ("rundll32.exe", &["powrprof.dll,SetSuspendState", "0,1,0"]),
                ("shutdown.exe", &["/s", "/t", "0"]),
            )
        } else if cfg!(target_os = "macos") {
            (
                ("/usr/bin/pmset", &["sleepnow"]),
                ("/usr/bin/osascript", &["-e", "tell app \"System Events\" to shut down"]),
            )
        } else {
            (("systemctl", &["suspend"]), ("systemctl", &["poweroff"]))
        };
        assert_eq!(power_command(WhenDone::Sleep), Some(sleep));
        assert_eq!(power_command(WhenDone::ShutDown), Some(shut_down));
        assert_eq!(power_command(WhenDone::QuitZendia), None);
        assert_eq!(wake_unit("q3"), "zendia-wake-q3");
        assert_eq!(wake_unit("a b/c"), "zendia-wake-a-b-c");
    }

    #[test]
    fn programs_run_without_a_shell() {
        assert!(run_program("/usr/bin/true", &["; rm -rf /".to_string()]).is_ok());
        assert!(run_program("/no/such/program", &[]).is_err());
    }

    #[test]
    fn freedesktop_color_scheme_maps_portal_values() {
        assert_eq!(freedesktop_color_scheme_prefers_dark(0), None);
        assert_eq!(freedesktop_color_scheme_prefers_dark(1), Some(true));
        assert_eq!(freedesktop_color_scheme_prefers_dark(2), Some(false));
        assert_eq!(freedesktop_color_scheme_prefers_dark(3), None);
        assert_eq!(freedesktop_color_scheme_prefers_dark(u32::MAX), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_prefers_dark_unwraps_nested_variants() {
        use zbus::zvariant::Value;

        assert_eq!(portal_prefers_dark(&Value::U32(0)), None);
        assert_eq!(portal_prefers_dark(&Value::U32(1)), Some(true));
        assert_eq!(portal_prefers_dark(&Value::U32(2)), Some(false));
        assert_eq!(portal_prefers_dark(&Value::Value(Box::new(Value::U32(1)))), Some(true));
        assert_eq!(portal_prefers_dark(&Value::Value(Box::new(Value::U32(2)))), Some(false));
        assert_eq!(portal_prefers_dark(&Value::from("dark")), None);
    }
}
