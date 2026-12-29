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
/// - Re-applies DWM frame extension & Acrylic/Mica backdrop on `WM_DWMCOMPOSITIONCHANGED`, `WM_THEMECHANGED`,
///   `WM_STYLECHANGED`, and `WM_SIZE` state changes so system backdrops survive `set_visible(true)`, maximize,
///   restore, and DWM resets without turning solid.
/// - Tracks native size/move loops (`WM_ENTERSIZEMOVE` / `WM_EXITSIZEMOVE`) so direct Win32 window dragging and
///   edge resizing never deadlock in winit's stuck `state.dragging` flag.
#[cfg(target_os = "windows")]
pub fn configure_windows_frameless(window: &Window, suppress_decorations: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, GetWindowLongW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowLongW, SetWindowPos, WS_SYSMENU,
    };

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as HWND;

    // SAFETY: `hwnd` is a valid Win32 window handle owned by winit on the UI thread.
    unsafe {
        let state = ensure_windows_subclass(hwnd);
        if !state.is_null() {
            (*state).strip_sysmenu = suppress_decorations;
        }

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

/// Synchronizes Windows DWM dark-mode backdrop tinting when the OS theme changes.
#[cfg(target_os = "windows")]
pub fn sync_windows_theme_backdrop(window: &Window, theme: winit::window::Theme) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as HWND;
    let is_dark = matches!(theme, winit::window::Theme::Dark);

    // SAFETY: `hwnd` is a valid Win32 window handle owned by winit on the UI thread.
    unsafe {
        if let Some(state) = get_windows_subclass_state(hwnd) {
            if (*state).explicit_dark.is_none() {
                (*state).dark_mode = Some(is_dark);
                if (*state).backdrop_type != 0 {
                    let _ = apply_windows_backdrop_raw(
                        hwnd,
                        (*state).backdrop_type,
                        (*state).dark_mode,
                        (*state).fallback_acrylic,
                    );
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn sync_windows_theme_backdrop(_window: &Window, _theme: winit::window::Theme) {}

/// Returns the native Win32 `HWND` integer value for `window` on Windows, or `None` on other platforms.
pub fn native_win32_hwnd(window: &Window) -> Option<isize> {
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = window.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(win32) => Some(win32.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        None
    }
}

/// Initiates an OS window drag (`HTCAPTION` move) reliably across platforms.
///
/// On Windows, bypasses `winit-0.30.13`'s `handle_os_dragging` which:
/// 1. Permanently deadlocks `WindowState::dragging = true` if `WM_EXITSIZEMOVE` never fires (e.g. quick click/release).
/// 2. Passes `&points as *const _ as LPARAM` (a stack pointer) instead of `MAKELPARAM(x, y)` to `PostMessageW`.
pub fn start_windows_drag_window(window: &Window) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::HTCAPTION;
        start_windows_nc_drag(window, HTCAPTION);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window.drag_window();
    }
}

/// Initiates an OS window edge/corner resize reliably across platforms.
pub fn start_windows_drag_resize(window: &Window, direction: winit::window::ResizeDirection) {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
        };
        use winit::window::ResizeDirection;
        let hit_test = match direction {
            ResizeDirection::East => HTRIGHT,
            ResizeDirection::North => HTTOP,
            ResizeDirection::NorthEast => HTTOPRIGHT,
            ResizeDirection::NorthWest => HTTOPLEFT,
            ResizeDirection::South => HTBOTTOM,
            ResizeDirection::SouthEast => HTBOTTOMRIGHT,
            ResizeDirection::SouthWest => HTBOTTOMLEFT,
            ResizeDirection::West => HTLEFT,
        };
        start_windows_nc_drag(window, hit_test);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window.drag_resize_window(direction);
    }
}

#[cfg(target_os = "windows")]
const ZENDIA_SUBCLASS_ID: usize = 0x5A45_4E44; // "ZEND"

#[cfg(target_os = "windows")]
struct WindowsSubclassState {
    strip_sysmenu: bool,
    transparent: bool,
    backdrop_type: u32,
    fallback_acrylic: bool,
    explicit_dark: Option<bool>,
    dark_mode: Option<bool>,
    in_size_move: bool,
    initiated_os_drag: bool,
    reapplying_backdrop: bool,
    was_minimized: bool,
}

#[cfg(target_os = "windows")]
unsafe fn primary_mouse_button_is_down() -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

    let vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
        VK_RBUTTON as i32
    } else {
        VK_LBUTTON as i32
    };
    (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0
}

