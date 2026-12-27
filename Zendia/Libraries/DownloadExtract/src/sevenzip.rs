// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! 7z, RAR and anything else the in-process readers do not take, through an installed 7-Zip run as a program.
//!
//! The archive is listed first and every name checked, then extracted into the writer's staging folder, after which
//! any link 7-Zip made is removed. The program runs with no shell, a fixed locale and no input.

use crate::names::safe_relative;
use crate::writer::SafeWriter;
use crate::{ExtractError, ExtractReport, Progress};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The 7-Zip programs looked for, best first.
pub const PROGRAMS: [&str; 3] = ["7zz", "7z", "7za"];

/// Finds 7-Zip: `explicit` when given and present, else the first of [`PROGRAMS`] on `PATH`.
pub fn find(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = explicit
        && p.is_file()
    {
        return Some(p.to_path_buf());
    }
    let path = std::env::var_os("PATH")?;
    for program in PROGRAMS {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(program);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// One entry from a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub encrypted: bool,
}

/// Parses `7z l -slt`: the blocks after the `----------` line, one `Key = value` per line.
pub fn parse_listing(text: &str) -> Vec<Listed> {
    let mut out = Vec::new();
    let mut started = false;
    let mut current: Option<Listed> = None;
    for line in text.lines() {
        if line.starts_with("----------") {
            started = true;
            continue;
        }
        if !started {
            continue;
        }
        if let Some(path) = line.strip_prefix("Path = ") {
            if let Some(done) = current.take() {
                out.push(done);
            }
            current = Some(Listed {
                path: path.to_string(),
                size: 0,
                is_dir: false,
                encrypted: false,
            });
        } else if let Some(c) = current.as_mut() {
            if let Some(v) = line.strip_prefix("Size = ") {
                c.size = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("Folder = ") {
                c.is_dir = v.trim() == "+";
            } else if let Some(v) = line.strip_prefix("Attributes = ") {
                c.is_dir |= v.starts_with('D');
            } else if let Some(v) = line.strip_prefix("Encrypted = ") {
                c.encrypted = v.trim() == "+";
            }
        }
    }
    if let Some(done) = current {
        out.push(done);
    }
    out
}

fn base_command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.env("LC_ALL", "C").env("LANG", "C").stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// What a finished 7-Zip run said.
struct RunOutput {
    ok: bool,
    text: String,
}

/// Runs 7-Zip, feeding progress percentages to `on_percent` and killing it when `cancel` is set.
fn run(mut command: Command, cancel: &AtomicBool, on_percent: &mut dyn FnMut(u8)) -> Result<RunOutput, ExtractError> {
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| ExtractError::io("start 7-Zip", e))?;
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        s
    });
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    let out_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match stdout.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut text = Vec::new();
    let status = loop {
        while let Ok(chunk) = rx.try_recv() {
            for token in String::from_utf8_lossy(&chunk).split(['\r', '\n', '\u{8}', ' ']) {
                if let Some(p) = token.strip_suffix('%').and_then(|n| n.parse::<u8>().ok()) {
                    on_percent(p.min(100));
                }
            }
            text.extend(chunk);
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ExtractError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(ExtractError::io("wait for 7-Zip", e)),
        }
    };
    let _ = out_thread.join();
    while let Ok(chunk) = rx.try_recv() {
        text.extend(chunk);
    }
    let mut all = String::from_utf8_lossy(&text).into_owned();
    all.push_str(&err_thread.join().unwrap_or_default());
    Ok(RunOutput {
        ok: status.success(),
        text: all,
    })
}

fn password_arg(password: Option<&str>) -> String {
    // Always pass one, even empty, so that 7-Zip never stops to ask.
    format!("-p{}", password.unwrap_or(""))
}

fn classify_failure(text: &str, password: Option<&str>) -> ExtractError {
    let lower = text.to_ascii_lowercase();
    if lower.contains("wrong password") || lower.contains("can not open encrypted archive") {
        return if password.is_some_and(|p| !p.is_empty()) {
            ExtractError::WrongPassword
        } else {
            ExtractError::NeedPassword
        };
    }
    if lower.contains("missing volume") || lower.contains("unexpected end of archive") {
        return ExtractError::Damaged("a part of the archive is missing or cut short".into());
    }
    if lower.contains("crc failed") || lower.contains("data error") || lower.contains("headers error") {
        return ExtractError::Damaged(last_error_line(text));
    }
    if lower.contains("is not archive") || lower.contains("cannot open the file as archive") {
        return ExtractError::Damaged("7-Zip does not recognise the archive".into());
    }
    ExtractError::Damaged(last_error_line(text))
}

fn last_error_line(text: &str) -> String {
    text.lines()
        .rev()
        .find(|l| l.contains("ERROR") || l.contains("Error"))
        .unwrap_or("7-Zip failed")
        .trim()
        .chars()
        .take(300)
        .collect()
}

/// Lists an archive.
pub fn list(program: &Path, archive: &Path, password: Option<&str>) -> Result<Vec<Listed>, ExtractError> {
    let mut c = base_command(program);
    c.arg("l")
        .arg("-slt")
        .arg(password_arg(password))
        .arg("--")
        .arg(archive);
    let out = run(c, &AtomicBool::new(false), &mut |_| {})?;
    if !out.ok {
        return Err(classify_failure(&out.text, password));
    }
    Ok(parse_listing(&out.text))
}

