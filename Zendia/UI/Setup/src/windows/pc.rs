/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What this PC has to say: which Zendia is on it, what runs, where there is room, and what its desktop looks like.

use crate::facts::Place;
use crate::view::{Area, Desktop};
use skia_safe::{AlphaType, ColorType, Data, ImageInfo};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE, POINT, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDC, GetMonitorInfoW, HALFTONE, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt,
};
use windows_sys::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
use windows_sys::Win32::System::ApplicationInstallationAndServicing::{MsiEnumRelatedProductsW, MsiGetProductInfoW};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, EVENT_MODIFY_STATE, OpenEventW, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, SetEvent, TerminateProcess, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
    SW_SHOWNORMAL,
};

/// What every Zendia package shares, whatever its version (`Meta/packaging/windows.py`).
const UPGRADE_CODE: &str = "{7C9B4E2A-4D1F-4A8E-9C3B-2F6E1D8A5B04}";
const DRIVE_FIXED: u32 = 3;
/// How long Zendia has to write down what is open and go.
const TO_QUIT: Duration = Duration::from_secs(10);

pub fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(Some(0)).collect()
}

fn narrow(text: &[u16]) -> String {
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// A handle that is closed with whoever has it.
pub struct Handle(HANDLE);

// SAFETY: What a handle stands for can be used from any thread.
unsafe impl Send for Handle {}
// SAFETY: As above.
unsafe impl Sync for Handle {}

impl Handle {
    pub fn new(handle: HANDLE) -> Option<Self> {
        (!handle.is_null() && handle != INVALID_HANDLE_VALUE).then_some(Self(handle))
    }

    /// An event of this name, which stays set.
    pub fn event(name: &str) -> Option<Self> {
        let name = wide(name);
        // SAFETY: The name ends with a zero.
        Self::new(unsafe { CreateEventW(std::ptr::null(), 1, 0, name.as_ptr()) })
    }

    pub fn set(&self) {
        // SAFETY: The handle is open.
        unsafe { SetEvent(self.0) };
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: The handle is open, and nobody else closes it.
        unsafe { CloseHandle(self.0) };
    }
}

/// Which of these comes first, if one does within `longest`.
pub fn first_of(handles: &[&Handle], longest: Duration) -> Option<usize> {
    let raw: Vec<HANDLE> = handles.iter().map(|handle| handle.0).collect();
    // SAFETY: All of them are open for as long as this waits.
    let which = unsafe { WaitForMultipleObjects(raw.len() as u32, raw.as_ptr(), 0, longest.as_millis() as u32) };
    let which = which.wrapping_sub(WAIT_OBJECT_0) as usize;
    (which < raw.len()).then_some(which)
}

/* The registry */

fn registry(root: HKEY, key: &str, name: &str, kind: u32, value: &mut [u16]) -> Option<usize> {
    let (key, name) = (wide(key), wide(name));
    let mut bytes = size_of_val(value) as u32;
    // SAFETY: The names end with a zero, and `bytes` is how much room `value` has.
    let status = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            kind,
            std::ptr::null_mut(),
            value.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    (status == 0).then_some(bytes as usize / 2)
}

fn registry_text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let mut value = vec![0u16; 1024];
    let length = registry(root, key, name, RRF_RT_REG_SZ, &mut value)?;
    let text = narrow(&value[..length]);
    (!text.is_empty()).then_some(text)
}

fn registry_number(root: HKEY, key: &str, name: &str) -> Option<u32> {
    let mut value = [0u16; 2];
    registry(root, key, name, RRF_RT_REG_DWORD, &mut value)?;
    Some(u32::from(value[0]) | u32::from(value[1]) << 16)
}

const LOOKS: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

pub fn prefers_dark() -> Option<bool> {
    registry_number(HKEY_CURRENT_USER, LOOKS, "AppsUseLightTheme").map(|light| light == 0)
}

pub fn is_transparency_off() -> bool {
    registry_number(HKEY_CURRENT_USER, LOOKS, "EnableTransparency") == Some(0)
}

