/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! System now-playing integration (MPRIS on Linux, stubs behind one cross-platform trait for macOS and Windows).
//!
//! Fed from the browser core's front media session (including playback in the active tab, background tabs, or PiP)
//! and routes media-key / desktop widget buttons back into the core.

use crate::model::{MediaSession, MediaSessionId};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Playback status reported to the platform's media controller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MprisPlaybackStatus {
    Playing,
    Paused,
    #[default]
    Stopped,
}

impl MprisPlaybackStatus {
    pub fn as_mpris_str(self) -> &'static str {
        match self {
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
        }
    }
}

/// Snapshot of the active media session published to the OS now-playing surface.
#[derive(Clone, Debug, PartialEq)]
pub struct MprisSnapshot {
    pub session_id: MediaSessionId,
    pub status: MprisPlaybackStatus,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// `file://...` or `https://...` artwork URL when available.
    pub artwork_url: Option<String>,
    /// Track duration in microseconds, or `None` for live streams / unknown duration.
    pub length_us: Option<i64>,
    /// Playback position in microseconds at `updated_at`.
    pub position_us: i64,
    pub rate: f64,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
    pub can_control: bool,
    pub updated_at: Instant,
}

impl MprisSnapshot {
    /// Builds a platform snapshot from a core [`MediaSession`].
    pub fn from_session(session: &MediaSession) -> Self {
        let seekable = crate::media::has_seekable_duration(session);
        let length_us = seekable
            .then_some(session.duration_secs)
            .flatten()
            .map(|secs| (f64::from(secs) * 1_000_000.0).round() as i64);
        let position_us = (f64::from(session.position_secs.max(0.0)) * 1_000_000.0).round() as i64;
        Self {
            session_id: session.id,
            status: if session.is_playing {
                MprisPlaybackStatus::Playing
            } else {
                MprisPlaybackStatus::Paused
            },
            title: session.title.clone(),
            artist: session.artist.clone(),
            album: session.album.clone(),
            artwork_url: session.artwork_url.clone(),
            length_us,
            position_us,
            rate: f64::from(if session.playback_rate > 0.0 {
                session.playback_rate
            } else {
                1.0
            }),
            can_go_next: session.has_next,
            can_go_previous: session.has_previous,
            can_play: true,
            can_pause: true,
            can_seek: seekable && session.can_seek,
            can_control: true,
            updated_at: Instant::now(),
        }
    }

    /// Extrapolated playback position in microseconds at `now`.
    pub fn position_at(&self, now: Instant) -> i64 {
        let mut pos = self.position_us;
        if self.status == MprisPlaybackStatus::Playing && now >= self.updated_at {
            let elapsed_us = now.duration_since(self.updated_at).as_micros() as f64;
            pos += (elapsed_us * self.rate).round() as i64;
        }
        if let Some(len) = self.length_us {
            pos.clamp(0, len.max(0))
        } else {
            pos.max(0)
        }
    }

    /// Compares metadata and capabilities (ignoring small clock-drift in `updated_at` / extrapolated position).
    pub fn same_metadata_and_caps(&self, other: &Self) -> bool {
        self.session_id == other.session_id
            && self.status == other.status
            && self.title == other.title
            && self.artist == other.artist
            && self.album == other.album
            && self.artwork_url == other.artwork_url
            && self.length_us == other.length_us
            && (self.rate - other.rate).abs() < 0.001
            && self.can_go_next == other.can_go_next
            && self.can_go_previous == other.can_go_previous
            && self.can_play == other.can_play
            && self.can_pause == other.can_pause
            && self.can_seek == other.can_seek
            && self.can_control == other.can_control
    }

    pub fn track_object_path(&self) -> String {
        format!("/org/zendia/MediaSession/{}", self.session_id.0)
    }
}

/// Incoming media control command from desktop media keys or an MPRIS client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MprisCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    SeekOffsetUs(i64),
    SetPositionUs(i64),
    Raise,
    Quit,
}

/// Callback invoked when the OS media widget or hardware media keys trigger an action.
pub type MprisHandler = Arc<dyn Fn(MprisCommand) + Send + Sync>;

/// Cross-platform now-playing backend (MPRIS on Linux, `MPNowPlayingInfoCenter` on macOS, SMTC on Windows).
pub trait MediaPlatformBackend: Send + Sync {
    fn update(&self, state: Option<MprisSnapshot>);
}

/// No-op backend for headless tests, gallery, and platforms not yet wired.
#[derive(Default)]
pub struct NoopMediaPlatformBackend;

impl MediaPlatformBackend for NoopMediaPlatformBackend {
    fn update(&self, _state: Option<MprisSnapshot>) {}
}

/// Creates the platform's now-playing backend, forwarding incoming controls to `handler`.
pub fn platform_media_backend(handler: MprisHandler) -> Arc<dyn MediaPlatformBackend> {
    #[cfg(target_os = "linux")]
    {
        Arc::new(LinuxMprisBackend::new(handler))
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsMediaKeysBackend::new(handler))
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = handler;
        Arc::new(NoopMediaPlatformBackend)
    }
}

