// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The desktop around the browser, for downloads: notifications, the "finished" sound, overall progress on the
//! taskbar or dock, running a program, sleep, hibernate and shut down, and timers that wake the computer. Linux talks
//! to the session bus and systemd; elsewhere these say they are not available.

use crate::downloads::scheduler::{WhenDone, on_calendar};

/// The desktop entry docks know Zendia by.
pub const DESKTOP_ENTRY: &str = "zendia.desktop";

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
                &(format!("application://{DESKTOP_ENTRY}"), props),
            );
        }));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (progress, running);
}

/// The system command for a power action, or `None` for actions Zendia does itself.
pub fn power_command(action: WhenDone) -> Option<(&'static str, &'static [&'static str])> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
