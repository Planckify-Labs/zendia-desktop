/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What Zendia and its Windows setup (`UI/Setup`) say to each other.
//!
//! The setup ends by becoming Zendia's window. It starts Zendia with [`ENV`], which says where that window is to be.
//! Zendia opens there without showing (cloaked), says when it has drawn itself, and shows once the setup is in place. If
//! the setup ends or says nothing for a while, Zendia shows by itself.
//!
//! To replace Zendia's files, the setup has to close it. Zendia listens for that ([`listen_for_quit`]), so it can write
//! down its session first.

use std::sync::OnceLock;

pub const ENV: &str = "ZENDIA_SETUP_HANDOFF";

/// What a setup that opens Zendia tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handoff {
    /// The setup's process.
    pub setup: u32,
    /// Where Zendia's window is to be on the screen, px: left, top, width, height.
    pub area: [i32; 4],
}

/// The events they set, all of them named after the setup's process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// Zendia has drawn its window.
    Ready,
    /// The same, and it shows its first page.
    FirstPage,
    /// Zendia may show itself.
    Show,
}

impl Signal {
    pub fn event_name(self, setup: u32) -> String {
        let what = match self {
            Self::Ready => "Ready",
            Self::FirstPage => "FirstPage",
            Self::Show => "Show",
        };
        format!("Local\\ZendiaSetup-{setup}-{what}")
    }
}

/// The event that asks the Zendia of this process to quit.
pub fn quit_event_name(process: u32) -> String {
    format!("Local\\ZendiaQuit-{process}")
}

impl Handoff {
    pub fn to_env(&self) -> String {
        let [x, y, w, h] = self.area;
        format!("{} {x} {y} {w} {h}", self.setup)
    }

    pub fn from_env(text: &str) -> Option<Self> {
        let mut parts = text.split(' ');
        let setup = parts.next()?.parse().ok()?;
        let mut area = [0; 4];
        for number in &mut area {
            *number = parts.next()?.parse().ok()?;
        }
        let is_window = (200..=20_000).contains(&area[2]) && (200..=20_000).contains(&area[3]);
        (is_window && parts.next().is_none()).then_some(Self { setup, area })
    }
}

static HANDOFF: OnceLock<Option<Handoff>> = OnceLock::new();

/// Takes what the setup said out of the environment, so no program Zendia starts is told as well.
pub fn read_environment() {
    let Some(text) = std::env::var_os(ENV) else {
        return;
    };
    // SAFETY: `main` calls this before it starts a thread.
    unsafe { std::env::remove_var(ENV) };
    let handoff = Handoff::from_env(&text.to_string_lossy()).filter(|_| cfg!(windows));
    let _ = HANDOFF.set(handoff);
}

fn handoff() -> Option<&'static Handoff> {
    HANDOFF.get()?.as_ref()
}

/// Whether a setup waits for Zendia's window.
pub fn waits() -> bool {
    handoff().is_some()
}

/// Has the window open where the setup is, out of sight until it is told to show.
pub fn place(config: freya::prelude::WindowConfig) -> freya::prelude::WindowConfig {
    let Some(handoff) = handoff() else {
        return config;
    };
    use freya::winit::dpi::{PhysicalPosition, PhysicalSize};
    let [x, y, w, h] = handoff.area;
    config
        .with_window_attributes(move |attributes, _| attributes.with_position(PhysicalPosition::new(x, y)))
        .with_window_handle(move |window| {
            // On another screen it may have been given another size, and so another place.
            let _ = window.request_inner_size(PhysicalSize::new(w, h));
            window.set_outer_position(PhysicalPosition::new(x, y));
            #[cfg(windows)]
            if let Some(window) = freya_winit::backdrop::native_win32_hwnd(window) {
                windows::hide_until_shown(window, handoff.setup);
            }
        })
}

