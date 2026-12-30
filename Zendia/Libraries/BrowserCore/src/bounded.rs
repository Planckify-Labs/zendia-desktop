/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Asking other programs and services with a limit on the wait. Much of this runs on the UI thread, where a program
//! that never answers would stop every window, and with them every later launch of the browser.

use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a service on the session bus gets to answer a call.
#[cfg(target_os = "linux")]
const BUS_ANSWER_TIMEOUT: Duration = Duration::from_secs(3);

/// A connection to the session bus whose calls give up on a service that does not answer.
#[cfg(target_os = "linux")]
pub(crate) fn session_bus() -> zbus::Result<zbus::blocking::Connection> {
    zbus::blocking::connection::Builder::session()?
        .method_timeout(BUS_ANSWER_TIMEOUT)
        .build()
}

/// A connection to the system bus whose calls give up on a service that does not answer.
#[cfg(target_os = "linux")]
pub(crate) fn system_bus() -> zbus::Result<zbus::blocking::Connection> {
    zbus::blocking::connection::Builder::system()?
        .method_timeout(BUS_ANSWER_TIMEOUT)
        .build()
}

/// A connection to an explicit D-Bus address whose calls give up on a service that does not answer.
#[cfg(target_os = "linux")]
pub(crate) fn bus_at(address: &str) -> zbus::Result<zbus::blocking::Connection> {
    zbus::blocking::connection::Builder::address(address)?
        .method_timeout(BUS_ANSWER_TIMEOUT)
        .build()
}

/// Whether a call on the session bus failed because the service did not answer.
#[cfg(target_os = "linux")]
pub(crate) fn bus_timed_out(error: &zbus::Error) -> bool {
    matches!(error, zbus::Error::InputOutput(error) if error.kind() == io::ErrorKind::TimedOut)
}

/// [`Command::output`] for a program that is ended when it takes longer than `limit`.
pub fn output_within(command: &mut Command, limit: Duration) -> io::Result<Output> {
    let deadline = Instant::now() + limit;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let stdout = read_in_background(child.stdout.take());
    let stderr = read_in_background(child.stderr.take());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the program did not answer"));
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    // NB: A program that it started may keep the pipes open for as long as it runs.
    let rest = |output: mpsc::Receiver<Vec<u8>>| {
        output
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap_or_default()
    };
    Ok(Output {
        status,
        stdout: rest(stdout),
        stderr: rest(stderr),
    })
}

fn read_in_background(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = sender.send(bytes);
    });
    receiver
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_answers_gives_its_output() {
        let output = output_within(
            Command::new("sh").args(["-c", "echo out; echo err >&2; exit 3"]),
            Duration::from_secs(10),
        )
        .unwrap();
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
        assert_eq!(output.status.code(), Some(3));
    }

    #[test]
    fn a_program_that_hangs_is_ended() {
        let started = Instant::now();
        let error = output_within(Command::new("sleep").arg("30"), Duration::from_millis(200)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
