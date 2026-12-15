//! Native blurred window backdrop support for macOS (`NSVisualEffectView`) and Windows (DWM Mica / Acrylic).
//!
//! On Linux, transparent windows rely on the Wayland/X11 compositor's native blur, so this module
//! is a no-op there. On macOS and Windows, a transparent window without a system backdrop shows the
//! desktop through sharp, so we ask the OS for a blurred material behind the window.

use winit::window::Window;

/// macOS `NSVisualEffectMaterial` options for [`WindowBackdrop::MacOsVibrancy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MacOsVibrancyMaterial {
    /// Standard behind-window translucent backdrop (`NSVisualEffectMaterialUnderWindowBackground = 21`).
    #[default]
    UnderWindowBackground,
    /// Sidebar material (`NSVisualEffectMaterialSidebar = 7`).
    Sidebar,
    /// HUD window material (`NSVisualEffectMaterialHUDWindow = 13`).
    HudWindow,
    /// Popover material (`NSVisualEffectMaterialPopover = 6`).
    Popover,
    /// Full-screen UI material (`NSVisualEffectMaterialFullScreenUI = 15`).
    FullScreenUi,
    /// Menu material (`NSVisualEffectMaterialMenu = 5`).
    Menu,
    /// Header view material (`NSVisualEffectMaterialHeaderView = 10`).
    HeaderView,
}

impl MacOsVibrancyMaterial {
    /// Raw `NSVisualEffectMaterial` integer constant from AppKit.
    pub const fn as_ns_material(self) -> isize {
        match self {
            Self::UnderWindowBackground => 21,
            Self::Sidebar => 7,
            Self::HudWindow => 13,
            Self::Popover => 6,
            Self::FullScreenUi => 15,
            Self::Menu => 5,
            Self::HeaderView => 10,
        }
    }
}

/// Requested OS-level blurred backdrop behind a transparent window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WindowBackdrop {
    /// Do not request a platform backdrop material.
    #[default]
    None,
    /// Pick the platform's default blurred backdrop (`NSVisualEffectView` on macOS,
    /// DWM Mica with Acrylic fallback on Windows, compositor blur on Linux).
    Auto,
    /// Request a specific macOS `NSVisualEffectView` material.
    MacOsVibrancy(MacOsVibrancyMaterial),
    /// Request Windows 11 Mica (`DWMSBT_MAINWINDOW`), optionally forcing dark/light mode.
    WindowsMica { dark: Option<bool> },
    /// Request Windows 11 Acrylic (`DWMSBT_TRANSIENTWINDOW`), optionally forcing dark/light mode.
    WindowsAcrylic { dark: Option<bool> },
}

/// Result of attempting to apply a [`WindowBackdrop`] to a native window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackdropOutcome {
    /// No backdrop was requested (`WindowBackdrop::None` or non-transparent window).
    NotRequested,
    /// The platform backdrop was applied (or is handled natively by the Linux compositor).
    Applied,
    /// The requested backdrop does not apply to the current OS.
    UnsupportedPlatform,
    /// The OS call returned an error; callers should fall back gracefully.
    Failed(String),
}

/// Resolved concrete backdrop action for a given target OS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedBackdrop {
    None,
    LinuxCompositor,
    MacOs(MacOsVibrancyMaterial),
    WindowsMica { dark: Option<bool>, fallback_acrylic: bool },
    WindowsAcrylic { dark: Option<bool> },
}

impl WindowBackdrop {
    /// Resolve `self` for a specific target OS string (`"macos"`, `"windows"`, `"linux"`, ...).
    pub const fn resolve_for_os(self, transparent: bool, target_os: &str) -> ResolvedBackdrop {
        if !transparent {
            return ResolvedBackdrop::None;
        }
        match self {
            Self::None => ResolvedBackdrop::None,
            Self::Auto => match target_os.as_bytes() {
                b"macos" => ResolvedBackdrop::MacOs(MacOsVibrancyMaterial::UnderWindowBackground),
                b"windows" => ResolvedBackdrop::WindowsMica {
                    dark: None,
                    fallback_acrylic: true,
                },
                b"linux" => ResolvedBackdrop::LinuxCompositor,
                _ => ResolvedBackdrop::None,
            },
            Self::MacOsVibrancy(material) => {
                if matches!(target_os.as_bytes(), b"macos") {
                    ResolvedBackdrop::MacOs(material)
                } else {
                    ResolvedBackdrop::None
                }
            }
            Self::WindowsMica { dark } => {
                if matches!(target_os.as_bytes(), b"windows") {
                    ResolvedBackdrop::WindowsMica {
                        dark,
                        fallback_acrylic: true,
                    }
                } else {
                    ResolvedBackdrop::None
                }
            }
            Self::WindowsAcrylic { dark } => {
                if matches!(target_os.as_bytes(), b"windows") {
                    ResolvedBackdrop::WindowsAcrylic { dark }
                } else {
                    ResolvedBackdrop::None
                }
            }
        }
    }
}

