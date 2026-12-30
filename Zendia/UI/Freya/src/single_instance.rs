/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Whether the Zendia that already has a profile still answers.
//!
//! A launch on a profile that is in use hands what it was asked to open to the Hub that is running, which passes it on
//! to its UI and does not wait. When that UI is stuck, the launch ends as if all went well, and nothing appears. So the
//! UI leaves a sign in the profile's folder when it takes a launch, and the launch looks for that sign.
//!
//! - `ui.lock` is locked for as long as the UI process lives, and its modification time is when the UI last took a
//!   launch. Setting that time works on a full disk too, where writing to a file does not.
//! - `ui.processes` has the PIDs of the UI and of its Hub.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime};

const LOCK_FILE: &str = "ui.lock";
const PROCESSES_FILE: &str = "ui.processes";

/// How long a running UI gets to take a launch.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a UI may take to start, during which it takes no launch yet.
const STARTUP_TIME: Duration = Duration::from_secs(30);
/// How long a process that was told to end gets to do so.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

static CLAIM: OnceLock<File> = OnceLock::new();

/// Marks this process as the UI of the profile in `directory`.
pub fn claim(directory: &Path, hub_pid: u32) {
    let directory = directory.to_path_buf();
    // NB: The UI that had the profile before us may still be ending, and a launch may be looking at the lock.
    let _ = std::thread::Builder::new()
        .name("zendia-ui-lock".into())
        .spawn(move || {
            let _ = std::fs::create_dir_all(&directory);
            let Ok(file) = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(directory.join(LOCK_FILE))
            else {
                return;
            };
            let processes = format!("{} {hub_pid}", std::process::id());
            if file.lock().is_ok() && std::fs::write(directory.join(PROCESSES_FILE), processes).is_ok() {
                let _ = CLAIM.set(file);
                took_launch();
            }
        });
}

/// Leaves the sign that the UI took what another launch handed over. Call this on the UI thread, whose health it shows.
pub fn took_launch() {
    if let Some(file) = CLAIM.get() {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// The UI process that has a profile.
pub struct RunningUi {
    lock: File,
    last_launch: Option<SystemTime>,
    started: SystemTime,
    ui_pid: u32,
    #[cfg_attr(windows, expect(dead_code))]
    hub_pid: u32,
}

impl RunningUi {
    /// Finds the UI of the profile in `directory`. There is none to speak of when no process has the lock, as with a
    /// version of Zendia from before the lock.
    pub fn find(directory: &Path) -> Option<Self> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.join(LOCK_FILE))
            .ok()?;
        let processes: PathBuf = directory.join(PROCESSES_FILE);
        let started = processes.metadata().ok()?.modified().ok()?;
        let (ui_pid, hub_pid) = parse_processes(&std::fs::read_to_string(&processes).ok()?)?;
        let last_launch = modified(&lock);
        let running = Self {
            lock,
            last_launch,
            started,
            ui_pid,
            hub_pid,
        };
        running.is_running().then_some(running)
    }

    pub fn is_running(&self) -> bool {
        match self.lock.try_lock() {
            Ok(()) => {
                let _ = self.lock.unlock();
                false
            }
            Err(TryLockError::WouldBlock) => true,
            Err(TryLockError::Error(_)) => false,
        }
    }

    /// Whether the UI took a launch since [`Self::find`].
    pub fn has_answered(&self) -> bool {
        modified(&self.lock) != self.last_launch
    }

    /// Waits for the UI to take a launch, or to end. Returns whether it did either.
    pub fn wait_for_answer(&self) -> bool {
        let age = self.started.elapsed().unwrap_or_default();
        wait_until(ANSWER_TIMEOUT.max(STARTUP_TIME.saturating_sub(age)), || {
            self.has_answered() || !self.is_running()
        })
    }

    /// Ends the UI, which is stuck, and its Hub, whose profile the next Hub can then take. Returns whether the UI is
    /// gone.
    pub fn end(&self) -> bool {
        // NB: This way the system keeps a report of where the UI was stuck.
        #[cfg(unix)]
        let ended = self.end_with(libc::SIGABRT);
        #[cfg(windows)]
        let ended = self.end_with(());
        ended
    }

    /// Ends the UI and its Hub, which are well. Returns whether the UI is gone.
    pub fn close(&self) -> bool {
        #[cfg(unix)]
        let ended = self.end_with(libc::SIGTERM);
        #[cfg(windows)]
        let ended = self.end_with(());
        ended
    }

    fn end_with(&self, #[cfg(unix)] first_signal: libc::c_int, #[cfg(windows)] _: ()) -> bool {
        #[cfg(unix)]
        {
            if is_zendia_ui(self.ui_pid) {
                // NB: A stopped process only gets to the signal once it continues.
                signal(self.ui_pid, first_signal);
                signal(self.ui_pid, libc::SIGCONT);
                if !wait_until(EXIT_TIMEOUT, || !self.is_running()) && is_zendia_ui(self.ui_pid) {
                    signal(self.ui_pid, libc::SIGKILL);
                }
            }
            let ended = wait_until(EXIT_TIMEOUT, || !self.is_running());
            // The Hub ends by itself once its UI is gone, unless it is stuck as well. A launch that reached it before
            // it is gone would hand over to it, and be lost.
            if ended && !wait_until(EXIT_TIMEOUT, || !is_hub(self.hub_pid)) {
                signal(self.hub_pid, libc::SIGKILL);
                wait_until(EXIT_TIMEOUT, || !is_hub(self.hub_pid));
            }
            ended
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            // The Hub is a child of the UI, so it ends with it.
            let _ = zendia_browser_core::bounded::output_within(
                std::process::Command::new("taskkill.exe")
                    .args(["/F", "/T", "/PID", &self.ui_pid.to_string()])
                    .creation_flags(CREATE_NO_WINDOW),
                EXIT_TIMEOUT,
            );
            wait_until(EXIT_TIMEOUT, || !self.is_running())
        }
    }
}