/// Tells the setup that the window is drawn, and whether it shows Zendia's first page.
pub fn tell_ready(first_page: bool) {
    let Some(handoff) = handoff() else {
        return;
    };
    let signal = if first_page { Signal::FirstPage } else { Signal::Ready };
    #[cfg(windows)]
    windows::set(&signal.event_name(handoff.setup));
    #[cfg(not(windows))]
    let _ = (handoff, signal);
}

/// Calls `quit` when a setup needs Zendia to be closed.
pub fn listen_for_quit(quit: impl FnOnce() + Send + 'static) {
    #[cfg(windows)]
    windows::listen_for_quit(quit);
    #[cfg(not(windows))]
    drop(quit);
}

#[cfg(windows)]
mod windows {
    use super::{Signal, quit_event_name};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
    use windows_sys::Win32::System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
        WaitForMultipleObjects, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    use windows_sys::core::BOOL;

    /// How long it stays out of sight at the most.
    const LONGEST: u32 = 15_000;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(Some(0)).collect()
    }

    fn cloak(window: isize, cloaked: bool) -> bool {
        let cloaked = BOOL::from(cloaked);
        // SAFETY: The value is as large as said. A window that is no more only makes the call fail.
        unsafe {
            DwmSetWindowAttribute(
                window as _,
                DWMWA_CLOAK as u32,
                (&raw const cloaked).cast(),
                size_of::<BOOL>() as u32,
            ) >= 0
        }
    }

    /// Hides `window` and shows it when the setup says so, when it has ended, or when neither happens for long.
    pub fn hide_until_shown(window: isize, setup: u32) {
        // SAFETY: The names end with a zero. The handles are closed by the thread that waits for them.
        let (show, process) = unsafe {
            let name = wide(&Signal::Show.event_name(setup));
            (
                CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) as isize,
                OpenProcess(PROCESS_SYNCHRONIZE, 0, setup) as isize,
            )
        };
        let close = move || {
            for handle in [show, process] {
                if handle != 0 {
                    // SAFETY: It is ours, and nobody uses it any more.
                    unsafe { CloseHandle(handle as HANDLE) };
                }
            }
        };
        if show == 0 || process == 0 || !cloak(window, true) {
            return close();
        }
        let waiting = std::thread::Builder::new()
            .name("zendia-setup-handoff".into())
            .spawn(move || {
                let handles = [show as HANDLE, process as HANDLE];
                // SAFETY: Both handles are open until `close`.
                unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, LONGEST) };
                close();
                cloak(window, false);
                // SAFETY: A window that is no more only makes the call fail.
                unsafe { SetForegroundWindow(window as _) };
            });
        if waiting.is_err() {
            cloak(window, false);
        }
    }

    pub fn set(name: &str) {
        let name = wide(name);
        // SAFETY: The name ends with a zero, and the handle is closed once.
        unsafe {
            let event = OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr());
            if !event.is_null() {
                SetEvent(event);
                CloseHandle(event);
            }
        }
    }

    pub fn listen_for_quit(quit: impl FnOnce() + Send + 'static) {
        let _ = std::thread::Builder::new()
            .name("zendia-quit-event".into())
            .spawn(move || {
                let name = wide(&quit_event_name(std::process::id()));
                // SAFETY: The name ends with a zero, and the event stays for as long as the process.
                let asked = unsafe {
                    let event = CreateEventW(std::ptr::null(), 1, 0, name.as_ptr());
                    !event.is_null() && WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0
                };
                if asked {
                    quit();
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_setup_says_is_understood() {
        let handoff = Handoff {
            setup: 4312,
            area: [-1200, 80, 1280, 860],
        };
        assert_eq!(Handoff::from_env(&handoff.to_env()), Some(handoff));
    }

    #[test]
    fn what_is_no_window_is_not() {
        for text in ["", "7", "7 0 0 1280", "7 0 0 0 0", "7 0 0 1280 860 1", "x 0 0 1280 860"] {
            assert_eq!(Handoff::from_env(text), None, "{text:?}");
        }
    }
}
