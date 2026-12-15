// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! Running a helper: in its own process group, in a work folder that is also its TEMP, with no input, its output
//! read line by line, and killed (with everything it started) when cancelled.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How a run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunEnd {
    pub success: bool,
    pub code: Option<i32>,
    /// The last lines of its error output, for the details popover.
    pub stderr_tail: Vec<String>,
    pub cancelled: bool,
}

/// A program to run.
pub struct Run {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub work_dir: PathBuf,
    pub env: Vec<(String, String)>,
}

impl Run {
    pub fn new(program: &Path, args: Vec<String>, work_dir: &Path) -> Self {
        Self {
            program: program.to_path_buf(),
            args,
            work_dir: work_dir.to_path_buf(),
            env: Vec::new(),
        }
    }

    /// Runs it, handing each line of standard output to `on_line` (and of standard error to `on_err`).
    pub fn run(
        self,
        cancel: &Arc<AtomicBool>,
        mut on_line: impl FnMut(&str),
        mut on_err: impl FnMut(&str) + Send + 'static,
    ) -> std::io::Result<RunEnd> {
        std::fs::create_dir_all(&self.work_dir).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("making the work folder {}: {e}", self.work_dir.display()),
            )
        })?;
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args)
            .current_dir(&self.work_dir)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("TMP", &self.work_dir)
            .env("TEMP", &self.work_dir)
            .env("TMPDIR", &self.work_dir)
            .env("PYTHONIOENCODING", "utf-8");
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| std::io::Error::new(e.kind(), format!("running {}: {e}", self.program.display())))?;
        let pid = child.id();
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let tail = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let tail2 = Arc::clone(&tail);
        let err_thread = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                on_err(&line);
                let mut t = tail2.lock().unwrap_or_else(|e| e.into_inner());
                t.push(line);
                if t.len() > 40 {
                    t.remove(0);
                }
            }
        });
        // A watcher kills the group when cancelled; the reader below ends when the pipe closes.
        let done = Arc::new(AtomicBool::new(false));
        let (cancel2, done2) = (Arc::clone(cancel), Arc::clone(&done));
        let watcher = std::thread::spawn(move || {
            while !done2.load(Ordering::Relaxed) {
                if cancel2.load(Ordering::Relaxed) {
                    kill_group(pid);
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        });
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            on_line(&line);
        }
        let status = child.wait()?;
        done.store(true, Ordering::Relaxed);
        let cancelled = watcher.join().unwrap_or(false) || cancel.load(Ordering::Relaxed);
        let _ = err_thread.join();
        let stderr_tail = std::mem::take(&mut *tail.lock().unwrap_or_else(|e| e.into_inner()));
        Ok(RunEnd {
            success: status.success() && !cancelled,
            code: status.code(),
            stderr_tail,
            cancelled,
        })
    }
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    // The child leads its own group: end everything it started (ffmpeg under yt-dlp, say).
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGTERM);
    }
    std::thread::sleep(Duration::from_millis(300));
    unsafe {
        libc::killpg(pid as libc::pid_t, libc::SIGKILL);
    }
}

#[cfg(windows)]
fn kill_group(pid: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(not(any(unix, windows)))]
fn kill_group(_pid: u32) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn lines_come_through_and_cancel_kills_the_group() {
        let dir = std::env::temp_dir().join(format!("zendia-runner-{}", std::process::id()));
        let cancel = Arc::new(AtomicBool::new(false));
        let mut lines = Vec::new();
        let end = Run::new(
            Path::new("/bin/sh"),
            vec!["-c".into(), "echo one; echo two; echo oops >&2; echo $TMPDIR".into()],
            &dir,
        )
        .run(&cancel, |l| lines.push(l.to_string()), |_| {})
        .unwrap();
        assert!(end.success);
        assert_eq!(&lines[..2], ["one", "two"]);
        assert_eq!(lines[2], dir.to_string_lossy());
        assert_eq!(end.stderr_tail, ["oops"]);

        let c2 = Arc::clone(&cancel);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c2.store(true, Ordering::Relaxed);
        });
        let started = std::time::Instant::now();
        // A grandchild sleeping keeps the pipe open unless the whole group is killed.
        let end = Run::new(
            Path::new("/bin/sh"),
            vec!["-c".into(), "sleep 30 & sleep 30; wait".into()],
            &dir,
        )
        .run(&cancel, |_| {}, |_| {})
        .unwrap();
        assert!(end.cancelled && !end.success);
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
