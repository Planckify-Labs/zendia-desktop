/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Idle time and the lock on Windows; see `idle.rs`.

use super::{IdleSource, Wake};
use std::sync::mpsc::Sender;
use std::time::Duration;
use windows_sys::Win32::System::StationsAndDesktops::{CloseDesktop, DESKTOP_SWITCHDESKTOP, OpenInputDesktop};
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

pub(super) fn source(_nudge: Sender<Wake>) -> Option<Box<dyn IdleSource>> {
    Some(Box::new(WindowsSource))
}

struct WindowsSource;

impl IdleSource for WindowsSource {
    fn idle(&mut self) -> Duration {
        let mut info = LASTINPUTINFO {
            cbSize: size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        // SAFETY: `info` is a valid LASTINPUTINFO with its size set.
        if unsafe { GetLastInputInfo(&mut info) } == 0 {
            return Duration::ZERO;
        }
        // SAFETY: No preconditions. Both counts wrap after 49 days, and so does their difference.
        let now = unsafe { GetTickCount() };
        Duration::from_millis(now.wrapping_sub(info.dwTime).into())
    }

    fn locked(&mut self) -> bool {
        // The input goes to the lock screen's desktop, which a program can't open.
        // SAFETY: A desktop that was opened is closed again.
        unsafe {
            let desktop = OpenInputDesktop(0, 0, DESKTOP_SWITCHDESKTOP);
            if desktop.is_null() {
                return true;
            }
            CloseDesktop(desktop);
        }
        false
    }

    fn tells(&self) -> bool {
        false
    }

    /// Locking is input, so the idle time alone would not show it for a while.
    fn longest_wait(&self) -> Option<Duration> {
        Some(Duration::from_secs(5))
    }
}
