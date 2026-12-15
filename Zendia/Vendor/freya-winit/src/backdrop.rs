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
                b"windows" => ResolvedBackdrop::WindowsAcrylic { dark: None },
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
pub const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
pub const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
pub const DWMWCP_ROUND: u32 = 2;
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

/// Configures native Win32 frame behavior on Windows:
/// - Intercepts `Alt+Space` (`WM_SYSCOMMAND` `SC_KEYMENU` & `WM_SYSCHAR` `' '`) so Windows never opens its native
///   Restore/Move/Size/Minimize/Maximize/Close system menu over Zendia's `Hold Alt+Space` shortcut.
/// - When `suppress_decorations` is true (borderless window), strips `WS_SYSMENU` both immediately and in
///   `WM_STYLECHANGING` so Windows 11 DWM never paints ghost `- [] X` caption buttons over custom window controls.
#[cfg(target_os = "windows")]
pub fn configure_windows_frameless(window: &Window, suppress_decorations: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongW, SC_KEYMENU, STYLESTRUCT, SWP_FRAMECHANGED, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongW, SetWindowPos, WM_NCDESTROY,
        WM_STYLECHANGING, WM_SYSCHAR, WM_SYSCOMMAND, WS_SYSMENU,
    };

    const SUBCLASS_ID: usize = 0x5A45_4E44; // "ZEND"

    unsafe extern "system" fn zendia_win_subclass(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        subclass_id: usize,
        ref_data: usize,
    ) -> LRESULT {
        let strip_sysmenu = ref_data != 0;
        match msg {
            WM_STYLECHANGING if strip_sysmenu && wparam == GWL_STYLE as usize && lparam != 0 => {
                // SAFETY: `lparam` points to a valid `STYLESTRUCT` provided by Win32.
                let ss = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
                ss.styleNew &= !WS_SYSMENU;
            }
            WM_SYSCOMMAND if ((wparam as u32) & 0xFFF0) == SC_KEYMENU => {
                // Block Alt+Space / Alt-mnemonic native system menu; keep Alt+F4 (`SC_CLOSE`),
                // minimize/maximize/restore/move/size intact.
                return 0;
            }
            WM_SYSCHAR if wparam == 0x20 => {
                // Suppress Windows default system beep on Alt+Space.
                return 0;
            }
            WM_NCDESTROY => {
                // SAFETY: Removing our own installed subclass on window destruction.
                unsafe {
                    let _ = RemoveWindowSubclass(hwnd, Some(zendia_win_subclass), subclass_id);
                }
            }
            _ => {}
        }
        // SAFETY: Forward all remaining messages to the next window procedure in the subclass chain.
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as HWND;

    // SAFETY: `hwnd` is a valid Win32 window handle owned by winit on the UI thread.
    unsafe {
        let _ = SetWindowSubclass(
            hwnd,
            Some(zendia_win_subclass),
            SUBCLASS_ID,
            usize::from(suppress_decorations),
        );
        if suppress_decorations {
            let style = GetWindowLongW(hwnd, GWL_STYLE);
            let updated = style & !(WS_SYSMENU as i32);
            if updated != style {
                let _ = SetWindowLongW(hwnd, GWL_STYLE, updated);
                let _ = SetWindowPos(
                    hwnd,
                    core::ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn configure_windows_frameless(_window: &Window, _suppress_decorations: bool) {}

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
        // Preserve native Windows 11 rounded corners even when decorations are hidden.
        let corner_pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner_pref as *const u32 as *const core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );

        if let Some(is_dark) = dark {
            let dark_val: i32 = if is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const i32 as *const core::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
        }

        // Check if this HWND uses DirectComposition (`WS_EX_NOREDIRECTIONBITMAP`, e.g. ANGLE D3D11).
        // For DirectComposition on Windows 11, Microsoft's official `DwmExtendFrameIntoClientArea(-1)`
        // + `DWMWA_SYSTEMBACKDROP_TYPE` (`DWMSBT_TRANSIENTWINDOW` = Acrylic) composites premultiplied
        // swapchain alpha directly over live desktop blur on AMD, NVIDIA, and Intel with zero drag lag.
        // For legacy WGL redirection windows, fall back to `SetWindowCompositionAttribute`.
        let ex_style = windows_sys::Win32::UI::WindowsAndMessaging::GetWindowLongW(
            hwnd,
            windows_sys::Win32::UI::WindowsAndMessaging::GWL_EXSTYLE,
        ) as u32;
        let uses_dcomp =
            (ex_style & windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_NOREDIRECTIONBITMAP) != 0;

        if !uses_dcomp && backdrop_type == DWMSBT_TRANSIENTWINDOW && apply_windows_acrylic_composition(hwnd) {
            return BackdropOutcome::Applied;
        }

        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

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
            if apply_windows_acrylic_composition(hwnd) {
                return BackdropOutcome::Applied;
            }
            return BackdropOutcome::Failed(format!("DwmSetWindowAttribute failed: 0x{hr:08x}"));
        }
    }

    BackdropOutcome::Applied
}

#[cfg(target_os = "windows")]
unsafe fn apply_windows_acrylic_composition(hwnd: *mut core::ffi::c_void) -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

    #[repr(C)]
    struct AccentPolicy {
        accent_state: i32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut core::ffi::c_void,
        cb_data: usize,
    }

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(*mut core::ffi::c_void, *mut WindowCompositionAttribData) -> i32;

    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_ENABLE_ACRYLICBLURBEHIND: i32 = 4;

    let user32_name: Vec<u16> = "user32.dll\0".encode_utf16().collect();
    // SAFETY: Calling Win32 `GetModuleHandleW` / `GetProcAddress` with null-terminated strings.
    let hmodule = unsafe { GetModuleHandleW(user32_name.as_ptr()) };
    if hmodule.is_null() {
        return false;
    }
    let proc = unsafe { GetProcAddress(hmodule, c"SetWindowCompositionAttribute".as_ptr().cast()) };
    let Some(proc) = proc else {
        return false;
    };
    let func: SetWindowCompositionAttributeFn = unsafe { core::mem::transmute(proc) };
    let mut policy = AccentPolicy {
        accent_state: ACCENT_ENABLE_ACRYLICBLURBEHIND,
        accent_flags: 2,
        // Minimal alpha (1/255) so DWM enables live frosted acrylic blur over desktop & windows
        // while Freya's WindowGlass controls 100% of the Liquid Glass tint, sheen, and rim.
        gradient_color: 0x01FF_FFFF,
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: WCA_ACCENT_POLICY,
        pv_data: (&mut policy as *mut AccentPolicy).cast(),
        cb_data: core::mem::size_of::<AccentPolicy>(),
    };
    unsafe { func(hwnd, &mut data) != 0 }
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
            ResolvedBackdrop::WindowsAcrylic { dark: None }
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