/// Registers the primary Win32 `HWND` so the Windows 11 System Media Transport Controls (SMTC) flyout can attach to
/// Zendia's window and show rich media metadata and playback buttons. No-op on non-Windows platforms.
pub fn set_windows_smtc_hwnd(hwnd: isize) {
    #[cfg(target_os = "windows")]
    windows::set_hwnd(hwnd);
    #[cfg(not(target_os = "windows"))]
    let _ = hwnd;
}

#[cfg(target_os = "windows")]
mod windows {
    use super::{MediaPlatformBackend, MprisCommand, MprisHandler, MprisPlaybackStatus, MprisSnapshot};
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::sync::{Mutex, OnceLock, mpsc};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_SYSKEYDOWN,
    };
    use windows_sys::core::{GUID, HRESULT};

    const VK_MEDIA_NEXT_TRACK: u32 = 0xB0;
    const VK_MEDIA_PREV_TRACK: u32 = 0xB1;
    const VK_MEDIA_STOP: u32 = 0xB2;
    const VK_MEDIA_PLAY_PAUSE: u32 = 0xB3;

    const IID_IUNKNOWN: GUID = GUID {
        data1: 0x0000_0000,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };
    const IID_IAGILE_OBJECT: GUID = GUID {
        data1: 0x94ea_2b94,
        data2: 0xe9cc,
        data3: 0x49e0,
        data4: [0xc0, 0xff, 0xee, 0x64, 0xca, 0x8f, 0x5b, 0x90],
    };
    const IID_SMTC_INTEROP: GUID = GUID {
        data1: 0xddb0_472d,
        data2: 0xc911,
        data3: 0x4a1f,
        data4: [0x86, 0xd9, 0xdc, 0x3d, 0x71, 0xa9, 0x5f, 0x5a],
    };
    const IID_SMTC: GUID = GUID {
        data1: 0x99fa_3ff4,
        data2: 0x1742,
        data3: 0x42a6,
        data4: [0x90, 0x2e, 0x08, 0x7d, 0x41, 0xf9, 0x65, 0xec],
    };
    const IID_BUTTON_PRESSED_HANDLER: GUID = GUID {
        data1: 0x0557_e996,
        data2: 0x7b23,
        data3: 0x5bae,
        data4: [0xaa, 0x81, 0xea, 0x0d, 0x67, 0x11, 0x43, 0xa4],
    };

    const S_OK: HRESULT = 0;
    const E_NOINTERFACE: HRESULT = 0x8000_4002u32 as i32;

    type HString = *mut c_void;
    type RoInitializeFn = unsafe extern "system" fn(i32) -> HRESULT;
    type RoGetActivationFactoryFn = unsafe extern "system" fn(HString, *const GUID, *mut *mut c_void) -> HRESULT;
    type WindowsCreateStringFn = unsafe extern "system" fn(*const u16, u32, *mut HString) -> HRESULT;
    type WindowsDeleteStringFn = unsafe extern "system" fn(HString) -> HRESULT;

    struct WinRtApi {
        ro_initialize: RoInitializeFn,
        ro_get_activation_factory: RoGetActivationFactoryFn,
        create_string: WindowsCreateStringFn,
        delete_string: WindowsDeleteStringFn,
    }

    impl WinRtApi {
        unsafe fn load() -> Option<Self> {
            let name: Vec<u16> = "combase.dll\0".encode_utf16().collect();
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return None;
            }
            let ro_initialize = unsafe { GetProcAddress(module, b"RoInitialize\0".as_ptr())? };
            let ro_get_activation_factory = unsafe { GetProcAddress(module, b"RoGetActivationFactory\0".as_ptr())? };
            let create_string = unsafe { GetProcAddress(module, b"WindowsCreateString\0".as_ptr())? };
            let delete_string = unsafe { GetProcAddress(module, b"WindowsDeleteString\0".as_ptr())? };
            Some(Self {
                ro_initialize: unsafe { std::mem::transmute(ro_initialize) },
                ro_get_activation_factory: unsafe { std::mem::transmute(ro_get_activation_factory) },
                create_string: unsafe { std::mem::transmute(create_string) },
                delete_string: unsafe { std::mem::transmute(delete_string) },
            })
        }

        unsafe fn make_hstring(&self, s: &str) -> HString {
            let utf16: Vec<u16> = s.encode_utf16().collect();
            let mut h: HString = std::ptr::null_mut();
            let hr = unsafe { (self.create_string)(utf16.as_ptr(), utf16.len() as u32, &mut h) };
            if hr >= 0 { h } else { std::ptr::null_mut() }
        }

        unsafe fn free_hstring(&self, h: HString) {
            if !h.is_null() {
                let _ = unsafe { (self.delete_string)(h) };
            }
        }
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct ISmtcInteropVtbl {
        base: IUnknownVtbl,
        get_iids: *const c_void,
        get_runtime_class_name: *const c_void,
        get_trust_level: *const c_void,
        get_for_window: unsafe extern "system" fn(*mut c_void, HWND, *const GUID, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct ISmtcVtbl {
        base: IUnknownVtbl,
        get_iids: *const c_void,
        get_runtime_class_name: *const c_void,
        get_trust_level: *const c_void,
        get_playback_status: *const c_void,
        put_playback_status: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
        get_display_updater: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        get_sound_level: *const c_void,
        get_is_enabled: *const c_void,
        put_is_enabled: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        get_is_play_enabled: *const c_void,
        put_is_play_enabled: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        get_is_stop_enabled: *const c_void,
        put_is_stop_enabled: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        get_is_pause_enabled: *const c_void,
        put_is_pause_enabled: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        get_is_record_enabled: *const c_void,
        put_is_record_enabled: *const c_void,
        get_is_fast_forward_enabled: *const c_void,
        put_is_fast_forward_enabled: *const c_void,
        get_is_rewind_enabled: *const c_void,
        put_is_rewind_enabled: *const c_void,
        get_is_previous_enabled: *const c_void,
        put_is_previous_enabled: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        get_is_next_enabled: *const c_void,
        put_is_next_enabled: unsafe extern "system" fn(*mut c_void, u8) -> HRESULT,
        get_is_channel_up_enabled: *const c_void,
        put_is_channel_up_enabled: *const c_void,
        get_is_channel_down_enabled: *const c_void,
        put_is_channel_down_enabled: *const c_void,
        add_button_pressed: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut i64) -> HRESULT,
        remove_button_pressed: unsafe extern "system" fn(*mut c_void, i64) -> HRESULT,
    }

    #[repr(C)]
    struct IDisplayUpdaterVtbl {
        base: IUnknownVtbl,
        get_iids: *const c_void,
        get_runtime_class_name: *const c_void,
        get_trust_level: *const c_void,
        get_type: *const c_void,
        put_type: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
        get_app_media_id: *const c_void,
        put_app_media_id: *const c_void,
        get_thumbnail: *const c_void,
        put_thumbnail: *const c_void,
        get_music_properties: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
        get_video_properties: *const c_void,
        get_image_properties: *const c_void,
        copy_from_file_async: *const c_void,
        clear_all: unsafe extern "system" fn(*mut c_void) -> HRESULT,
        update: unsafe extern "system" fn(*mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct IMusicDisplayPropertiesVtbl {
        base: IUnknownVtbl,
        get_iids: *const c_void,
        get_runtime_class_name: *const c_void,
        get_trust_level: *const c_void,
        get_title: *const c_void,
        put_title: unsafe extern "system" fn(*mut c_void, HString) -> HRESULT,
        get_album_artist: *const c_void,
        put_album_artist: unsafe extern "system" fn(*mut c_void, HString) -> HRESULT,
        get_artist: *const c_void,
        put_artist: unsafe extern "system" fn(*mut c_void, HString) -> HRESULT,
    }

    #[repr(C)]
    struct IButtonArgsVtbl {
        base: IUnknownVtbl,
        get_iids: *const c_void,
        get_runtime_class_name: *const c_void,
        get_trust_level: *const c_void,
        get_button: unsafe extern "system" fn(*mut c_void, *mut i32) -> HRESULT,
    }

    #[repr(C)]
    struct ButtonPressedHandlerVtbl {
        query_interface: unsafe extern "system" fn(*mut ButtonPressedHandler, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut ButtonPressedHandler) -> u32,
        release: unsafe extern "system" fn(*mut ButtonPressedHandler) -> u32,
        invoke: unsafe extern "system" fn(*mut ButtonPressedHandler, *mut c_void, *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct ButtonPressedHandler {
        vtbl: *const ButtonPressedHandlerVtbl,
        refs: AtomicU32,
    }

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    unsafe extern "system" fn handler_qi(
        this: *mut ButtonPressedHandler,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || out.is_null() {
            return E_NOINTERFACE;
        }
        let iid = unsafe { &*riid };
        if guid_eq(iid, &IID_IUNKNOWN)
            || guid_eq(iid, &IID_IAGILE_OBJECT)
            || guid_eq(iid, &IID_BUTTON_PRESSED_HANDLER)
        {
            unsafe {
                (*this).refs.fetch_add(1, Ordering::Relaxed);
                *out = this.cast();
            }
            S_OK
        } else {
            unsafe { *out = std::ptr::null_mut() };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn handler_add_ref(this: *mut ButtonPressedHandler) -> u32 {
        unsafe { (*this).refs.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn handler_release(this: *mut ButtonPressedHandler) -> u32 {
        let prev = unsafe { (*this).refs.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            unsafe { drop(Box::from_raw(this)) };
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn handler_invoke(
        _this: *mut ButtonPressedHandler,
        _sender: *mut c_void,
        args: *mut c_void,
    ) -> HRESULT {
        if args.is_null() {
            return S_OK;
        }
        let mut button: i32 = -1;
        let vtbl = unsafe { *(args as *const *const IButtonArgsVtbl) };
        if unsafe { ((*vtbl).get_button)(args, &mut button) } >= 0 {
            let cmd = match button {
                0 => Some(MprisCommand::Play),
                1 => Some(MprisCommand::Pause),
                2 => Some(MprisCommand::Stop),
                6 => Some(MprisCommand::Next),
                7 => Some(MprisCommand::Previous),
                _ => None,
            };
            if let Some(cmd) = cmd {
                let handler = hook_state().lock().unwrap_or_else(|e| e.into_inner()).handler.clone();
                if let Some(handler) = handler {
                    std::thread::spawn(move || handler(cmd));
                }
            }
        }
        S_OK
    }

    static HANDLER_VTBL: ButtonPressedHandlerVtbl = ButtonPressedHandlerVtbl {
        query_interface: handler_qi,
        add_ref: handler_add_ref,
        release: handler_release,
        invoke: handler_invoke,
    };

    unsafe fn release_com(ptr: *mut c_void) {
        if !ptr.is_null() {
            let vtbl = unsafe { *(ptr as *const *const IUnknownVtbl) };
            unsafe { ((*vtbl).release)(ptr) };
        }
    }

    enum SmtcMsg {
        SetHwnd(isize),
        Update(Option<MprisSnapshot>),
    }

    struct HookState {
        handler: Option<MprisHandler>,
        has_active_session: bool,
    }

    static SMTC_ACTIVE: AtomicBool = AtomicBool::new(false);
    static SMTC_HWND: AtomicIsize = AtomicIsize::new(0);

    fn smtc_tx() -> &'static Mutex<Option<mpsc::Sender<SmtcMsg>>> {
        static TX: OnceLock<Mutex<Option<mpsc::Sender<SmtcMsg>>>> = OnceLock::new();
        TX.get_or_init(|| Mutex::new(None))
    }

    pub(super) fn set_hwnd(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        SMTC_HWND.store(hwnd, Ordering::Relaxed);
        if let Some(tx) = smtc_tx().lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(SmtcMsg::SetHwnd(hwnd));
        }
    }

    fn hook_state() -> &'static Mutex<HookState> {
        static STATE: OnceLock<Mutex<HookState>> = OnceLock::new();
        STATE.get_or_init(|| {
            Mutex::new(HookState {
                handler: None,
                has_active_session: false,
            })
        })
    }

    unsafe extern "system" fn low_level_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        // When Windows 11 SMTC is attached, Windows delivers hardware media keys straight to SMTC's ButtonPressed
        // callback; skip the fallback hook so we never double-toggle Play/Pause.
        if !SMTC_ACTIVE.load(Ordering::Relaxed)
            && code >= 0
            && (wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN)
        {
            let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
            let cmd = match kb.vkCode {
                VK_MEDIA_PLAY_PAUSE => Some(MprisCommand::PlayPause),
                VK_MEDIA_NEXT_TRACK => Some(MprisCommand::Next),
                VK_MEDIA_PREV_TRACK => Some(MprisCommand::Previous),
                VK_MEDIA_STOP => Some(MprisCommand::Stop),
                _ => None,
            };
            if let Some(cmd) = cmd {
                let handler = {
                    let state = hook_state().lock().unwrap_or_else(|e| e.into_inner());
                    state.has_active_session.then(|| state.handler.clone()).flatten()
                };
                if let Some(handler) = handler {
                    std::thread::spawn(move || handler(cmd));
                }
            }
        }
        unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
    }

    unsafe fn attach_smtc_for_hwnd(api: &WinRtApi, hwnd: isize) -> Option<(*mut c_void, i64)> {
        if hwnd == 0 {
            return None;
        }
        let class_name = unsafe { api.make_hstring("Windows.Media.SystemMediaTransportControls") };
        if class_name.is_null() {
            return None;
        }
        let mut interop: *mut c_void = std::ptr::null_mut();
        let hr = unsafe { (api.ro_get_activation_factory)(class_name, &IID_SMTC_INTEROP, &mut interop) };
        unsafe { api.free_hstring(class_name) };
        if hr < 0 || interop.is_null() {
            return None;
        }
        let mut smtc: *mut c_void = std::ptr::null_mut();
        let interop_vtbl = unsafe { *(interop as *const *const ISmtcInteropVtbl) };
        let hr = unsafe { ((*interop_vtbl).get_for_window)(interop, hwnd as HWND, &IID_SMTC, &mut smtc) };
        unsafe { release_com(interop) };
        if hr < 0 || smtc.is_null() {
            return None;
        }
        let handler = Box::into_raw(Box::new(ButtonPressedHandler {
            vtbl: &HANDLER_VTBL,
            refs: AtomicU32::new(1),
        }));
        let mut token: i64 = 0;
        let smtc_vtbl = unsafe { *(smtc as *const *const ISmtcVtbl) };
        let hr = unsafe { ((*smtc_vtbl).add_button_pressed)(smtc, handler.cast(), &mut token) };
        unsafe { handler_release(handler) };
        if hr < 0 {
            unsafe { release_com(smtc) };
            return None;
        }
        Some((smtc, token))
    }

    unsafe fn apply_smtc_snapshot(api: &WinRtApi, smtc: *mut c_void, snap: Option<&MprisSnapshot>) {
        let smtc_vtbl = unsafe { *(smtc as *const *const ISmtcVtbl) };
        let Some(s) = snap else {
            unsafe {
                let _ = ((*smtc_vtbl).put_is_enabled)(smtc, 0);
                let _ = ((*smtc_vtbl).put_playback_status)(smtc, 0); // Closed
            }
            return;
        };
        let status = match s.status {
            MprisPlaybackStatus::Playing => 3,
            MprisPlaybackStatus::Paused => 4,
            MprisPlaybackStatus::Stopped => 2,
        };
        unsafe {
            let _ = ((*smtc_vtbl).put_is_enabled)(smtc, 1);
            let _ = ((*smtc_vtbl).put_is_play_enabled)(smtc, u8::from(s.can_play));
            let _ = ((*smtc_vtbl).put_is_pause_enabled)(smtc, u8::from(s.can_pause));
            let _ = ((*smtc_vtbl).put_is_stop_enabled)(smtc, 1);
            let _ = ((*smtc_vtbl).put_is_next_enabled)(smtc, u8::from(s.can_go_next));
            let _ = ((*smtc_vtbl).put_is_previous_enabled)(smtc, u8::from(s.can_go_previous));
            let _ = ((*smtc_vtbl).put_playback_status)(smtc, status);
        }

        let mut updater: *mut c_void = std::ptr::null_mut();
        if unsafe { ((*smtc_vtbl).get_display_updater)(smtc, &mut updater) } >= 0 && !updater.is_null() {
            let upd_vtbl = unsafe { *(updater as *const *const IDisplayUpdaterVtbl) };
            unsafe {
                let _ = ((*upd_vtbl).put_type)(updater, 1); // Music
            }
            let mut music: *mut c_void = std::ptr::null_mut();
            if unsafe { ((*upd_vtbl).get_music_properties)(updater, &mut music) } >= 0 && !music.is_null() {
                let music_vtbl = unsafe { *(music as *const *const IMusicDisplayPropertiesVtbl) };
                let title_h = unsafe { api.make_hstring(&s.title) };
                let artist_h = unsafe { api.make_hstring(&s.artist) };
                let album_h = unsafe { api.make_hstring(&s.album) };
                unsafe {
                    if !title_h.is_null() {
                        let _ = ((*music_vtbl).put_title)(music, title_h);
                        api.free_hstring(title_h);
                    }
                    if !artist_h.is_null() {
                        let _ = ((*music_vtbl).put_artist)(music, artist_h);
                        api.free_hstring(artist_h);
                    }
                    if !album_h.is_null() {
                        let _ = ((*music_vtbl).put_album_artist)(music, album_h);
                        api.free_hstring(album_h);
                    }
                    release_com(music);
                }
            }
            unsafe {
                let _ = ((*upd_vtbl).update)(updater);
                release_com(updater);
            }
        }
    }

    fn run_smtc_worker(rx: mpsc::Receiver<SmtcMsg>) {
        let Some(api) = (unsafe { WinRtApi::load() }) else {
            return;
        };
        // RO_INIT_MULTITHREADED = 1
        let _ = unsafe { (api.ro_initialize)(1) };

        let mut attached: Option<(isize, *mut c_void, i64)> = None;
        let mut last_snapshot: Option<MprisSnapshot> = None;

        let initial_hwnd = SMTC_HWND.load(Ordering::Relaxed);
        if initial_hwnd != 0
            && let Some((smtc, token)) = unsafe { attach_smtc_for_hwnd(&api, initial_hwnd) }
        {
            SMTC_ACTIVE.store(true, Ordering::Relaxed);
            attached = Some((initial_hwnd, smtc, token));
        }

        while let Ok(msg) = rx.recv() {
            match msg {
                SmtcMsg::SetHwnd(hwnd) => {
                    if hwnd == 0 || attached.as_ref().is_some_and(|(cur, _, _)| *cur == hwnd) {
                        continue;
                    }
                    if let Some((_, old_smtc, old_tok)) = attached.take() {
                        let vtbl = unsafe { *(old_smtc as *const *const ISmtcVtbl) };
                        unsafe {
                            let _ = ((*vtbl).remove_button_pressed)(old_smtc, old_tok);
                            release_com(old_smtc);
                        }
                        SMTC_ACTIVE.store(false, Ordering::Relaxed);
                    }
                    if let Some((smtc, token)) = unsafe { attach_smtc_for_hwnd(&api, hwnd) } {
                        SMTC_ACTIVE.store(true, Ordering::Relaxed);
                        unsafe { apply_smtc_snapshot(&api, smtc, last_snapshot.as_ref()) };
                        attached = Some((hwnd, smtc, token));
                    }
                }
                SmtcMsg::Update(snap) => {
                    last_snapshot = snap;
                    if attached.is_none() {
                        let hwnd = SMTC_HWND.load(Ordering::Relaxed);
                        if hwnd != 0
                            && let Some((smtc, token)) = unsafe { attach_smtc_for_hwnd(&api, hwnd) }
                        {
                            SMTC_ACTIVE.store(true, Ordering::Relaxed);
                            attached = Some((hwnd, smtc, token));
                        }
                    }
                    if let Some((_, smtc, _)) = attached {
                        unsafe { apply_smtc_snapshot(&api, smtc, last_snapshot.as_ref()) };
                    }
                }
            }
        }
    }

    /// Windows 11 SMTC media flyout + hardware media key fallback controller.
    pub struct WindowsMediaKeysBackend;

    impl WindowsMediaKeysBackend {
        pub fn new(handler: MprisHandler) -> Self {
            {
                let mut state = hook_state().lock().unwrap_or_else(|e| e.into_inner());
                state.handler = Some(handler);
            }
            static STARTED: OnceLock<()> = OnceLock::new();
            STARTED.get_or_init(|| {
                let (tx, rx) = mpsc::channel::<SmtcMsg>();
                *smtc_tx().lock().unwrap_or_else(|e| e.into_inner()) = Some(tx);
                let _ = std::thread::Builder::new()
                    .name("zendia-win-smtc".into())
                    .spawn(move || run_smtc_worker(rx));
                let _ = std::thread::Builder::new()
                    .name("zendia-win-media-keys".into())
                    .spawn(|| {
                        let hook = unsafe {
                            SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_keyboard_proc), std::ptr::null_mut(), 0)
                        };
                        if hook.is_null() {
                            return;
                        }
                        let mut msg: MSG = unsafe { std::mem::zeroed() };
                        while unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) } > 0 {
                            unsafe {
                                TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                        unsafe { UnhookWindowsHookEx(hook) };
                    });
            });
            Self
        }
    }

    impl MediaPlatformBackend for WindowsMediaKeysBackend {
        fn update(&self, state: Option<MprisSnapshot>) {
            {
                let mut guard = hook_state().lock().unwrap_or_else(|e| e.into_inner());
                guard.has_active_session = state.is_some();
            }
            if let Some(tx) = smtc_tx().lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(SmtcMsg::Update(state));
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{MediaPlatformBackend, MprisCommand, MprisHandler, MprisPlaybackStatus, MprisSnapshot};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Instant;
    use zbus::interface;
    use zbus::object_server::SignalEmitter;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    const MPRIS_PATH: &str = "/org/mpris/MediaPlayer2";

    struct SharedState {
        snapshot: Option<MprisSnapshot>,
    }

    struct MediaPlayer2Root {
        handler: MprisHandler,
    }

    #[interface(name = "org.mpris.MediaPlayer2")]
    impl MediaPlayer2Root {
        fn raise(&self) {
            (self.handler)(MprisCommand::Raise);
        }

        fn quit(&self) {
            (self.handler)(MprisCommand::Quit);
        }

        #[zbus(property)]
        fn can_quit(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn can_raise(&self) -> bool {
            true
        }

        #[zbus(property)]
        fn has_track_list(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn identity(&self) -> String {
            "Zendia".to_string()
        }

        #[zbus(property)]
        fn desktop_entry(&self) -> String {
            "zendia".to_string()
        }

        #[zbus(property)]
        fn supported_uri_schemes(&self) -> Vec<String> {
            Vec::new()
        }

        #[zbus(property)]
        fn supported_mime_types(&self) -> Vec<String> {
            Vec::new()
        }
    }

    struct MediaPlayer2Player {
        shared: Arc<Mutex<SharedState>>,
        handler: MprisHandler,
    }

    impl MediaPlayer2Player {
        fn snapshot(&self) -> Option<MprisSnapshot> {
            self.shared.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone()
        }
    }

    #[interface(name = "org.mpris.MediaPlayer2.Player")]
    impl MediaPlayer2Player {
        fn next(&self) {
            (self.handler)(MprisCommand::Next);
        }

        fn previous(&self) {
            (self.handler)(MprisCommand::Previous);
        }

        fn pause(&self) {
            (self.handler)(MprisCommand::Pause);
        }

        fn play_pause(&self) {
            (self.handler)(MprisCommand::PlayPause);
        }

        fn stop(&self) {
            (self.handler)(MprisCommand::Stop);
        }

        fn play(&self) {
            (self.handler)(MprisCommand::Play);
        }

        fn seek(&self, offset: i64) {
            (self.handler)(MprisCommand::SeekOffsetUs(offset));
        }

        fn set_position(&self, _track_id: OwnedObjectPath, position: i64) {
            (self.handler)(MprisCommand::SetPositionUs(position.max(0)));
        }

        fn open_uri(&self, _uri: String) {}

        #[zbus(signal)]
        async fn seeked(emitter: &SignalEmitter<'_>, position: i64) -> zbus::Result<()>;

        #[zbus(property)]
        fn playback_status(&self) -> String {
            self.snapshot()
                .map(|s| s.status)
                .unwrap_or(MprisPlaybackStatus::Stopped)
                .as_mpris_str()
                .to_string()
        }

        #[zbus(property)]
        fn loop_status(&self) -> String {
            "None".to_string()
        }

        #[zbus(property)]
        fn rate(&self) -> f64 {
            self.snapshot().map(|s| s.rate).unwrap_or(1.0)
        }

        #[zbus(property)]
        fn shuffle(&self) -> bool {
            false
        }

        #[zbus(property)]
        fn metadata(&self) -> HashMap<String, OwnedValue> {
            let mut map: HashMap<String, OwnedValue> = HashMap::new();
            let Some(snap) = self.snapshot() else {
                if let Ok(path) = ObjectPath::try_from("/org/mpris/MediaPlayer2/TrackList/NoTrack")
                    && let Ok(val) = OwnedValue::try_from(Value::from(path))
                {
                    map.insert("mpris:trackid".to_string(), val);
                }
                return map;
            };
            let track_path = snap.track_object_path();
            if let Ok(path) = ObjectPath::try_from(track_path.as_str())
                && let Ok(val) = OwnedValue::try_from(Value::from(path))
            {
                map.insert("mpris:trackid".to_string(), val);
            }
            if !snap.title.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(snap.title.as_str()))
            {
                map.insert("xesam:title".to_string(), val);
            }
            if !snap.artist.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(vec![snap.artist.clone()]))
            {
                map.insert("xesam:artist".to_string(), val);
            }
            if !snap.album.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(snap.album.as_str()))
            {
                map.insert("xesam:album".to_string(), val);
            }
            if let Some(length_us) = snap.length_us
                && let Ok(val) = OwnedValue::try_from(Value::from(length_us))
            {
                map.insert("mpris:length".to_string(), val);
            }
            if let Some(art) = &snap.artwork_url
                && !art.is_empty()
                && let Ok(val) = OwnedValue::try_from(Value::from(art.as_str()))
            {
                map.insert("mpris:artUrl".to_string(), val);
            }
            map
        }

        #[zbus(property)]
        fn volume(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn position(&self) -> i64 {
            self.snapshot().map(|s| s.position_at(Instant::now())).unwrap_or(0)
        }

        #[zbus(property)]
        fn minimum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn maximum_rate(&self) -> f64 {
            1.0
        }

        #[zbus(property)]
        fn can_go_next(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_go_next)
        }

        #[zbus(property)]
        fn can_go_previous(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_go_previous)
        }

        #[zbus(property)]
        fn can_play(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_play)
        }

        #[zbus(property)]
        fn can_pause(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_pause)
        }

        #[zbus(property)]
        fn can_seek(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_seek)
        }

        #[zbus(property)]
        fn can_control(&self) -> bool {
            self.snapshot().is_some_and(|s| s.can_control)
        }
    }

    /// Linux MPRIS2 D-Bus backend owning `org.mpris.MediaPlayer2.zendia.instance<pid>` on the session bus.
    pub struct LinuxMprisBackend {
        tx: Mutex<Option<mpsc::Sender<Option<MprisSnapshot>>>>,
    }

    impl LinuxMprisBackend {
        pub fn new(handler: MprisHandler) -> Self {
            let (tx, rx) = mpsc::channel::<Option<MprisSnapshot>>();
            let _ = std::thread::Builder::new()
                .name("zendia-mpris".into())
                .spawn(move || run_server(handler, rx));
            Self {
                tx: Mutex::new(Some(tx)),
            }
        }
    }

    impl MediaPlatformBackend for LinuxMprisBackend {
        fn update(&self, state: Option<MprisSnapshot>) {
            if let Some(tx) = self.tx.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let _ = tx.send(state);
            }
        }
    }

    fn run_server(handler: MprisHandler, rx: mpsc::Receiver<Option<MprisSnapshot>>) {
        let shared = Arc::new(Mutex::new(SharedState { snapshot: None }));
        let bus_name = format!("org.mpris.MediaPlayer2.zendia.instance{}", std::process::id());
        let root = MediaPlayer2Root {
            handler: Arc::clone(&handler),
        };
        let player = MediaPlayer2Player {
            shared: Arc::clone(&shared),
            handler,
        };
        let Ok(builder) = zbus::blocking::connection::Builder::session() else {
            return;
        };
        let Ok(builder) = builder.name(bus_name.as_str()) else {
            return;
        };
        let Ok(builder) = builder.serve_at(MPRIS_PATH, root) else {
            return;
        };
        let Ok(builder) = builder.serve_at(MPRIS_PATH, player) else {
            return;
        };
        let Ok(conn) = builder.build() else {
            return;
        };

        let mut last: Option<MprisSnapshot> = None;
        while let Ok(next) = rx.recv() {
            let seek_jumped = match (&last, &next) {
                (Some(prev), Some(curr)) if prev.session_id == curr.session_id => {
                    let expected = prev.position_at(curr.updated_at);
                    (curr.position_us - expected).abs() > 1_500_000
                }
                _ => false,
            };
            let meta_changed = match (&last, &next) {
                (None, None) => false,
                (Some(a), Some(b)) => !a.same_metadata_and_caps(b),
                _ => true,
            };
            {
                let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                guard.snapshot = next.clone();
            }
            if let Ok(iface_ref) = conn.object_server().interface::<_, MediaPlayer2Player>(MPRIS_PATH) {
                let emitter = iface_ref.signal_emitter();
                if meta_changed {
                    let iface = iface_ref.get();
                    zbus::block_on(async {
                        let _ = iface.playback_status_changed(emitter).await;
                        let _ = iface.metadata_changed(emitter).await;
                        let _ = iface.rate_changed(emitter).await;
                        let _ = iface.can_go_next_changed(emitter).await;
                        let _ = iface.can_go_previous_changed(emitter).await;
                        let _ = iface.can_play_changed(emitter).await;
                        let _ = iface.can_pause_changed(emitter).await;
                        let _ = iface.can_seek_changed(emitter).await;
                        let _ = iface.can_control_changed(emitter).await;
                    });
                }
                if seek_jumped && let Some(curr) = &next {
                    let _ = zbus::block_on(MediaPlayer2Player::seeked(emitter, curr.position_us));
                }
            }
            last = next;
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::LinuxMprisBackend;

/// Deduplicating coordinator feeding the active platform backend from the core's front media session.
pub struct MprisCoordinator {
    backend: Mutex<Arc<dyn MediaPlatformBackend>>,
    last: Mutex<Option<MprisSnapshot>>,
}

impl Default for MprisCoordinator {
    fn default() -> Self {
        Self::new(Arc::new(NoopMediaPlatformBackend))
    }
}

impl MprisCoordinator {
    pub fn new(backend: Arc<dyn MediaPlatformBackend>) -> Self {
        Self {
            backend: Mutex::new(backend),
            last: Mutex::new(None),
        }
    }

    pub fn attach_backend(&self, backend: Arc<dyn MediaPlatformBackend>) {
        *self.backend.lock().unwrap_or_else(|e| e.into_inner()) = Arc::clone(&backend);
        let current = self.last.lock().unwrap_or_else(|e| e.into_inner()).clone();
        backend.update(current);
    }

    pub fn publish(&self, snapshot: Option<MprisSnapshot>) {
        let should_push = {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            let changed = match (&*last, &snapshot) {
                (None, None) => false,
                (Some(prev), Some(curr)) => {
                    !prev.same_metadata_and_caps(curr)
                        || (curr.position_us - prev.position_at(curr.updated_at)).abs() > 1_000_000
                }
                _ => true,
            };
            if changed {
                *last = snapshot.clone();
            }
            changed
        };
        if should_push {
            let backend = Arc::clone(&self.backend.lock().unwrap_or_else(|e| e.into_inner()));
            backend.update(snapshot);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::sample_session;
    use crate::model::TabId;
    use std::time::Duration;

    #[test]
    fn snapshot_extrapolates_position_while_playing_only() {
        let mut session = sample_session(MediaSessionId(1), TabId(2));
        session.position_secs = 10.0;
        session.duration_secs = Some(20.0);
        session.playback_rate = 1.0;
        session.is_playing = true;
        let snap = MprisSnapshot::from_session(&session);
        assert_eq!(snap.length_us, Some(20_000_000));
        assert_eq!(snap.position_at(snap.updated_at + Duration::from_secs(3)), 13_000_000);
        assert_eq!(snap.position_at(snap.updated_at + Duration::from_secs(30)), 20_000_000);

        session.is_playing = false;
        let paused = MprisSnapshot::from_session(&session);
        assert_eq!(
            paused.position_at(paused.updated_at + Duration::from_secs(5)),
            10_000_000
        );
    }

    #[test]
    fn live_stream_snapshot_hides_length_and_disables_seek() {
        let mut session = sample_session(MediaSessionId(2), TabId(3));
        session.duration_secs = Some(crate::media::LIVESTREAM_DURATION_THRESHOLD_SECS);
        let snap = MprisSnapshot::from_session(&session);
        assert_eq!(snap.length_us, None);
        assert!(!snap.can_seek);
    }
}
