/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The performance log: with `ZENDIA_PERF_LOG=<file>` set, start-up marks, frame timings, key times and page frames go
//! to that file, one JSON object a line. `Zendia/Tests/Performance` reads it; `Zendia/Documentation/Performance.md`
//! says what is measured.
//!
//! Times (`t`) are nanoseconds of the system's monotonic clock on Unix, so that a harness can compare them with its own
//! (Python's `time.monotonic_ns`). Keys are logged as "a key", never which one. Without the variable nothing is
//! registered and [`mark`] and [`page_frame`] return at once.

use freya_winit::plugins::{FreyaPlugin, PluginEvent, PluginHandle};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The UI thread doing one thing for longer than this is logged on its own: nothing on screen can answer meanwhile.
const STALL_US: u64 = 50_000;

static LOG: OnceLock<Option<Mutex<File>>> = OnceLock::new();

fn log() -> Option<&'static Mutex<File>> {
    LOG.get_or_init(|| {
        let path = std::env::var_os("ZENDIA_PERF_LOG").filter(|path| !path.is_empty())?;
        match File::options().create(true).append(true).open(&path) {
            Ok(file) => Some(Mutex::new(file)),
            Err(error) => {
                eprintln!("zendia: cannot open the performance log {}: {error}", path.display());
                None
            }
        }
    })
    .as_ref()
}

/// Whether a performance log was asked for.
pub fn enabled() -> bool {
    log().is_some()
}

#[cfg(unix)]
fn now_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a valid timespec to write to, and every Unix has CLOCK_MONOTONIC.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

#[cfg(not(unix))]
fn now_ns() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

fn write(line: serde_json::Value) {
    if let Some(log) = log() {
        let mut file = log.lock().unwrap_or_else(|error| error.into_inner());
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// Logs that start-up or shutdown got to `name`.
pub fn mark(name: &str) {
    if enabled() {
        write(serde_json::json!({ "e": "mark", "t": now_ns(), "name": name }));
    }
}

/// Logs that a page's new frame reached the UI. The window that shows it draws next.
pub fn page_frame(view_id: u64, first: bool) {
    if enabled() {
        write(serde_json::json!({ "e": "page_frame", "t": now_ns(), "view": view_id, "first": first }));
    }
}

/// What the UI thread did for one window since that window's last frame, in microseconds.
#[derive(Default)]
struct FrameParts {
    tasks: u64,
    tree: u64,
    layout: u64,
    wait: u64,
    render: u64,
    present: u64,
}

/// Logs a line for each frame a window presents.
#[derive(Default)]
pub struct PerfPlugin {
    parts: HashMap<u64, FrameParts>,
    started: Option<Instant>,
}

impl PerfPlugin {
    fn start(&mut self) {
        self.started = Some(Instant::now());
    }

    /// Microseconds since the last [`Self::start`], and starts again.
    fn lap(&mut self, what: &str) -> u64 {
        let now = Instant::now();
        let elapsed = self
            .started
            .replace(now)
            .map_or(0, |started| now.duration_since(started).as_micros() as u64);
        if elapsed >= STALL_US {
            write(serde_json::json!({ "e": "stall", "t": now_ns(), "what": what, "us": elapsed }));
        }
        elapsed
    }

    fn parts(&mut self, window: u64) -> &mut FrameParts {
        self.parts.entry(window).or_default()
    }
}

impl FreyaPlugin for PerfPlugin {
    fn plugin_id(&self) -> &'static str {
        "zendia-perf"
    }

    fn on_event(&mut self, event: &mut PluginEvent, _handle: PluginHandle) {
        match event {
            PluginEvent::WindowCreated {
                window,
                graphics_driver,
                gpu_name,
                ..
            } => write(serde_json::json!({
                "e": "window", "t": now_ns(), "w": u64::from(window.id()), "driver": *graphics_driver, "gpu": *gpu_name,
            })),
            PluginEvent::WindowClosed { window, .. } => {
                let id = u64::from(window.id());
                self.parts.remove(&id);
                write(serde_json::json!({ "e": "window_closed", "t": now_ns(), "w": id }));
            }
            PluginEvent::KeyboardInput { is_pressed: true, .. } => {
                write(serde_json::json!({ "e": "key", "t": now_ns() }));
            }
            PluginEvent::StartedPollingTasks { .. }
            | PluginEvent::StartedUpdatingTree { .. }
            | PluginEvent::StartedMeasuringLayout { .. } => self.start(),
            PluginEvent::FinishedPollingTasks { window } => {
                let elapsed = self.lap("tasks");
                self.parts(u64::from(window.id())).tasks += elapsed;
            }
            PluginEvent::FinishedUpdatingTree { window, .. } => {
                let elapsed = self.lap("tree");
                self.parts(u64::from(window.id())).tree += elapsed;
            }
            PluginEvent::FinishedMeasuringLayout { window, .. } => {
                let elapsed = self.lap("layout");
                self.parts(u64::from(window.id())).layout += elapsed;
            }
            // NB: From the end of layout to here the driver waits for a free swapchain image: a GPU that is behind, or
            //     the display's pace, not work of ours.
            PluginEvent::BeforeRender { window, .. } => {
                let elapsed = self.lap("wait");
                self.parts(u64::from(window.id())).wait += elapsed;
            }
            PluginEvent::AfterRender { window, .. } => {
                let elapsed = self.lap("render");
                self.parts(u64::from(window.id())).render += elapsed;
            }
            PluginEvent::AfterPresenting { window, .. } => {
                let id = u64::from(window.id());
                let elapsed = self.lap("present");
                self.parts(id).present += elapsed;
                let parts = std::mem::take(self.parts(id));
                write(serde_json::json!({
                    "e": "frame", "t": now_ns(), "w": id, "tasks": parts.tasks, "tree": parts.tree,
                    "layout": parts.layout, "wait": parts.wait, "render": parts.render, "present": parts.present,
                }));
            }
            _ => {}
        }
    }
}