fn modified(file: &File) -> Option<SystemTime> {
    file.metadata().ok()?.modified().ok()
}

fn parse_processes(text: &str) -> Option<(u32, u32)> {
    let (ui, hub) = text.trim().split_once(' ')?;
    let (ui, hub): (u32, u32) = (ui.parse().ok()?, hub.parse().ok()?);
    let max_pid = i32::MAX as u32;
    (ui > 1 && hub > 1 && ui <= max_pid && hub <= max_pid).then_some((ui, hub))
}

fn wait_until(timeout: Duration, condition: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while !condition() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    true
}

#[cfg(unix)]
fn signal(pid: u32, signal: libc::c_int) {
    let Ok(pid) = i32::try_from(pid) else {
        return;
    };
    if pid <= 1 {
        return;
    }
    // SAFETY: kill() takes a validated positive pid > 1 so it never targets pid 0, -1, or process groups.
    unsafe {
        libc::kill(pid as libc::pid_t, signal);
    }
}

/// Verifies `pid` still belongs to a live Zendia UI process before signaling it, guarding against PID reuse or a
/// corrupted `zendia.processes` file.
#[cfg(unix)]
fn is_zendia_ui(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            let name = stat.split_once('(').map_or("", |(_, rest)| rest);
            let state = stat.rsplit_once(") ").map_or("", |(_, rest)| rest);
            let comm = name.split(')').next().unwrap_or("");
            (comm.eq_ignore_ascii_case("zendia") || comm.to_ascii_lowercase().starts_with("zendia-"))
                && !state.starts_with(['Z', 'X'])
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        pid > 1 && pid <= i32::MAX as u32
    }
}

/// Whether the process with this PID is a Hub that still runs. Its PID may have gone to some other process by now, which
/// is not ours to end, so this only says yes where we can tell.
#[cfg(unix)]
fn is_hub(pid: u32) -> bool {
    #[cfg(target_os = "linux")]
    {
        // The state follows the name, which is in parentheses. A process that has ended stays as a zombie until its
        // parent takes note.
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            let name = stat.split_once('(').map_or("", |(_, rest)| rest);
            let state = stat.rsplit_once(") ").map_or("", |(_, rest)| rest);
            (name.starts_with("ladybird-hub") || name.starts_with("Hub)")) && !state.starts_with(['Z', 'X'])
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("zendia-single-instance-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join(PROCESSES_FILE), "4000000 4000001").unwrap();
            Self(path)
        }

        fn lock_file(&self) -> File {
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(self.0.join(LOCK_FILE))
                .unwrap()
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_profile_that_nobody_has_has_no_running_ui() {
        let directory = TestDirectory::new("free");
        assert!(RunningUi::find(&directory.0).is_none());
        let _unlocked = directory.lock_file();
        assert!(RunningUi::find(&directory.0).is_none());
    }

    #[test]
    fn a_ui_answers_by_taking_a_launch() {
        let directory = TestDirectory::new("answers");
        let owner = directory.lock_file();
        owner.lock().unwrap();
        let running = RunningUi::find(&directory.0).unwrap();
        assert!(running.is_running());
        assert!(!running.has_answered());
        owner.set_modified(SystemTime::now() + Duration::from_secs(1)).unwrap();
        assert!(running.has_answered());
        assert!(running.wait_for_answer());
    }

    #[test]
    fn a_ui_that_ends_is_not_waited_for() {
        let directory = TestDirectory::new("ends");
        let owner = directory.lock_file();
        owner.lock().unwrap();
        let running = RunningUi::find(&directory.0).unwrap();
        drop(owner);
        assert!(!running.is_running());
        assert!(running.wait_for_answer());
    }

    #[test]
    fn processes_are_read_only_when_whole() {
        assert_eq!(parse_processes("12 34\n"), Some((12, 34)));
        assert_eq!(parse_processes("12"), None);
        assert_eq!(parse_processes(""), None);
        assert_eq!(parse_processes("0 34"), None);
        assert_eq!(parse_processes("-1 34"), None);
        assert_eq!(parse_processes("4294967295 34"), None);
        assert_eq!(parse_processes("12 2147483648"), None);
    }
}