#[cfg(target_os = "windows")]
fn start_windows_nc_drag(window: &Window, hit_test: u32) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW, WM_NCLBUTTONDOWN};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as HWND;

    // SAFETY: Running on the UI thread with a valid HWND owned by winit.
    unsafe {
        if !primary_mouse_button_is_down() {
            return;
        }
        let state = ensure_windows_subclass(hwnd);
        if !state.is_null() {
            if (*state).in_size_move {
                return;
            }
            (*state).initiated_os_drag = true;
        }

        let mut pt = POINT { x: 0, y: 0 };
        let _ = GetCursorPos(&mut pt);
        // Pack screen coordinates as signed 16-bit values (MAKELPARAM) to support multi-monitor negative coords.
        let lparam = (((pt.y as i16 as u16 as usize) << 16) | (pt.x as i16 as u16 as usize)) as LPARAM;

        let _ = ReleaseCapture();
        let _ = PostMessageW(hwnd, WM_NCLBUTTONDOWN, hit_test as WPARAM, lparam);
    }
}

#[cfg(target_os = "windows")]
fn windows_subclass_states() -> &'static std::sync::Mutex<std::collections::HashMap<isize, usize>> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static STATES: OnceLock<Mutex<HashMap<isize, usize>>> = OnceLock::new();
    STATES.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_os = "windows")]
unsafe fn get_windows_subclass_state(hwnd: windows_sys::Win32::Foundation::HWND) -> Option<*mut WindowsSubclassState> {
    // Track state pointers locally instead of calling `GetWindowSubclass`: `comctl32.dll` v5.82
    // (loaded when no ComCtl32 v6 manifest is embedded) does not export `GetWindowSubclass` by name.
    let states = windows_subclass_states().lock().unwrap_or_else(|e| e.into_inner());
    let ptr = *states.get(&(hwnd as isize))?;
    if ptr != 0 {
        Some(ptr as *mut WindowsSubclassState)
    } else {
        None
    }
}

