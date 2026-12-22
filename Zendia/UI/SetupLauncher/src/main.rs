/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The file people download and open. It needs nothing but Windows itself: it puts the setup program and the libraries
//! that program needs in a folder of their own, runs it from there, and clears up after it.
//!
//! If the setup's window can't be shown on this PC, the package's own plain wizard is, so Zendia can still be installed.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use zendia_setup_launcher::{Archive, ArchiveError, Part, SETUP_PROGRAM, status};

fn main() {
    std::process::exit(run().unwrap_or_else(|error| {
        tell(match error {
            ArchiveError::Empty | ArchiveError::Damaged => {
                "Part of this download is missing. Download Zendia again, then open the new file.".into()
            }
            error => format!("Zendia Setup could not start.\n\n{error}"),
        });
        status::FAILED
    }));
}

/// A folder of this run's own, gone again with it.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        let name = format!("ZendiaSetup-{}-{}", std::process::id(), now.as_nanos());
        let path = std::env::temp_dir().join(name);
        // NB: This fails if there is such a folder, so nobody can have put anything in it.
        std::fs::create_dir(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // The setup's libraries may still be on their way out.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

fn run() -> Result<i32, ArchiveError> {
    let program = std::env::current_exe()?;
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let archive = Archive::open(&program)?;
    let folder = Folder::new()?;
    for entry in archive.of(Part::Setup) {
        archive.extract(entry, &folder.0, |_| true)?;
    }
    let ended = Command::new(folder.0.join(SETUP_PROGRAM))
        .arg("--from")
        .arg(&program)
        .args(&arguments)
        .current_dir(&folder.0)
        .status();
    let quiet = arguments.iter().any(|argument| argument == "--quiet");
    match ended.map(|ended| ended.code()) {
        Ok(Some(code @ (status::DONE | status::CLOSED | status::FAILED))) => Ok(code),
        Ok(code) if quiet => Ok(code.unwrap_or(status::FAILED)),
        Err(error) if quiet => Err(error.into()),
        _ => plain_wizard(&archive, &folder.0),
    }
}

/// The wizard the package has of its own.
fn plain_wizard(archive: &Archive, folder: &Path) -> Result<i32, ArchiveError> {
    let entry = archive.of(Part::Package).next().ok_or(ArchiveError::Empty)?;
    let package = folder.join(&entry.name);
    if !package.is_file() {
        archive.extract(entry, folder, |_| true)?;
    }
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let ended = Command::new(windows.join("System32").join("msiexec.exe"))
        .arg("/i")
        .arg(package)
        .current_dir(folder)
        .status()?;
    Ok(ended.code().unwrap_or(status::FAILED))
}

#[cfg(windows)]
fn tell(message: String) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (message, title) = (wide(&message), wide("Zendia Setup"));
    // SAFETY: Both texts end with a zero and outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn tell(message: String) {
    eprintln!("zendia-setup: {message}");
}