/// Tests an archive with `7z t`.
pub fn test(program: &Path, archive: &Path, password: Option<&str>, cancel: &AtomicBool) -> Result<(), ExtractError> {
    let mut c = base_command(program);
    c.arg("t").arg("-bd").arg(password_arg(password)).arg("--").arg(archive);
    let out = run(c, cancel, &mut |_| {})?;
    if out.ok {
        Ok(())
    } else {
        Err(classify_failure(&out.text, password))
    }
}

/// Finds which password opens the archive, testing it with each in turn.
pub fn find_password(
    program: &Path,
    archive: &Path,
    passwords: &[String],
    cancel: &AtomicBool,
) -> Result<Option<String>, ExtractError> {
    match list(program, archive, None) {
        Ok(entries) if !entries.iter().any(|e| e.encrypted) => return Ok(None),
        Ok(_) | Err(ExtractError::NeedPassword) => {}
        Err(e) => return Err(e),
    }
    for p in passwords {
        match test(program, archive, Some(p), cancel) {
            Ok(()) => return Ok(Some(p.clone())),
            Err(ExtractError::WrongPassword | ExtractError::NeedPassword) => continue,
            Err(e) => return Err(e),
        }
    }
    Err(if passwords.is_empty() {
        ExtractError::NeedPassword
    } else {
        ExtractError::WrongPassword
    })
}

/// Extracts `archive` (for a split set, its first volume) into `writer`'s staging folder.
pub fn extract(
    program: &Path,
    archive: &Path,
    writer: &mut SafeWriter,
    passwords: &[String],
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ExtractReport, ExtractError> {
    let password = find_password(program, archive, passwords, cancel)?;
    let listing = list(program, archive, password.as_deref())?;
    for entry in &listing {
        safe_relative(&entry.path)?;
    }
    let declared_files = listing.iter().filter(|e| !e.is_dir).count() as u64;
    if declared_files > writer.max_files() {
        return Err(ExtractError::TooLarge(format!(
            "more than {} files",
            writer.max_files()
        )));
    }
    let total = listing.iter().fold(0u64, |acc, e| acc.saturating_add(e.size));
    if total > writer.limit() {
        return Err(ExtractError::TooLarge(format!(
            "the files would take more than {} bytes",
            writer.limit()
        )));
    }
    let mut c = base_command(program);
    c.arg("x")
        .arg("-y")
        .arg("-bd")
        .arg("-bsp1")
        .arg(format!("-o{}", writer.staging().display()))
        .arg(password_arg(password.as_deref()))
        .arg("--")
        .arg(archive);
    let name = archive
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let out = run(c, cancel, &mut |pct| {
        let done = ((u128::from(total) * u128::from(pct)) / 100) as u64;
        progress(Progress {
            done_bytes: done,
            total_bytes: Some(total),
            current: name.clone(),
        })
    })?;
    if !out.ok {
        return Err(classify_failure(&out.text, password.as_deref()));
    }
    writer.remove_links()?;
    let (actual_files, actual_bytes) = writer.check_staging_usage()?;
    Ok(ExtractReport {
        files: actual_files,
        bytes: actual_bytes,
        password,
        ..ExtractReport::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_gives_paths_sizes_and_folders() {
        let text = "\
7-Zip 24.08 (x64)

Listing archive: x.7z

--
Path = x.7z
Type = 7z

----------
Path = docs
Size = 0
Folder = +
Attributes = D_ drwxr-xr-x

Path = docs/readme.txt
Size = 120
Folder = -
Encrypted = +
Attributes = A_ -rw-r--r--
";
        let l = parse_listing(text);
        assert_eq!(l.len(), 2);
        assert!(l[0].is_dir && !l[1].is_dir);
        assert_eq!(
            (l[1].path.as_str(), l[1].size, l[1].encrypted),
            ("docs/readme.txt", 120, true)
        );
    }

    #[test]
    fn failures_are_told_apart() {
        assert!(matches!(
            classify_failure("ERROR: Wrong password : a.txt", Some("x")),
            ExtractError::WrongPassword
        ));
        assert!(matches!(
            classify_failure("Can not open encrypted archive. Wrong password?", None),
            ExtractError::NeedPassword
        ));
        assert!(matches!(
            classify_failure("ERROR: Missing volume : a.7z.002", None),
            ExtractError::Damaged(_)
        ));
    }

    /// Runs only where 7-Zip is installed.
    #[test]
    fn a_real_7z_round_trip_when_7zip_is_installed() {
        let Some(program) = find(None) else {
            eprintln!("7-Zip is not installed; skipping");
            return;
        };
        let dir = crate::test_dir::TestDir::new("7z");
        std::fs::create_dir_all(dir.path().join("src/sub")).unwrap();
        std::fs::write(dir.path().join("src/sub/a.txt"), b"alpha").unwrap();
        let archive = dir.path().join("x.7z");
        let status = Command::new(&program)
            .current_dir(dir.path().join("src"))
            .args(["a", "-pkey", "-mhe=on"])
            .arg(&archive)
            .arg("sub")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let cancel = AtomicBool::new(false);
        let out = dir.path().join("out");
        let mut w = SafeWriter::new(&out, u64::MAX, 10).unwrap();
        assert!(matches!(
            extract(&program, &archive, &mut w, &[], &cancel, &mut |_| {}),
            Err(ExtractError::NeedPassword)
        ));
        let r = extract(
            &program,
            &archive,
            &mut w,
            &["no".into(), "key".into()],
            &cancel,
            &mut |_| {},
        )
        .unwrap();
        assert_eq!(r.password.as_deref(), Some("key"));
        w.finish().unwrap();
        assert_eq!(std::fs::read(out.join("sub/a.txt")).unwrap(), b"alpha");
    }
}