/// Windows DWM attribute and backdrop constants.
pub const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
pub const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
pub const DWMSBT_MAINWINDOW: u32 = 2;
pub const DWMSBT_TRANSIENTWINDOW: u32 = 3;

/// Apply the requested blurred backdrop to a newly created winit [`Window`].
pub fn apply_window_backdrop(
    window: &Window,
    backdrop: WindowBackdrop,
    transparent: bool,
) -> BackdropOutcome {
    let resolved = backdrop.resolve_for_os(transparent, std::env::consts::OS);
    match resolved {
        ResolvedBackdrop::None => {
            if matches!(backdrop, WindowBackdrop::None) || !transparent {
                BackdropOutcome::NotRequested
            } else {
                BackdropOutcome::UnsupportedPlatform
            }
        }
        ResolvedBackdrop::LinuxCompositor => BackdropOutcome::Applied,
        ResolvedBackdrop::MacOs(material) => apply_macos_vibrancy(window, material),
        ResolvedBackdrop::WindowsMica {
            dark,
            fallback_acrylic,
        } => apply_windows_backdrop(window, DWMSBT_MAINWINDOW, dark, fallback_acrylic),
        ResolvedBackdrop::WindowsAcrylic { dark } => {
            apply_windows_backdrop(window, DWMSBT_TRANSIENTWINDOW, dark, false)
        }
    }
}

#[cfg(target_os = "macos")]
fn apply_macos_vibrancy(window: &Window, material: MacOsVibrancyMaterial) -> BackdropOutcome {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return BackdropOutcome::Failed("missing AppKit window handle".to_string());
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return BackdropOutcome::UnsupportedPlatform;
    };

    // SAFETY: `appkit.ns_view` is a valid `NSView` owned by winit on the main thread.
    unsafe {
        let content_view = appkit.ns_view.as_ptr() as *mut AnyObject;
        if content_view.is_null() {
            return BackdropOutcome::Failed("null NSView pointer".to_string());
        }
        let ns_window: *mut AnyObject = msg_send![content_view, window];
        if ns_window.is_null() {
            return BackdropOutcome::Failed("NSView has no attached NSWindow".to_string());
        }

        // Allow desktop vibrancy to show through the window.
        let clear_color: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![ns_window, setOpaque: false];
        let _: () = msg_send![ns_window, setBackgroundColor: clear_color];

        // Allocate an NSVisualEffectView sized to the content view's bounds.
        let bounds: objc2_core_foundation::CGRect = msg_send![content_view, bounds];
        let alloc: *mut AnyObject = msg_send![class!(NSVisualEffectView), alloc];
        let effect_view: *mut AnyObject = msg_send![alloc, initWithFrame: bounds];
        if effect_view.is_null() {
            return BackdropOutcome::Failed("failed to allocate NSVisualEffectView".to_string());
        }

        // NSVisualEffectBlendingModeBehindWindow = 0
        // NSVisualEffectStateFollowsWindowActiveState = 0
        // NSViewWidthSizable | NSViewHeightSizable = 2 | 16 = 18
        let _: () = msg_send![effect_view, setBlendingMode: 0isize];
        let _: () = msg_send![effect_view, setState: 0isize];
        let _: () = msg_send![effect_view, setMaterial: material.as_ns_material()];
        let _: () = msg_send![effect_view, setAutoresizingMask: 18usize];

        // Place the effect view behind the content view (NSWindowBelow = -1).
        let superview: *mut AnyObject = msg_send![content_view, superview];
        if !superview.is_null() {
            let _: () = msg_send![
                superview,
                addSubview: effect_view,
                positioned: -1isize,
                relativeTo: content_view
            ];
        } else {
            let _: () = msg_send![
                content_view,
                addSubview: effect_view,
                positioned: -1isize,
                relativeTo: std::ptr::null_mut::<AnyObject>()
            ];
        }
        let _: () = msg_send![effect_view, release];
    }

    BackdropOutcome::Applied
}

