// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The desktop around the browser, for downloads: notifications, the "finished" sound, overall progress on the
//! taskbar or dock, running a program, sleep, hibernate and shut down, and timers that wake the computer. Linux talks
//! to the session bus and systemd; elsewhere these say they are not available.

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
    #[cfg(not(target_os = "linux"))]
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
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{program}: {e}"))
}

/// Overall progress on the dock or taskbar (Unity LauncherEntry, which KDE, Dash to Dock and Plank read).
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
    #[cfg(not(target_os = "linux"))]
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
            WhenDone::ShutDown => Some((
                "/usr/bin/osascript",
                &["-e", "tell app \"System Events\" to shut down"],
            )),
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

/// Asks the system to sleep, hibernate or shut down (logind, as the signed-in person may).
pub fn power_action(action: WhenDone) -> Result<(), String> {
    let (program, args) = power_command(action).ok_or("not a system action")?;
    let status = std::process::Command::new(program)
        .args(args)
        .status()
        .map_err(|e| e.to_string())?;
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

/// Sets (or with `None` removes) a timer that wakes the computer for a queue's start. A user timer may wake the
/// system only when the person may set the wake alarm; otherwise the error says what to run.
pub fn schedule_wake(queue_id: &str, at_unix: Option<u64>) -> Result<String, String> {
    let unit = wake_unit(queue_id);
    let _ = std::process::Command::new("systemctl")
        .args(["--user", "stop", &format!("{unit}.timer")])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let Some(at) = at_unix else {
        return Ok("The wake timer was removed".to_string());
    };
    let when = on_calendar(at);
    let output = std::process::Command::new("systemd-run")
        .args([
            "--user",
            &format!("--unit={unit}"),
            &format!("--on-calendar={when}"),
            "--timer-property=WakeSystem=yes",
            "--timer-property=AccuracySec=1s",
            "/bin/true",
        ])
        .output()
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

/// Formats a macOS `dict://` URL for looking up `term` in Dictionary.app.
pub fn format_dictionary_lookup_url(term: &str) -> Option<String> {
    let trimmed = term.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut encoded = String::with_capacity(trimmed.len() + 7);
    encoded.push_str("dict://");
    for byte in trimmed.as_bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.' | b'~');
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
        assert_eq!(power_command(WhenDone::Sleep), Some(("systemctl", &["suspend"][..])));
        assert_eq!(
            power_command(WhenDone::ShutDown),
            Some(("systemctl", &["poweroff"][..]))
        );
        assert_eq!(power_command(WhenDone::QuitZendia), None);
        assert_eq!(wake_unit("q3"), "zendia-wake-q3");
        assert_eq!(wake_unit("a b/c"), "zendia-wake-a-b-c");
    }

    #[test]
    fn programs_run_without_a_shell() {
        assert!(run_program("/usr/bin/true", &["; rm -rf /".to_string()]).is_ok());
        assert!(run_program("/no/such/program", &[]).is_err());
    }
}