#[cfg(target_os = "windows")]
unsafe fn ensure_windows_subclass(hwnd: windows_sys::Win32::Foundation::HWND) -> *mut WindowsSubclassState {
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;

    if let Some(existing) = unsafe { get_windows_subclass_state(hwnd) } {
        return existing;
    }
    let state = Box::into_raw(Box::new(WindowsSubclassState {
        strip_sysmenu: false,
        transparent: false,
        backdrop_type: 0,
        fallback_acrylic: false,
        explicit_dark: None,
        dark_mode: None,
        in_size_move: false,
        initiated_os_drag: false,
        reapplying_backdrop: false,
        was_minimized: false,
    }));
    let ok = unsafe {
        SetWindowSubclass(
            hwnd,
            Some(zendia_win_subclass),
            ZENDIA_SUBCLASS_ID,
            state as usize,
        )
    };
    if ok == 0 {
        // Subclass installation failed; drop immediately rather than leaking.
        unsafe { drop(Box::from_raw(state)) };
        return core::ptr::null_mut();
    }
    windows_subclass_states()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(hwnd as isize, state as usize);
    state
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn zendia_win_subclass(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows_sys::Win32::Foundation::WPARAM,
    lparam: windows_sys::Win32::Foundation::LPARAM,
    subclass_id: usize,
    ref_data: usize,
) -> windows_sys::Win32::Foundation::LRESULT {
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_STYLE, PostMessageW, SC_KEYMENU, SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, STYLESTRUCT,
        WM_DWMCOMPOSITIONCHANGED, WM_ENTERSIZEMOVE, WM_ERASEBKGND, WM_EXITSIZEMOVE, WM_LBUTTONUP,
        WM_NCDESTROY, WM_SIZE, WM_STYLECHANGING, WM_SYSCOMMAND, WM_THEMECHANGED, WS_SYSMENU,
    };

    let state = ref_data as *mut WindowsSubclassState;
    match msg {
        WM_STYLECHANGING if !state.is_null() && unsafe { (*state).strip_sysmenu } && wparam == GWL_STYLE as usize && lparam != 0 => {
            // SAFETY: `lparam` points to a valid `STYLESTRUCT` provided by Win32.
            let ss = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
            ss.styleNew &= !WS_SYSMENU;
        }
        WM_ERASEBKGND if !state.is_null() && unsafe { (*state).transparent } => {
            // Prevent GDI from erasing the client area with an opaque brush over DWM Acrylic during resize/maximize.
            return 1;
        }
        WM_ENTERSIZEMOVE if !state.is_null() => {
            unsafe { (*state).in_size_move = true };
        }
        WM_EXITSIZEMOVE if !state.is_null() => {
            let was_os_drag = unsafe {
                (*state).in_size_move = false;
                core::mem::replace(&mut (*state).initiated_os_drag, false)
            };
            if was_os_drag && !unsafe { primary_mouse_button_is_down() } {
                // Windows' modal move/size loop consumes WM_LBUTTONUP; synthesize it so Freya clears pressed state.
                unsafe {
                    let _ = PostMessageW(hwnd, WM_LBUTTONUP, 0, lparam);
                }
            }
        }
        WM_SYSCOMMAND if ((wparam as u32) & 0xFFF0) == SC_KEYMENU => {
            // Block Alt+Space / Alt-mnemonic native system menu; keep Alt+F4 (`SC_CLOSE`),
            // minimize/maximize/restore/move/size intact.
            //
            // IMPORTANT: Do NOT intercept `WM_SYSCHAR` here. Winit's Windows `KeyEventBuilder`
            // buffers `WM_SYSKEYDOWN(VK_SPACE)` whenever `WM_SYSCHAR(0x20)` is queued next, and
            // only finalizes & dispatches the `Alt+Space` `KeyEvent` (while returning `0` so
            // `DefWindowProcW` never beeps) once `WM_SYSCHAR` reaches winit.
            return 0;
        }
        WM_NCDESTROY => {
            // SAFETY: Remove our subclass and free its heap-allocated state on window destruction.
            windows_subclass_states()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&(hwnd as isize));
            unsafe {
                let _ = RemoveWindowSubclass(hwnd, Some(zendia_win_subclass), subclass_id);
                if !state.is_null() {
                    drop(Box::from_raw(state));
                }
            }
            return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        }
        _ => {}
    }

    let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };

    // Track minimize state so we only re-check DWM backdrop when restoring from minimized or on explicit
    // DWM/theme broadcasts. Re-applying `DWMWA_SYSTEMBACKDROP_TYPE` on every `WM_SIZE` / `WM_STYLECHANGED`
    // synchronously tears down DWM's DirectComposition visual tree mid-resize/maximize, breaking open/close
    // animations and starving the GPU queue (NVIDIA TDR Event ID 153).
    if !state.is_null() {
        let should_reapply = match msg {
            WM_SIZE if wparam as u32 == SIZE_MINIMIZED => {
                unsafe { (*state).was_minimized = true };
                false
            }
            WM_SIZE if matches!(wparam as u32, SIZE_RESTORED | SIZE_MAXIMIZED) => {
                let came_from_minimized = unsafe { core::mem::replace(&mut (*state).was_minimized, false) };
                came_from_minimized
                    && unsafe { (*state).backdrop_type != 0 && !windows_backdrop_matches(hwnd, (*state).backdrop_type) }
            }
            WM_DWMCOMPOSITIONCHANGED | WM_THEMECHANGED => unsafe { (*state).backdrop_type != 0 },
            _ => false,
        };
        if should_reapply {
            unsafe {
                if !(*state).reapplying_backdrop {
                    (*state).reapplying_backdrop = true;
                    let _ = apply_windows_backdrop_raw(
                        hwnd,
                        (*state).backdrop_type,
                        (*state).dark_mode,
                        (*state).fallback_acrylic,
                    );
                    (*state).reapplying_backdrop = false;
                }
            }
        }
    }

    res
}