#[cfg(not(target_os = "macos"))]
fn apply_macos_vibrancy(_window: &Window, _material: MacOsVibrancyMaterial) -> BackdropOutcome {
    BackdropOutcome::UnsupportedPlatform
}

#[cfg(target_os = "windows")]
fn apply_windows_backdrop(
    window: &Window,
    backdrop_type: u32,
    dark: Option<bool>,
    fallback_acrylic: bool,
) -> BackdropOutcome {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;

    let Ok(handle) = window.window_handle() else {
        return BackdropOutcome::Failed("missing Win32 window handle".to_string());
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return BackdropOutcome::UnsupportedPlatform;
    };
    let hwnd = win32.hwnd.get() as *mut core::ffi::c_void;

    // SAFETY: `hwnd` is a valid Win32 window handle owned by winit.
    unsafe {
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        if let Some(is_dark) = dark {
            let dark_val: i32 = if is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }

        let mut hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop_type as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if hr < 0 && fallback_acrylic && backdrop_type != DWMSBT_TRANSIENTWINDOW {
            let acrylic = DWMSBT_TRANSIENTWINDOW;
            hr = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &acrylic as *const u32 as *const core::ffi::c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
        if hr < 0 {
            return BackdropOutcome::Failed(format!("DwmSetWindowAttribute failed: 0x{hr:08x}"));
        }
    }

    BackdropOutcome::Applied
}

#[cfg(not(target_os = "windows"))]
fn apply_windows_backdrop(
    _window: &Window,
    _backdrop_type: u32,
    _dark: Option<bool>,
    _fallback_acrylic: bool,
) -> BackdropOutcome {
    BackdropOutcome::UnsupportedPlatform
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_backdrop_resolves_per_platform() {
        assert_eq!(
            WindowBackdrop::Auto.resolve_for_os(true, "macos"),
            ResolvedBackdrop::MacOs(MacOsVibrancyMaterial::UnderWindowBackground)
        );
        assert_eq!(
            WindowBackdrop::Auto.resolve_for_os(true, "windows"),
            ResolvedBackdrop::WindowsMica {
                dark: None,
                fallback_acrylic: true,
            }
        );
        assert_eq!(
            WindowBackdrop::Auto.resolve_for_os(true, "linux"),
            ResolvedBackdrop::LinuxCompositor
        );
    }

    #[test]
    fn opaque_window_never_requests_backdrop() {
        assert_eq!(
            WindowBackdrop::Auto.resolve_for_os(false, "macos"),
            ResolvedBackdrop::None
        );
        assert_eq!(
            WindowBackdrop::WindowsMica { dark: Some(true) }.resolve_for_os(false, "windows"),
            ResolvedBackdrop::None
        );
    }

    #[test]
    fn macos_material_constants_match_appkit() {
        assert_eq!(MacOsVibrancyMaterial::UnderWindowBackground.as_ns_material(), 21);
        assert_eq!(MacOsVibrancyMaterial::Sidebar.as_ns_material(), 7);
        assert_eq!(MacOsVibrancyMaterial::HudWindow.as_ns_material(), 13);
        assert_eq!(MacOsVibrancyMaterial::Popover.as_ns_material(), 6);
    }

    #[test]
    fn explicit_platform_backdrop_ignores_other_platforms() {
        assert_eq!(
            WindowBackdrop::MacOsVibrancy(MacOsVibrancyMaterial::Sidebar)
                .resolve_for_os(true, "windows"),
            ResolvedBackdrop::None
        );
        assert_eq!(
            WindowBackdrop::WindowsAcrylic { dark: Some(false) }.resolve_for_os(true, "macos"),
            ResolvedBackdrop::None
        );
    }
}
