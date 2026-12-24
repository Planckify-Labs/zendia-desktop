/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Touchpad pinch on X11: winit reads no XInput 2.4 gestures, so a connection of its own finds Zendia's windows (by
//! `_NET_WM_PID`), selects their pinch gestures, and feeds them to the page gestures as the other platforms' pinches
//! are (`emit_pinch_gesture`). On Wayland, winit's own pinch handler does this.

#[cfg(target_os = "linux")]
mod linux {
    use crate::ui::page::gestures::{RawPinchGesture, emit_pinch_gesture};
    use freya::prelude::{CursorPoint, Modifiers, TouchPhase};
    use std::collections::HashSet;
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xinput::{self, ConnectionExt as _};
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, Window};

    fn fixed(value: i32) -> f64 {
        f64::from(value) / 65536.0
    }

    /// The top-level windows of this process.
    fn windows_of_this_process(connection: &impl Connection, root: Window, pid_atom: u32) -> Vec<Window> {
        let mut found = Vec::new();
        let Some(tree) = connection.query_tree(root).ok().and_then(|cookie| cookie.reply().ok()) else {
            return found;
        };
        for window in tree.children {
            let pid = connection
                .get_property(false, window, pid_atom, AtomEnum::CARDINAL, 0, 1)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .and_then(|reply| reply.value32().and_then(|mut values| values.next()));
            if pid == Some(std::process::id()) {
                found.push(window);
            }
        }
        found
    }

    /// Starts listening for pinches, on X11 only (no Wayland display).
    pub fn start() {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_none() {
            return;
        }
        std::thread::Builder::new()
            .name("zendia-x11-pinch".to_string())
            .spawn(|| {
                let Ok((connection, screen)) = x11rb::connect(None) else {
                    return;
                };
                // XInput 2.4 has the gesture events.
                let version = connection
                    .xinput_xi_query_version(2, 4)
                    .ok()
                    .and_then(|cookie| cookie.reply().ok());
                if !version.is_some_and(|v| (v.major_version, v.minor_version) >= (2, 4)) {
                    return;
                }
                let root = connection.setup().roots[screen].root;
                let Some(pid_atom) = connection
                    .intern_atom(false, b"_NET_WM_PID")
                    .ok()
                    .and_then(|cookie| cookie.reply().ok())
                    .map(|reply| reply.atom)
                else {
                    return;
                };
                // NB: x11rb's mask stops at the barrier events; XI 2.4's pinch events are 27 to 29
                //     (`GESTURE_PINCH_BEGIN_EVENT` and on).
                let mask = xinput::XIEventMask::from(
                    (1u32 << xinput::GESTURE_PINCH_BEGIN_EVENT)
                        | (1u32 << xinput::GESTURE_PINCH_UPDATE_EVENT)
                        | (1u32 << xinput::GESTURE_PINCH_END_EVENT),
                );
                let x11_fd = connection.stream().as_raw_fd();
                let mut selected: HashSet<Window> = HashSet::new();
                let mut last_scan = Instant::now() - Duration::from_secs(10);
                let mut last_scale = 1.0f64;
                loop {
                    // Windows open and close: they are looked for again now and then.
                    if last_scan.elapsed() > Duration::from_secs(2) {
                        last_scan = Instant::now();
                        for window in windows_of_this_process(&connection, root, pid_atom) {
                            if selected.insert(window) {
                                let _ = connection.xinput_xi_select_events(
                                    window,
                                    &[xinput::EventMask {
                                        deviceid: xinput::Device::ALL_MASTER.into(),
                                        mask: vec![mask],
                                    }],
                                );
                                let _ = connection.flush();
                            }
                        }
                    }
                    let event = match connection.poll_for_event() {
                        Ok(Some(event)) => event,
                        Ok(None) => {
                            let remaining_ms = Duration::from_secs(2)
                                .saturating_sub(last_scan.elapsed())
                                .as_millis()
                                .clamp(50, 2000) as libc::c_int;
                            let mut pfd = libc::pollfd {
                                fd: x11_fd,
                                events: libc::POLLIN,
                                revents: 0,
                            };
                            let res = unsafe { libc::poll(&mut pfd, 1, remaining_ms) };
                            if res < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                                return;
                            }
                            if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                                return;
                            }
                            continue;
                        }
                        Err(_) => return,
                    };
                    let (phase, event) = match event {
                        Event::XinputGesturePinchBegin(event) => (TouchPhase::Started, event),
                        Event::XinputGesturePinchUpdate(event) => (TouchPhase::Moved, event),
                        Event::XinputGesturePinchEnd(event) => {
                            let cancelled = u32::from(event.flags)
                                & u32::from(xinput::GesturePinchEventFlags::GESTURE_PINCH_CANCELLED)
                                != 0;
                            (
                                if cancelled {
                                    TouchPhase::Cancelled
                                } else {
                                    TouchPhase::Ended
                                },
                                event,
                            )
                        }
                        _ => continue,
                    };
                    // XI 2.4 reports cumulative scale since gesture begin; Ladybird's Compositor multiplies
                    // `old_scale * (1.0 + scale_delta)`, so compute the multiplicative step delta `(scale / prev) - 1.0`.
                    let scale = fixed(event.scale);
                    let delta = if phase == TouchPhase::Started {
                        last_scale = if scale > 0.0 { scale } else { 1.0 };
                        0.0
                    } else if scale > 0.0 && last_scale > 0.0 {
                        let step = (scale / last_scale) - 1.0;
                        last_scale = scale;
                        step
                    } else {
                        0.0
                    };
                    let mut modifiers = Modifiers::empty();
                    if event.mods.effective & u32::from(x11rb::protocol::xproto::ModMask::SHIFT) != 0 {
                        modifiers |= Modifiers::SHIFT;
                    }
                    if event.mods.effective & u32::from(x11rb::protocol::xproto::ModMask::CONTROL) != 0 {
                        modifiers |= Modifiers::CONTROL;
                    }
                    emit_pinch_gesture(RawPinchGesture {
                        delta,
                        phase,
                        cursor: CursorPoint::new(fixed(event.event_x), fixed(event.event_y)),
                        cursor_is_physical: true,
                        modifiers,
                    });
                }
            })
            .ok();
    }
}

#[cfg(target_os = "linux")]
pub use linux::start;

#[cfg(not(target_os = "linux"))]
pub fn start() {}
