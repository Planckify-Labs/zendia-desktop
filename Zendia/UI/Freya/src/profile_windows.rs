/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Going to another profile's browser, and closing it (`Documentation/Profiles.md`). Each profile's browser is a
//! process of its own, so this starts one: it becomes that browser, or finds it running and has it show itself.

use crate::single_instance::RunningUi;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;
use zendia_browser_core::profiles::ZENDIA_SUBDIR;
use zendia_browser_core::stub::show_address;

/// How long to wait for the token that lets the other window come forward. Only Wayland gives one.
const TOKEN_TIMEOUT: Duration = Duration::from_millis(400);

/// Opens the profile in `root`, or brings its window forward. `token` is on its way for the press that asked for it.
pub fn go_to(root: PathBuf, token: Receiver<String>) {
    let _ = std::thread::Builder::new()
        .name("zendia-profile".into())
        .spawn(move || {
            let token = token.recv_timeout(TOKEN_TIMEOUT).ok();
            let is_open = RunningUi::find(&root.join(ZENDIA_SUBDIR)).is_some();
            if let Err(error) = start(&root, is_open, token.as_deref()) {
                eprintln!("zendia: could not open the profile in {}: {error}", root.display());
            }
        });
}

fn start(root: &Path, is_open: bool, token: Option<&str>) -> std::io::Result<()> {
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command
        .arg("--profile-path")
        .arg(root)
        .arg("--skip-profile-picker")
        .stdin(std::process::Stdio::null())
        .env_remove("ZENDIA_RESTORE_SESSION_ONCE")
        .env_remove("DESKTOP_STARTUP_ID")
        .env_remove("XDG_ACTIVATION_TOKEN");
    if is_open {
        command.arg(show_address(token));
    } else if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    #[cfg(unix)]
    {
        // What a terminal sends to this browser, such as Ctrl+C, is not for the other one.
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
    }
    // NB: Somebody has to take note when it ends, or its process stays around for as long as ours.
    command.spawn()?.wait().map(|_| ())
}

/// Closes the browser that has the profile in `zendia_dir`, without asking about anything: the profile is about to be
/// deleted. Returns whether nobody has the profile any more. This waits, so it isn't for the UI thread.
pub fn close(zendia_dir: &Path) -> bool {
    RunningUi::find(zendia_dir).is_none_or(|running| running.close())
}
