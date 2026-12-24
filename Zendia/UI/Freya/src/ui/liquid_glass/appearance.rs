/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! How glass should look for the person using it: the transparency setting Apple added after iOS and macOS 26
//! shipped (a slider from clear to fully tinted, with a less transparent default), the three accessibility settings
//! Apple's material follows on its own (Reduce Transparency, Increase Contrast, Reduce Motion), and whether the window
//! is focused, since glass recedes in a window that isn't.
//!
//! Provide it once near the root with [`use_provide_glass_appearance`]; every piece of glass reads it with
//! [`use_glass_appearance`], which also folds in the window's real focus. [`GlassAppearance::from_desktop`] reads what
//! the desktop says about contrast and motion.

use std::sync::Mutex;

use freya::prelude::*;

/// The person's glass settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassAppearance {
    /// Apple's transparency slider: 0 is the clearest glass (iOS 26's), 1 fully tinted.
    pub tinting: f32,
    /// User frost blur scale: `1.0` is the native Liquid Glass blur, `0.0` removes frost blur, up to `2.0`.
    pub blur_scale: f32,
    /// Frostier glass that hides more of what's behind it.
    pub reduce_transparency: bool,
    /// Glass turns mostly black or white, with a contrasting border; it also reduces transparency.
    pub increase_contrast: bool,
    /// No gel-like flex, overshoot or bending in: glass fades and moves plainly.
    pub reduce_motion: bool,
    /// Whether glass adapts to what's behind it: small glass flips light or dark, shadows rise over text. Off only to
    /// compare against fixed glass.
    pub adaptive: bool,
    /// Whether the window is focused. Glass in a window that isn't recedes. Combined with the window's real focus by
    /// [`use_glass_appearance`].
    pub window_focused: bool,
}

/// macOS 27's default: a little less transparent than iOS 26 shipped.
pub const DEFAULT_TINTING: f32 = 0.25;

impl Default for GlassAppearance {
    fn default() -> Self {
        Self {
            tinting: DEFAULT_TINTING,
            blur_scale: 1.0,
            reduce_transparency: false,
            increase_contrast: false,
            reduce_motion: false,
            adaptive: true,
            window_focused: true,
        }
    }
}

impl GlassAppearance {
    /// How tinted glass is once the accessibility settings are applied: Reduce Transparency, and Increase Contrast
    /// with it (as macOS turns it on), take it all the way.
    pub fn effective_tinting(&self) -> f32 {
        if self.reduce_transparency || self.increase_contrast {
            1.0
        } else {
            self.tinting.clamp(0.0, 1.0)
        }
    }

    /// Whether transparency is reduced, by its own setting or by Increase Contrast.
    pub fn reduces_transparency(&self) -> bool {
        self.reduce_transparency || self.increase_contrast
    }

    /// The settings the desktop states, over the defaults: high contrast from the freedesktop portal's
    /// `org.freedesktop.appearance contrast` (or GNOME's `high-contrast`), reduced motion from the portal's
    /// `reduced-motion` (or GNOME's `enable-animations`, or KDE's animation speed). Blocks for at most about a second;
    /// call it off the UI thread ([`use_desktop_glass_appearance`] does).
    pub fn from_desktop() -> Self {
        let mut appearance = Self::default();
        // NB: One question at a time, over all who ask (the Hub's start and the first window do at once): a slow portal
        //     that answers in turn would take longer than the deadline for the last of them, and that answer be lost.
        static ASKING: Mutex<()> = Mutex::new(());
        let _turn = ASKING.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(contrast) = desktop::high_contrast() {
            appearance.increase_contrast = contrast;
        }
        if let Some(reduced) = desktop::reduced_motion() {
            appearance.reduce_motion = reduced;
        }
        appearance
    }
}

/// Provides glass settings to everything inside, starting from `initial`; returns the state to change them by.
pub fn use_provide_glass_appearance(initial: impl FnOnce() -> GlassAppearance) -> State<GlassAppearance> {
    use_provide_context(|| State::create(initial()))
}

/// Provides glass settings read from the desktop: the defaults at first, then what the desktop says once it has been
/// asked (off the UI thread). Settings changed through the returned state before the answer comes are kept.
pub fn use_desktop_glass_appearance() -> State<GlassAppearance> {
    let appearance = use_provide_glass_appearance(|| GlassAppearance {
        // `ZENDIA_GLASS_TINTING=0.6`: the transparency slider until the browser's settings offer it.
        tinting: std::env::var("ZENDIA_GLASS_TINTING")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .map_or(DEFAULT_TINTING, |value| value.clamp(0.0, 1.0)),
        ..GlassAppearance::default()
    });
    use_hook(move || {
        let mut appearance = appearance;
        spawn(async move {
            let read = thread(GlassAppearance::from_desktop).await;
            let mut now = appearance.write();
            now.increase_contrast |= read.increase_contrast;
            now.reduce_motion |= read.reduce_motion;
        });
    });
    appearance
}

/// The corners the desktop rounds windows to, if it says (Hyprland). Blocks for up to about a second; call it off
/// the UI thread.
pub fn desktop_window_corner() -> Option<super::window::WindowCorner> {
    let (radius, exponent) = desktop::window_corner()?;
    Some(super::window::WindowCorner {
        radius: radius.max(0.0),
        exponent: exponent.clamp(2.0, 10.0),
    })
}

