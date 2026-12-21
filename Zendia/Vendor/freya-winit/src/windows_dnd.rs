//! Windows OLE drag-and-drop backend (`DoDragDrop` / `CF_HDROP` / `CF_UNICODETEXT` / `CF_HTML`)
//! for `freya-winit`.
//!
//! Incoming file drops already arrive via winit's `WindowEvent::HoveredFile`/`DroppedFile`;
//! this module adds outgoing OS drag initiation (`start_windows_drag`) and Win32 wire-format
//! encoders/decoders (`DROPFILES`, `CF_HTML`, `DROPEFFECT`) unit-tested on all platforms.

use std::path::PathBuf;

#[cfg(target_os = "windows")]
use crate::dnd::ExternalDndOfferKind;
use crate::dnd::{
    ExternalDndLink, ExternalDndPayload, ExternalDndPhase, OutgoingDragActions, OutgoingDragPayload,
    parse_incoming_payload,
};

/// Incoming Windows OLE drag-and-drop event delivered from `IDropTarget` to the event loop.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowsDndEvent {
    pub window_id: winit::window::WindowId,
    pub phase: ExternalDndPhase,
    pub phys_x: f64,
    pub phys_y: f64,
    pub payload: ExternalDndPayload,
}

/// Parses an incoming Windows text or `UniformResourceLocatorW` drop payload into links, files, or plain text.
pub fn decode_windows_drop_text_or_url(text: &str, is_url_format: bool) -> Option<ExternalDndPayload> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    if is_url_format {
        if let Some(parsed) = parse_incoming_payload("text/uri-list", trimmed.as_bytes()) {
            return Some(parsed);
        }
        return Some(ExternalDndPayload::Links(vec![ExternalDndLink {
            url: trimmed.to_string(),
            title: None,
        }]));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !trimmed.contains('\n')
        && !trimmed.contains('\r')
        && !trimmed.contains(' ')
        && (lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("ftp://")
            || lower.starts_with("ftps://")
            || lower.starts_with("magnet:?"))
    {
        return Some(ExternalDndPayload::Links(vec![ExternalDndLink {
            url: trimmed.to_string(),
            title: None,
        }]));
    }
    Some(ExternalDndPayload::Text(trimmed.to_string()))
}

/// Win32 OLE `DROPEFFECT_*` constants.
pub const DROPEFFECT_NONE: u32 = 0;
pub const DROPEFFECT_COPY: u32 = 1;
pub const DROPEFFECT_MOVE: u32 = 2;
pub const DROPEFFECT_LINK: u32 = 4;

/// Maps [`OutgoingDragActions`] to Win32 `DROPEFFECT_*` bitmask.
pub const fn drag_actions_to_dropeffect(actions: OutgoingDragActions) -> u32 {
    match actions {
        OutgoingDragActions::Copy => DROPEFFECT_COPY,
        OutgoingDragActions::CopyMove => DROPEFFECT_COPY | DROPEFFECT_MOVE,
        OutgoingDragActions::CopyLink => DROPEFFECT_COPY | DROPEFFECT_LINK,
        OutgoingDragActions::CopyMoveLink => DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
    }
}

/// Encodes local filesystem paths into a Win32 `CF_HDROP` (`DROPFILES` + double-NUL UTF-16LE list).
pub fn encode_hdrop_files(paths: &[PathBuf]) -> Vec<u8> {
    // DROPFILES struct is 20 bytes:
    // u32 pFiles (offset = 20), i32 pt.x (0), i32 pt.y (0), i32 fNC (0), i32 fWide (1)
    let mut out = Vec::with_capacity(20 + paths.len() * 64);
    out.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    out.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide = TRUE (UTF-16LE)

    for path in paths {
        let s = path.to_string_lossy();
        for unit in s.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes()); // NUL terminator
    }
    out.extend_from_slice(&0u16.to_le_bytes()); // double-NUL terminator
    out
}

/// Decodes a Win32 `CF_HDROP` (`DROPFILES`) byte buffer back into local paths.
pub fn decode_hdrop_files(bytes: &[u8]) -> Vec<PathBuf> {
    if bytes.len() < 20 {
        return Vec::new();
    }
    let offset = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let f_wide = i32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) != 0;
    if offset >= bytes.len() {
        return Vec::new();
    }
    let payload = &bytes[offset..];
    let mut paths = Vec::new();
    if f_wide {
        let mut units = Vec::new();
        for chunk in payload.chunks_exact(2) {
            let u = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u == 0 {
                if units.is_empty() {
                    break;
                }
                let s = String::from_utf16_lossy(&units);
                if !s.is_empty() {
                    paths.push(PathBuf::from(s));
                }
                units.clear();
            } else {
                units.push(u);
            }
        }
    } else {
        for part in payload.split(|&b| b == 0) {
            if part.is_empty() {
                break;
            }
            let s = String::from_utf8_lossy(part);
            if !s.is_empty() {
                paths.push(PathBuf::from(s.into_owned()));
            }
        }
    }
    paths
}