/// Which Windows this is, for whoever is asked to help.
pub fn system() -> String {
    const VERSION: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let text = |name| registry_text(HKEY_LOCAL_MACHINE, VERSION, name).unwrap_or_default();
    let revision = registry_number(HKEY_LOCAL_MACHINE, VERSION, "UBR").unwrap_or(0);
    format!(
        "Windows {} (build {}.{revision}, {})",
        text("DisplayVersion"),
        text("CurrentBuild"),
        std::env::consts::ARCH
    )
}

/* The Zendia that is here */

pub struct Installed {
    pub product: String,
    pub version: String,
    pub folder: PathBuf,
}

/// Where a new Zendia goes. Not into `%LOCALAPPDATA%\Zendia`: what people have in Zendia is there.
pub fn usual_folder() -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map_or_else(|| PathBuf::from(r"C:\"), PathBuf::from);
    local.join("Programs").join("Zendia")
}

pub fn installed() -> Option<Installed> {
    let code = wide(UPGRADE_CODE);
    let mut product = [0u16; 39];
    // SAFETY: The code ends with a zero, and a product's takes 38 letters and a zero.
    if unsafe { MsiEnumRelatedProductsW(code.as_ptr(), 0, 0, product.as_mut_ptr()) } != 0 {
        return None;
    }
    let (name, mut version, mut length) = (wide("VersionString"), [0u16; 64], 64u32);
    // SAFETY: Both names end with a zero, and `length` is how much room `version` has.
    unsafe { MsiGetProductInfoW(product.as_ptr(), name.as_ptr(), version.as_mut_ptr(), &mut length) };
    let folder = registry_text(HKEY_CURRENT_USER, r"Software\Zendia", "InstallDir").map(PathBuf::from);
    Some(Installed {
        product: narrow(&product),
        version: narrow(&version),
        // Its last separator would make it another folder to whoever compares them.
        folder: folder.map_or_else(usual_folder, |folder| folder.components().collect()),
    })
}

/// Whether the last one who installed it here wanted no icon on the desktop.
pub fn wants_no_desktop_icon() -> bool {
    registry_text(HKEY_CURRENT_USER, r"Software\Zendia", "DesktopIcon").as_deref() == Some("0")
}

/* What runs */

fn programs_in(folder: &Path) -> Vec<u32> {
    let bin = format!("{}\\", folder.join("bin").to_string_lossy().to_lowercase());
    // SAFETY: The snapshot is closed with its handle, and `entry` says how large it is.
    unsafe {
        let Some(snapshot) = Handle::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..std::mem::zeroed()
        };
        let mut found = Vec::new();
        let mut more = Process32FirstW(snapshot.0, &mut entry);
        while more != 0 {
            let id = entry.th32ProcessID;
            if id != std::process::id() && program_of(id).is_some_and(|path| path.to_lowercase().starts_with(&bin)) {
                found.push(id);
            }
            more = Process32NextW(snapshot.0, &mut entry);
        }
        found
    }
}

fn program_of(process: u32) -> Option<String> {
    let (mut path, mut length) = (vec![0u16; 1024], 1024u32);
    // SAFETY: `length` is how much room `path` has.
    unsafe {
        let process = Handle::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process))?;
        (QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut length) != 0)
            .then(|| String::from_utf16_lossy(&path[..length as usize]))
    }
}

pub fn runs_in(folder: &Path) -> bool {
    !programs_in(folder).is_empty()
}