/// The glass settings in force here: the nearest provided ones (or the defaults), with the window's own focus.
pub fn use_glass_appearance() -> GlassAppearance {
    let provided = try_consume_context::<State<GlassAppearance>>()
        .map(|state| *state.read())
        .unwrap_or_default();
    let focused = *Platform::get().current_window().is_app_focused.read();
    GlassAppearance {
        window_focused: provided.window_focused && focused,
        ..provided
    }
}

/// Asks the desktop, through its own tools, with a deadline: none of this may hang the caller.
mod desktop {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    fn run(program: &str, args: &[&str]) -> Option<String> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd.spawn().ok()?;
        let deadline = Instant::now() + Duration::from_millis(400);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return None,
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        let mut out = String::new();
        std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
        Some(out.trim().to_string())
    }

    /// A setting from the freedesktop settings portal, as `gdbus` prints it: `(<uint32 1>,)`.
    fn portal(namespace: &str, key: &str) -> Option<u32> {
        let out = run(
            "gdbus",
            &[
                "call",
                "--session",
                "--dest",
                "org.freedesktop.portal.Desktop",
                "--object-path",
                "/org/freedesktop/portal/desktop",
                "--method",
                "org.freedesktop.portal.Settings.ReadOne",
                namespace,
                key,
            ],
        )?;
        parse_portal_uint(&out)
    }

    pub(super) fn parse_portal_uint(out: &str) -> Option<u32> {
        let at = out.find("uint32")?;
        out[at + "uint32".len()..]
            .trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    }

    fn gsettings(schema: &str, key: &str) -> Option<bool> {
        match run("gsettings", &["get", schema, key])?.as_str() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }

    /// Whether the desktop asks for high contrast.
    pub fn high_contrast() -> Option<bool> {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
            use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};
            let mut hc: HIGHCONTRASTW = unsafe { std::mem::zeroed() };
            hc.cbSize = std::mem::size_of::<HIGHCONTRASTW>() as u32;
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_GETHIGHCONTRAST,
                    hc.cbSize,
                    (&mut hc as *mut HIGHCONTRASTW).cast(),
                    0,
                )
            };
            return (ok != 0).then_some((hc.dwFlags & HCF_HIGHCONTRASTON) != 0);
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(value) = portal("org.freedesktop.appearance", "contrast") {
                return Some(value == 1);
            }
            gsettings("org.gnome.desktop.a11y.interface", "high-contrast")
        }
    }

    /// The corners the compositor rounds windows to: Hyprland's `decoration:rounding` (logical px) and
    /// `decoration:rounding_power` (the curve's exponent), or Windows 11's native 8px rounded corners.
    pub fn window_corner() -> Option<(f32, f32)> {
        #[cfg(target_os = "windows")]
        {
            return Some((8.0, 2.0));
        }
        #[cfg(not(target_os = "windows"))]
        {
            std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
            let radius = json_number(&run("hyprctl", &["getoption", "decoration:rounding", "-j"])?, "int")?;
            let exponent = run("hyprctl", &["getoption", "decoration:rounding_power", "-j"])
                .and_then(|out| json_number(&out, "float"))
                .unwrap_or(2.0);
            Some((radius, exponent))
        }
    }

    /// A number from hyprctl's JSON answer: `{"option": "decoration:rounding", "int": 15, "set": true }`.
    pub(super) fn json_number(out: &str, key: &str) -> Option<f32> {
        let quoted = format!("\"{key}\"");
        let at = out.find(&quoted)? + quoted.len();
        let rest = out[at..].trim_start().strip_prefix(':')?.trim_start();
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    }

    /// Whether the desktop asks for less motion.
    pub fn reduced_motion() -> Option<bool> {
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
            use windows_sys::core::BOOL;
            let mut animations_enabled: BOOL = 1;
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_GETCLIENTAREAANIMATION,
                    0,
                    (&mut animations_enabled as *mut BOOL).cast(),
                    0,
                )
            };
            return (ok != 0).then_some(animations_enabled == 0);
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(value) = portal("org.freedesktop.appearance", "reduced-motion") {
                return Some(value == 1);
            }
            if let Some(enabled) = gsettings("org.gnome.desktop.interface", "enable-animations") {
                return Some(!enabled);
            }
            // KDE: an animation speed of 0 turns animations off.
            let factor = run("kreadconfig6", &["--group", "KDE", "--key", "AnimationDurationFactor"])?;
            factor.parse::<f32>().ok().map(|factor| factor == 0.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_reduces_transparency() {
        let appearance = GlassAppearance {
            increase_contrast: true,
            ..GlassAppearance::default()
        };
        assert!(appearance.reduces_transparency());
        assert_eq!(appearance.effective_tinting(), 1.0);
        assert_eq!(GlassAppearance::default().effective_tinting(), DEFAULT_TINTING);
    }

    #[test]
    fn portal_answers_parse() {
        assert_eq!(desktop::parse_portal_uint("(<uint32 1>,)"), Some(1));
        assert_eq!(desktop::parse_portal_uint("(<<uint32 0>>,)"), Some(0));
        assert_eq!(desktop::parse_portal_uint("Error: not found"), None);
    }

    #[test]
    fn hyprctl_answers_parse() {
        let rounding = r#"{"option": "decoration:rounding", "int": 15, "set": true }"#;
        let power = r#"{"option": "decoration:rounding_power", "float": 2.000000, "set": true }"#;
        assert_eq!(desktop::json_number(rounding, "int"), Some(15.0));
        assert_eq!(desktop::json_number(power, "float"), Some(2.0));
        assert_eq!(desktop::json_number("no such option", "int"), None);
    }
}