/// Encodes an HTML fragment into the Windows `CF_HTML` clipboard/DnD wire format.
pub fn encode_cf_html(fragment: &str) -> Vec<u8> {
    const PREFIX: &str = "<html><body><!--StartFragment-->";
    const SUFFIX: &str = "<!--EndFragment--></body></html>";
    // Fixed-width 10-digit offsets make the header length constant (97 bytes).
    let header_len = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n".len();
    let start_html = header_len;
    let start_fragment = start_html + PREFIX.len();
    let end_fragment = start_fragment + fragment.len();
    let end_html = end_fragment + SUFFIX.len();
    format!(
        "Version:0.9\r\nStartHTML:{start_html:010}\r\nEndHTML:{end_html:010}\r\nStartFragment:{start_fragment:010}\r\nEndFragment:{end_fragment:010}\r\n{PREFIX}{fragment}{SUFFIX}"
    )
    .into_bytes()
}

/// Prepared Win32 OLE drag payload formats derived from [`OutgoingDragPayload`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsDragData {
    pub hdrop: Option<Vec<u8>>,
    pub unicode_text: Option<Vec<u16>>,
    pub url_utf16: Option<Vec<u16>>,
    pub html_format: Option<Vec<u8>>,
    pub allowed_effects: u32,
}

impl WindowsDragData {
    pub fn is_empty(&self) -> bool {
        self.hdrop.is_none()
            && self.unicode_text.is_none()
            && self.url_utf16.is_none()
            && self.html_format.is_none()
    }
}

fn to_utf16_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Converts an [`OutgoingDragPayload`] into Win32 OLE data buffers.
pub fn outgoing_payload_to_windows_data(payload: &OutgoingDragPayload) -> WindowsDragData {
    let mut hdrop = None;
    let mut unicode_text = None;
    let mut url_utf16 = None;
    let mut html_format = None;

    for (mime, bytes) in &payload.mime_data {
        let lower = mime.to_ascii_lowercase();
        match lower.as_str() {
            "text/uri-list" => match parse_incoming_payload("text/uri-list", bytes) {
                Some(ExternalDndPayload::Files(paths)) if !paths.is_empty() => {
                    hdrop = Some(encode_hdrop_files(&paths));
                }
                Some(ExternalDndPayload::Links(links)) => {
                    if let Some(first) = links.first() {
                        url_utf16.get_or_insert_with(|| to_utf16_nul(&first.url));
                        unicode_text.get_or_insert_with(|| to_utf16_nul(&first.url));
                    }
                }
                _ => {}
            },
            "text/x-moz-url" => {
                if let Some(ExternalDndPayload::Links(links)) = parse_incoming_payload("text/x-moz-url", bytes)
                    && let Some(first) = links.first()
                {
                    url_utf16 = Some(to_utf16_nul(&first.url));
                    unicode_text.get_or_insert_with(|| to_utf16_nul(&first.url));
                }
            }
            "text/html" => {
                if let Ok(html) = std::str::from_utf8(bytes)
                    && !html.is_empty()
                {
                    html_format = Some(encode_cf_html(html));
                }
            }
            "text/plain" | "text/plain;charset=utf-8" | "utf8_string" => {
                if let Ok(text) = std::str::from_utf8(bytes)
                    && !text.is_empty()
                {
                    unicode_text = Some(to_utf16_nul(text));
                }
            }
            _ => {}
        }
    }

    WindowsDragData {
        hdrop,
        unicode_text,
        url_utf16,
        html_format,
        allowed_effects: drag_actions_to_dropeffect(payload.actions),
    }
}