/// Closes the Zendia in `folder`, which gets the time to write down what is open. Returns whether one was running.
pub fn close_zendia(folder: &Path) -> bool {
    let running = programs_in(folder);
    if running.is_empty() {
        return false;
    }
    let mut listens = false;
    for process in &running {
        let name = wide(zendia::setup_handoff::quit_event_name(*process));
        // SAFETY: The name ends with a zero.
        if let Some(event) = Handle::new(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) }) {
            event.set();
            listens = true;
        }
    }
    // One from before 0.2 doesn't listen. It keeps its session written down as it goes.
    let deadline = Instant::now() + if listens { TO_QUIT } else { Duration::ZERO };
    while runs_in(folder) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    for _ in 0..30 {
        let left = programs_in(folder);
        if left.is_empty() {
            break;
        }
        for process in left {
            // SAFETY: Ending a process that is gone only fails.
            unsafe {
                if let Some(process) = Handle::new(OpenProcess(PROCESS_TERMINATE, 0, process)) {
                    TerminateProcess(process.0, 1);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/* Room */

/// How much room there is where `folder` is, or will be.
fn free_in(folder: &Path) -> u64 {
    let there = folder.ancestors().find(|folder| folder.is_dir()).unwrap_or(folder);
    let (there, mut free) = (wide(there), 0u64);
    // SAFETY: The path ends with a zero.
    unsafe { GetDiskFreeSpaceExW(there.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    free
}

pub fn place(folder: PathBuf) -> Place {
    Place {
        free: free_in(&folder),
        folder,
    }
}

/// The drive with the most room, if Zendia fits there and it isn't the one `full` is on.
pub fn elsewhere(needs: u64, full: &Place) -> Option<Place> {
    // SAFETY: It takes nothing.
    let drives = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|drive| drives >> drive & 1 == 1)
        .map(|drive| format!("{}:\\", char::from(b'A' + drive)))
        // SAFETY: The path ends with a zero.
        .filter(|root| unsafe { GetDriveTypeW(wide(root).as_ptr()) } == DRIVE_FIXED)
        .map(|root| place(Path::new(&root).join("Zendia")))
        .filter(|place| place.drive() != full.drive() && place.free >= needs)
        .max_by_key(|place| place.free)
}

/* The desktop */

fn monitor(monitor: HMONITOR) -> Option<(Area, f32)> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        // SAFETY: All of it is numbers.
        ..unsafe { std::mem::zeroed() }
    };
    let (mut across, mut down) = (96, 96);
    // SAFETY: `info` says how large it is.
    unsafe {
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut across, &mut down);
    }
    let RECT {
        left,
        top,
        right,
        bottom,
    } = info.rcWork;
    let area = Area {
        x: left as f32,
        y: top as f32,
        w: (right - left) as f32,
        h: (bottom - top) as f32,
    };
    Some((area, across.max(48) as f32 / 96.0))
}

/// The screen the pointer is on, without its taskbar, and how large it shows things.
pub fn screen_at_pointer() -> Option<(Area, f32)> {
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: `at` takes a point.
    monitor(unsafe {
        GetCursorPos(&mut at);
        MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)
    })
}

pub fn screen_of(window: isize) -> Option<(Area, f32)> {
    // SAFETY: For a window that is no more, it says the nearest screen.
    monitor(unsafe { MonitorFromWindow(window as _, MONITOR_DEFAULTTONEAREST) })
}

/// All screens as they look now, at half size: the glass blurs it anyway. It stays in memory, and goes with the window.
pub fn picture() -> Option<Desktop> {
    // SAFETY: All that is made here is freed here, and the pixels are read before their bitmap goes.
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        );
        let (half_w, half_h) = (w / 2, h / 2);
        if half_w <= 0 || half_h <= 0 {
            return None;
        }
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return None;
        }
        let memory = CreateCompatibleDC(screen);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: half_w,
                // The first row is the top one.
                biHeight: -half_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..std::mem::zeroed()
            },
            ..std::mem::zeroed()
        };
        let mut pixels = std::ptr::null_mut();
        let bitmap = CreateDIBSection(memory, &info, DIB_RGB_COLORS, &mut pixels, std::ptr::null_mut(), 0);
        let mut image = None;
        if !bitmap.is_null() && !pixels.is_null() {
            let before = SelectObject(memory, bitmap);
            SetStretchBltMode(memory, HALFTONE);
            if StretchBlt(memory, 0, 0, half_w, half_h, screen, x, y, w, h, SRCCOPY) != 0 {
                let row = half_w as usize * 4;
                let bytes = std::slice::from_raw_parts(pixels.cast::<u8>(), row * half_h as usize);
                let info = ImageInfo::new((half_w, half_h), ColorType::BGRA8888, AlphaType::Opaque, None);
                image = skia_safe::images::raster_from_data(&info, Data::new_copy(bytes), row);
            }
            SelectObject(memory, before);
        }
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        Some(Desktop {
            image: image?,
            area: Area {
                x: x as f32,
                y: y as f32,
                w: w as f32,
                h: h as f32,
            },
            shown: false,
        })
    }
}

pub fn open_page(address: &str) {
    let (open, address) = (wide("open"), wide(address));
    // SAFETY: Both texts end with a zero.
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            open.as_ptr(),
            address.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}