/// Checks whether DWM already reports `expected_backdrop_type` on `hwnd`, avoiding redundant backdrop resets.
#[cfg(target_os = "windows")]
unsafe fn windows_backdrop_matches(hwnd: windows_sys::Win32::Foundation::HWND, expected_backdrop_type: u32) -> bool {
    use windows_sys::Win32::Graphics::Dwm::DwmGetWindowAttribute;
    let mut current: u32 = 0;
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &mut current as *mut u32 as *mut core::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        )
    };
    hr >= 0 && current == expected_backdrop_type
}

/// Re-applies `backdrop` after `set_visible(true)` only if Win32 actually cleared the DWM backdrop attribute,
/// keeping Windows' native open animation smooth without tearing down an intact DirectComposition visual tree.
#[cfg(target_os = "windows")]
pub(crate) fn ensure_window_backdrop_after_show(
    window: &Window,
    backdrop: WindowBackdrop,
    transparent: bool,
) -> BackdropOutcome {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;

    let (expected_type, fallback_acrylic) = match backdrop.resolve_for_os(transparent, "windows") {
        ResolvedBackdrop::WindowsAcrylic { .. } => (DWMSBT_TRANSIENTWINDOW, false),
        ResolvedBackdrop::WindowsMica {
            fallback_acrylic, ..
        } => (DWMSBT_MAINWINDOW, fallback_acrylic),
        _ => return BackdropOutcome::NotRequested,
    };
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::Win32(win32) = handle.as_raw()
    {
        let hwnd = win32.hwnd.get() as HWND;
        // SAFETY: `hwnd` is a valid Win32 window handle owned by winit on the UI thread.
        if unsafe {
            windows_backdrop_matches(hwnd, expected_type)
                || (fallback_acrylic && windows_backdrop_matches(hwnd, DWMSBT_TRANSIENTWINDOW))
        } {
            return BackdropOutcome::Applied;
        }
    }
    apply_window_backdrop(window, backdrop, transparent)
}

#[cfg(target_os = "windows")]
fn apply_windows_backdrop(
    window: &Window,
    backdrop_type: u32,
    dark: Option<bool>,
    fallback_acrylic: bool,
) -> BackdropOutcome {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;

    let Ok(handle) = window.window_handle() else {
        return BackdropOutcome::Failed("missing Win32 window handle".to_string());
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return BackdropOutcome::UnsupportedPlatform;
    };
    let hwnd = win32.hwnd.get() as HWND;
    let resolved_dark = dark.or_else(|| window.theme().map(|t| matches!(t, winit::window::Theme::Dark)));

    // SAFETY: `hwnd` is a valid Win32 window handle owned by winit on the UI thread.
    unsafe {
        let state = ensure_windows_subclass(hwnd);
        if !state.is_null() {
            (*state).transparent = true;
            (*state).backdrop_type = backdrop_type;
            (*state).fallback_acrylic = fallback_acrylic;
            (*state).explicit_dark = dark;
            (*state).dark_mode = resolved_dark;
        }
        apply_windows_backdrop_raw(hwnd, backdrop_type, resolved_dark, fallback_acrylic)
    }
}

#[cfg(target_os = "windows")]
unsafe fn apply_windows_backdrop_raw(
    hwnd: windows_sys::Win32::Foundation::HWND,
    backdrop_type: u32,
    dark: Option<bool>,
    fallback_acrylic: bool,
) -> BackdropOutcome {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows_sys::Win32::UI::Controls::MARGINS;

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