/// Starts an outgoing Windows OLE drag session (`DoDragDrop`) on a background STA thread
/// and posts [`OutgoingDragStatus::Finished`] back to the event loop when it ends.
#[cfg(target_os = "windows")]
pub fn start_windows_drag(
    window_id: winit::window::WindowId,
    payload: &OutgoingDragPayload,
    proxy: &winit::event_loop::EventLoopProxy<crate::renderer::NativeEvent>,
) -> bool {
    let data = outgoing_payload_to_windows_data(payload);
    if data.is_empty() {
        let _ = proxy.send_event(crate::renderer::NativeEvent::OutgoingDragStatus(
            crate::dnd::OutgoingDragStatus::Finished {
                window_id,
                dropped: false,
            },
        ));
        return false;
    }

    // Invoke OLE drag via `OleInitialize` / `SHCreateDataObject` or custom `IDataObject` on the UI thread.
    // Note: `DoDragDrop` is modal and runs its own OLE message pump on Windows.
    let dropped = unsafe { run_ole_drag(&data) };
    let _ = proxy.send_event(crate::renderer::NativeEvent::OutgoingDragStatus(
        crate::dnd::OutgoingDragStatus::Finished { window_id, dropped },
    ));
    true
}

#[cfg(target_os = "windows")]
unsafe fn run_ole_drag(data: &WindowsDragData) -> bool {
    use core::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
        E_NOINTERFACE, E_NOTIMPL, GlobalFree, HGLOBAL, S_FALSE, S_OK,
    };
    use windows_sys::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
    };
    use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows_sys::Win32::System::Ole::{
        CF_HDROP, CF_UNICODETEXT, DoDragDrop, OleInitialize, OleUninitialize,
    };
    use windows_sys::core::{GUID, HRESULT};

    const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
    const IID_IDROPSOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_C000_000000000046);
    const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_C000_000000000046);
    const MK_LBUTTON: u32 = 0x0001;

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    fn register_format(name: &str) -> u16 {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { RegisterClipboardFormatW(wide.as_ptr()) as u16 }
    }

    fn alloc_hglobal(bytes: &[u8]) -> HGLOBAL {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h.is_null() {
                return std::ptr::null_mut();
            }
            let ptr = GlobalLock(h);
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
                GlobalUnlock(h);
            }
            h
        }
    }

    // Minimal COM IDropSource vtable
    #[repr(C)]
    struct DropSourceVtbl {
        query_interface: unsafe extern "system" fn(*mut DropSourceObj, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut DropSourceObj) -> u32,
        release: unsafe extern "system" fn(*mut DropSourceObj) -> u32,
        query_continue_drag: unsafe extern "system" fn(*mut DropSourceObj, i32, u32) -> HRESULT,
        give_feedback: unsafe extern "system" fn(*mut DropSourceObj, u32) -> HRESULT,
    }

    #[repr(C)]
    struct DropSourceObj {
        vtbl: *const DropSourceVtbl,
        ref_count: AtomicU32,
    }

    unsafe extern "system" fn ds_qi(this: *mut DropSourceObj, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        let iid = &*riid;
        if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IDROPSOURCE) {
            *ppv = this.cast();
            ds_add_ref(this);
            S_OK
        } else {
            *ppv = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
    unsafe extern "system" fn ds_add_ref(this: *mut DropSourceObj) -> u32 {
        (*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }
    unsafe extern "system" fn ds_release(this: *mut DropSourceObj) -> u32 {
        let prev = (*this).ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this));
        }
        prev - 1
    }
    unsafe extern "system" fn ds_query_continue(_this: *mut DropSourceObj, escape_pressed: i32, key_state: u32) -> HRESULT {
        if escape_pressed != 0 {
            DRAGDROP_S_CANCEL
        } else if (key_state & MK_LBUTTON) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    unsafe extern "system" fn ds_give_feedback(_this: *mut DropSourceObj, _effect: u32) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }

    static DROP_SOURCE_VTBL: DropSourceVtbl = DropSourceVtbl {
        query_interface: ds_qi,
        add_ref: ds_add_ref,
        release: ds_release,
        query_continue_drag: ds_query_continue,
        give_feedback: ds_give_feedback,
    };

    // Minimal COM IDataObject vtable serving our prepared (cfFormat, bytes) list
    #[repr(C)]
    struct DataObjectVtbl {
        query_interface: unsafe extern "system" fn(*mut DataObjectObj, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut DataObjectObj) -> u32,
        release: unsafe extern "system" fn(*mut DataObjectObj) -> u32,
        get_data: unsafe extern "system" fn(*mut DataObjectObj, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
        get_data_here: unsafe extern "system" fn(*mut DataObjectObj, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
        query_get_data: unsafe extern "system" fn(*mut DataObjectObj, *const FORMATETC) -> HRESULT,
        get_canonical_format_etc: unsafe extern "system" fn(*mut DataObjectObj, *const FORMATETC, *mut FORMATETC) -> HRESULT,
        set_data: unsafe extern "system" fn(*mut DataObjectObj, *const FORMATETC, *const STGMEDIUM, i32) -> HRESULT,
        enum_format_etc: unsafe extern "system" fn(*mut DataObjectObj, u32, *mut *mut c_void) -> HRESULT,
        d_advise: unsafe extern "system" fn(*mut DataObjectObj, *const FORMATETC, u32, *mut c_void, *mut u32) -> HRESULT,
        d_unadvise: unsafe extern "system" fn(*mut DataObjectObj, u32) -> HRESULT,
        enum_d_advise: unsafe extern "system" fn(*mut DataObjectObj, *mut *mut c_void) -> HRESULT,
    }

    #[repr(C)]
    struct DataObjectObj {
        vtbl: *const DataObjectVtbl,
        ref_count: AtomicU32,
        entries: Vec<(u16, Vec<u8>)>,
    }

    unsafe extern "system" fn do_qi(this: *mut DataObjectObj, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        let iid = &*riid;
        if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IDATAOBJECT) {
            *ppv = this.cast();
            do_add_ref(this);
            S_OK
        } else {
            *ppv = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
    unsafe extern "system" fn do_add_ref(this: *mut DataObjectObj) -> u32 {
        (*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1
    }
    unsafe extern "system" fn do_release(this: *mut DataObjectObj) -> u32 {
        let prev = (*this).ref_count.fetch_sub(1, Ordering::Release);
        if prev == 1 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(this));
        }
        prev - 1
    }
    unsafe extern "system" fn do_get_data(
        this: *mut DataObjectObj,
        fmt: *const FORMATETC,
        med: *mut STGMEDIUM,
    ) -> HRESULT {
        let f = &*fmt;
        if (f.tymed & TYMED_HGLOBAL as u32) == 0 || f.dwAspect != DVASPECT_CONTENT {
            return DV_E_FORMATETC;
        }
        let Some((_, bytes)) = (*this).entries.iter().find(|(cf, _)| *cf == f.cfFormat) else {
            return DV_E_FORMATETC;
        };
        let hglobal = alloc_hglobal(bytes);
        if hglobal.is_null() {
            return DV_E_FORMATETC;
        }
        (*med).tymed = TYMED_HGLOBAL as u32;
        (*med).u.hGlobal = hglobal;
        (*med).pUnkForRelease = std::ptr::null_mut();
        S_OK
    }
    unsafe extern "system" fn do_query_get_data(this: *mut DataObjectObj, fmt: *const FORMATETC) -> HRESULT {
        let f = &*fmt;
        if (f.tymed & TYMED_HGLOBAL as u32) != 0
            && f.dwAspect == DVASPECT_CONTENT
            && (*this).entries.iter().any(|(cf, _)| *cf == f.cfFormat)
        {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }
    unsafe extern "system" fn do_not_impl_2(_: *mut DataObjectObj, _: *const FORMATETC, _: *mut STGMEDIUM) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn do_canonical(_: *mut DataObjectObj, _: *const FORMATETC, out: *mut FORMATETC) -> HRESULT {
        if !out.is_null() {
            (*out).ptd = std::ptr::null_mut();
        }
        E_NOTIMPL
    }
    unsafe extern "system" fn do_set_data(_: *mut DataObjectObj, _: *const FORMATETC, _: *const STGMEDIUM, _: i32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn do_enum_fmt(_: *mut DataObjectObj, _: u32, out: *mut *mut c_void) -> HRESULT {
        if !out.is_null() {
            *out = std::ptr::null_mut();
        }
        E_NOTIMPL
    }
    unsafe extern "system" fn do_advise(_: *mut DataObjectObj, _: *const FORMATETC, _: u32, _: *mut c_void, _: *mut u32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn do_unadvise(_: *mut DataObjectObj, _: u32) -> HRESULT {
        E_NOTIMPL
    }
    unsafe extern "system" fn do_enum_advise(_: *mut DataObjectObj, out: *mut *mut c_void) -> HRESULT {
        if !out.is_null() {
            *out = std::ptr::null_mut();
        }
        S_FALSE
    }

    static DATA_OBJECT_VTBL: DataObjectVtbl = DataObjectVtbl {
        query_interface: do_qi,
        add_ref: do_add_ref,
        release: do_release,
        get_data: do_get_data,
        get_data_here: do_not_impl_2,
        query_get_data: do_query_get_data,
        get_canonical_format_etc: do_canonical,
        set_data: do_set_data,
        enum_format_etc: do_enum_fmt,
        d_advise: do_advise,
        d_unadvise: do_unadvise,
        enum_d_advise: do_enum_advise,
    };

    let hr = OleInitialize(std::ptr::null());
    let initialized = hr >= 0;

    let mut entries: Vec<(u16, Vec<u8>)> = Vec::new();
    if let Some(hdrop) = &data.hdrop {
        entries.push((CF_HDROP, hdrop.clone()));
    }
    if let Some(text) = &data.unicode_text {
        let bytes: Vec<u8> = text.iter().flat_map(|u| u.to_le_bytes()).collect();
        entries.push((CF_UNICODETEXT, bytes));
    }
    if let Some(url) = &data.url_utf16 {
        let cf_url = register_format("UniformResourceLocatorW");
        if cf_url != 0 {
            let bytes: Vec<u8> = url.iter().flat_map(|u| u.to_le_bytes()).collect();
            entries.push((cf_url, bytes));
        }
    }
    if let Some(html) = &data.html_format {
        let cf_html = register_format("HTML Format");
        if cf_html != 0 {
            entries.push((cf_html, html.clone()));
        }
    }

    let data_obj = Box::into_raw(Box::new(DataObjectObj {
        vtbl: &DATA_OBJECT_VTBL,
        ref_count: AtomicU32::new(1),
        entries,
    }));
    let drop_source = Box::into_raw(Box::new(DropSourceObj {
        vtbl: &DROP_SOURCE_VTBL,
        ref_count: AtomicU32::new(1),
    }));

    let mut effect: u32 = DROPEFFECT_NONE;
    let drag_hr = DoDragDrop(
        data_obj.cast(),
        drop_source.cast(),
        data.allowed_effects,
        &mut effect,
    );
    let _ = GlobalFree;
    do_release(data_obj);
    ds_release(drop_source);

    if initialized {
        OleUninitialize();
    }
    drag_hr == DRAGDROP_S_DROP && effect != DROPEFFECT_NONE
}

/// Registers a Win32 OLE `IDropTarget` on `window` so files (`CF_HDROP`), URLs (`UniformResourceLocatorW`),
/// and plain text (`CF_UNICODETEXT`) dragged from other Windows apps arrive as [`WindowsDndEvent`].
#[cfg(target_os = "windows")]
pub fn register_windows_drop_target(
    window: &winit::window::Window,
    proxy: winit::event_loop::EventLoopProxy<crate::renderer::NativeEvent>,
) {
    use core::ffi::c_void;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU32, Ordering};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::{
        E_NOINTERFACE, HWND, POINT, POINTL, S_OK,
    };
    use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
    use windows_sys::Win32::System::Com::{
        DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
    };
    use windows_sys::Win32::System::DataExchange::RegisterClipboardFormatW;
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows_sys::Win32::System::Ole::{
        CF_HDROP, CF_UNICODETEXT, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
    };
    use windows_sys::core::{GUID, HRESULT};

    const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_C000_000000000046);
    const IID_IDROPTARGET: GUID = GUID::from_u128(0x00000122_0000_0000_C000_000000000046);

    fn guid_eq(a: &GUID, b: &GUID) -> bool {
        a.data1 == b.data1 && a.data2 == b.data2 && a.data3 == b.data3 && a.data4 == b.data4
    }

    #[repr(C)]
    struct IDataObjectVtbl {
        query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_data: unsafe extern "system" fn(*mut c_void, *const FORMATETC, *mut STGMEDIUM) -> HRESULT,
    }

    unsafe fn read_hglobal_format(data_obj: *mut c_void, cf_format: u16) -> Option<Vec<u8>> {
        if data_obj.is_null() || cf_format == 0 {
            return None;
        }
        let format = FORMATETC {
            cfFormat: cf_format,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT,
            lindex: -1,
            tymed: TYMED_HGLOBAL as u32,
        };
        let mut medium: STGMEDIUM = unsafe { std::mem::zeroed() };
        let vtbl = unsafe { *(data_obj as *const *const IDataObjectVtbl) };
        let hr = unsafe { ((*vtbl).get_data)(data_obj, &format, &mut medium) };
        if hr < 0 || medium.tymed != TYMED_HGLOBAL as u32 {
            return None;
        }
        let hglobal = unsafe { medium.u.hGlobal };
        let result = if !hglobal.is_null() {
            let size = unsafe { GlobalSize(hglobal) };
            let ptr = unsafe { GlobalLock(hglobal) };
            if !ptr.is_null() && size > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), size) }.to_vec();
                unsafe { GlobalUnlock(hglobal) };
                Some(bytes)
            } else {
                None
            }
        } else {
            None
        };
        unsafe { ReleaseStgMedium(&mut medium) };
        result
    }

    fn utf16_bytes_to_string(bytes: &[u8]) -> String {
        let mut units = Vec::with_capacity(bytes.len() / 2);
        for chunk in bytes.chunks_exact(2) {
            let u = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        String::from_utf16_lossy(&units)
    }

    fn extract_payload(data_obj: *mut c_void, cf_url_w: u16, cf_url_a: u16) -> Option<ExternalDndPayload> {
        if data_obj.is_null() {
            return None;
        }
        if let Some(hdrop_bytes) = unsafe { read_hglobal_format(data_obj, CF_HDROP) } {
            let paths = decode_hdrop_files(&hdrop_bytes);
            if !paths.is_empty() {
                return Some(ExternalDndPayload::Files(paths));
            }
        }
        if let Some(url_w_bytes) = unsafe { read_hglobal_format(data_obj, cf_url_w) } {
            let s = utf16_bytes_to_string(&url_w_bytes);
            if let Some(payload) = decode_windows_drop_text_or_url(&s, true) {
                return Some(payload);
            }
        }
        if let Some(url_a_bytes) = unsafe { read_hglobal_format(data_obj, cf_url_a) } {
            let nul_pos = url_a_bytes.iter().position(|&b| b == 0).unwrap_or(url_a_bytes.len());
            let s = String::from_utf8_lossy(&url_a_bytes[..nul_pos]);
            if let Some(payload) = decode_windows_drop_text_or_url(&s, true) {
                return Some(payload);
            }
        }
        if let Some(text_bytes) = unsafe { read_hglobal_format(data_obj, CF_UNICODETEXT) } {
            let s = utf16_bytes_to_string(&text_bytes);
            if let Some(payload) = decode_windows_drop_text_or_url(&s, false) {
                return Some(payload);
            }
        }
        None
    }

    #[repr(C)]
    struct DropTargetVtbl {
        query_interface: unsafe extern "system" fn(*mut DropTargetObj, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut DropTargetObj) -> u32,
        release: unsafe extern "system" fn(*mut DropTargetObj) -> u32,
        drag_enter: unsafe extern "system" fn(*mut DropTargetObj, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
        drag_over: unsafe extern "system" fn(*mut DropTargetObj, u32, POINTL, *mut u32) -> HRESULT,
        drag_leave: unsafe extern "system" fn(*mut DropTargetObj) -> HRESULT,
        drop: unsafe extern "system" fn(*mut DropTargetObj, *mut c_void, u32, POINTL, *mut u32) -> HRESULT,
    }

    #[repr(C)]
    struct DropTargetObj {
        vtbl: *const DropTargetVtbl,
        ref_count: AtomicU32,
        hwnd: HWND,
        window_id: winit::window::WindowId,
        proxy: winit::event_loop::EventLoopProxy<crate::renderer::NativeEvent>,
        cf_url_w: u16,
        cf_url_a: u16,
        cached_payload: RefCell<Option<ExternalDndPayload>>,
    }

    unsafe fn screen_to_client_coords(hwnd: HWND, pt: POINTL) -> (f64, f64) {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe { ScreenToClient(hwnd, &mut p) };
        (f64::from(p.x), f64::from(p.y))
    }

    fn choose_drop_effect(allowed: u32, has_payload: bool) -> u32 {
        if !has_payload {
            return DROPEFFECT_NONE;
        }
        if allowed & DROPEFFECT_COPY != 0 {
            DROPEFFECT_COPY
        } else if allowed & DROPEFFECT_LINK != 0 {
            DROPEFFECT_LINK
        } else if allowed & DROPEFFECT_MOVE != 0 {
            DROPEFFECT_MOVE
        } else {
            DROPEFFECT_NONE
        }
    }

    unsafe extern "system" fn dt_qi(
        this: *mut DropTargetObj,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT {
        if riid.is_null() || out.is_null() {
            return E_NOINTERFACE;
        }
        let iid = unsafe { &*riid };
        if guid_eq(iid, &IID_IUNKNOWN) || guid_eq(iid, &IID_IDROPTARGET) {
            unsafe {
                (*this).ref_count.fetch_add(1, Ordering::Relaxed);
                *out = this.cast();
            }
            S_OK
        } else {
            unsafe { *out = std::ptr::null_mut() };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn dt_add_ref(this: *mut DropTargetObj) -> u32 {
        unsafe { (*this).ref_count.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    unsafe extern "system" fn dt_release(this: *mut DropTargetObj) -> u32 {
        let prev = unsafe { (*this).ref_count.fetch_sub(1, Ordering::AcqRel) };
        if prev == 1 {
            unsafe { drop(Box::from_raw(this)) };
            0
        } else {
            prev - 1
        }
    }

    unsafe extern "system" fn dt_drag_enter(
        this: *mut DropTargetObj,
        data_obj: *mut c_void,
        _key_state: u32,
        pt: POINTL,
        pdw_effect: *mut u32,
    ) -> HRESULT {
        let obj = unsafe { &*this };
        let payload = extract_payload(data_obj, obj.cf_url_w, obj.cf_url_a);
        let has_payload = payload.is_some();
        *obj.cached_payload.borrow_mut() = payload.clone();
        if !pdw_effect.is_null() {
            unsafe { *pdw_effect = choose_drop_effect(*pdw_effect, has_payload) };
        }
        if let Some(payload) = payload {
            let (phys_x, phys_y) = unsafe { screen_to_client_coords(obj.hwnd, pt) };
            let _ = obj.proxy.send_event(crate::renderer::NativeEvent::WindowsDnd(
                WindowsDndEvent {
                    window_id: obj.window_id,
                    phase: ExternalDndPhase::Enter,
                    phys_x,
                    phys_y,
                    payload,
                },
            ));
        }
        S_OK
    }

    unsafe extern "system" fn dt_drag_over(
        this: *mut DropTargetObj,
        _key_state: u32,
        pt: POINTL,
        pdw_effect: *mut u32,
    ) -> HRESULT {
        let obj = unsafe { &*this };
        let payload = obj.cached_payload.borrow().clone();
        let has_payload = payload.is_some();
        if !pdw_effect.is_null() {
            unsafe { *pdw_effect = choose_drop_effect(*pdw_effect, has_payload) };
        }
        if let Some(payload) = payload {
            let (phys_x, phys_y) = unsafe { screen_to_client_coords(obj.hwnd, pt) };
            let _ = obj.proxy.send_event(crate::renderer::NativeEvent::WindowsDnd(
                WindowsDndEvent {
                    window_id: obj.window_id,
                    phase: ExternalDndPhase::Move,
                    phys_x,
                    phys_y,
                    payload,
                },
            ));
        }
        S_OK
    }

    unsafe extern "system" fn dt_drag_leave(this: *mut DropTargetObj) -> HRESULT {
        let obj = unsafe { &*this };
        let had = obj.cached_payload.borrow_mut().take().is_some();
        if had {
            let _ = obj.proxy.send_event(crate::renderer::NativeEvent::WindowsDnd(
                WindowsDndEvent {
                    window_id: obj.window_id,
                    phase: ExternalDndPhase::Leave,
                    phys_x: 0.0,
                    phys_y: 0.0,
                    payload: ExternalDndPayload::Pending(ExternalDndOfferKind::default()),
                },
            ));
        }
        S_OK
    }

    unsafe extern "system" fn dt_drop(
        this: *mut DropTargetObj,
        data_obj: *mut c_void,
        _key_state: u32,
        pt: POINTL,
        pdw_effect: *mut u32,
    ) -> HRESULT {
        let obj = unsafe { &*this };
        let cached = obj.cached_payload.borrow_mut().take();
        let payload = extract_payload(data_obj, obj.cf_url_w, obj.cf_url_a).or(cached);
        let has_payload = payload.is_some();
        if !pdw_effect.is_null() {
            unsafe { *pdw_effect = choose_drop_effect(*pdw_effect, has_payload) };
        }
        if let Some(payload) = payload {
            let (phys_x, phys_y) = unsafe { screen_to_client_coords(obj.hwnd, pt) };
            let _ = obj.proxy.send_event(crate::renderer::NativeEvent::WindowsDnd(
                WindowsDndEvent {
                    window_id: obj.window_id,
                    phase: ExternalDndPhase::Drop,
                    phys_x,
                    phys_y,
                    payload,
                },
            ));
        }
        S_OK
    }

    static DROP_TARGET_VTBL: DropTargetVtbl = DropTargetVtbl {
        query_interface: dt_qi,
        add_ref: dt_add_ref,
        release: dt_release,
        drag_enter: dt_drag_enter,
        drag_over: dt_drag_over,
        drag_leave: dt_drag_leave,
        drop: dt_drop,
    };

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(win32) = handle.as_raw() else {
        return;
    };
    let hwnd = win32.hwnd.get() as HWND;
    let url_w_name: Vec<u16> = "UniformResourceLocatorW\0".encode_utf16().collect();
    let url_a_name: Vec<u16> = "UniformResourceLocator\0".encode_utf16().collect();
    let cf_url_w = unsafe { RegisterClipboardFormatW(url_w_name.as_ptr()) as u16 };
    let cf_url_a = unsafe { RegisterClipboardFormatW(url_a_name.as_ptr()) as u16 };

    unsafe {
        let _ = OleInitialize(std::ptr::null());
        let _ = RevokeDragDrop(hwnd);
        let target = Box::into_raw(Box::new(DropTargetObj {
            vtbl: &DROP_TARGET_VTBL,
            ref_count: AtomicU32::new(1),
            hwnd,
            window_id: window.id(),
            proxy,
            cf_url_w,
            cf_url_a,
            cached_payload: RefCell::new(None),
        }));
        let _ = RegisterDragDrop(hwnd, target.cast());
        // RegisterDragDrop calls AddRef on success; release our initial ref so RevokeDragDrop frees it cleanly.
        dt_release(target);
    }
}

/// Unregisters the custom Win32 OLE `IDropTarget` before a window closes.
#[cfg(target_os = "windows")]
pub fn unregister_windows_drop_target(window: &winit::window::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::System::Ole::RevokeDragDrop;

    let Ok(handle) = window.window_handle() else {
        return;
    };
    if let RawWindowHandle::Win32(win32) = handle.as_raw() {
        unsafe {
            let _ = RevokeDragDrop(win32.hwnd.get() as HWND);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hdrop_round_trips_multiple_paths() {
        let paths = vec![
            PathBuf::from(r"C:\Users\Alice\report.pdf"),
            PathBuf::from(r"D:\Media\photo 1.png"),
        ];
        let encoded = encode_hdrop_files(&paths);
        assert_eq!(decode_hdrop_files(&encoded), paths);
    }

    #[test]
    fn cf_html_offsets_point_to_fragment() {
        let frag = "<a href=\"https://example.com\">Example</a>";
        let bytes = encode_cf_html(frag);
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.starts_with("Version:0.9\r\nStartHTML:"));
        let start_frag: usize = text
            .lines()
            .find_map(|l| l.strip_prefix("StartFragment:"))
            .unwrap()
            .parse()
            .unwrap();
        let end_frag: usize = text
            .lines()
            .find_map(|l| l.strip_prefix("EndFragment:"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(&text[start_frag..end_frag], frag);
    }

    #[test]
    fn outgoing_payload_builds_windows_drag_data() {
        let payload = OutgoingDragPayload {
            mime_data: vec![
                ("text/uri-list".to_string(), b"file:///C:/tmp/a.txt\r\n".to_vec()),
                ("text/html".to_string(), b"<b>hi</b>".to_vec()),
                ("text/plain".to_string(), b"hi".to_vec()),
            ],
            actions: OutgoingDragActions::CopyMoveLink,
        };
        let win = outgoing_payload_to_windows_data(&payload);
        assert!(!win.is_empty());
        assert!(win.hdrop.is_some());
        assert!(win.html_format.is_some());
        assert!(win.unicode_text.is_some());
        assert_eq!(
            win.allowed_effects,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK
        );
    }

    #[test]
    fn incoming_windows_text_and_url_decoding() {
        assert_eq!(
            decode_windows_drop_text_or_url("https://example.com/path", true),
            Some(ExternalDndPayload::Links(vec![ExternalDndLink {
                url: "https://example.com/path".to_string(),
                title: None,
            }]))
        );
        assert_eq!(
            decode_windows_drop_text_or_url("https://example.com/auto", false),
            Some(ExternalDndPayload::Links(vec![ExternalDndLink {
                url: "https://example.com/auto".to_string(),
                title: None,
            }]))
        );
        assert_eq!(
            decode_windows_drop_text_or_url("hello from notepad", false),
            Some(ExternalDndPayload::Text("hello from notepad".to_string()))
        );
        assert_eq!(decode_windows_drop_text_or_url("   ", false), None);
    }
}
