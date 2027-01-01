/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Process-wide browser runtime shared by every top-level Freya browser window (Normal, Blank, and Private).
//!
//! Owns the single [`StubBackend`], Hub IPC reader, Compositor backing stores, background service adapters
//! (Extensions, Agents, Downloads, Dictation), secondary OS window hosts (Settings, Page Info, Task Manager,
//! Compositor Layers, Picture-in-Picture), and the registry of open browser windows so closing the first window
//! while other browser windows remain open keeps the process and all services alive.

use crate::agents::{AgentAdapter, AgentUiEvent, crop_frame_to_png, encode_screenshot_jpeg};
use crate::browser::browser_window_config;
use crate::dictation::DictationController;
use crate::downloads::{DownloadAdapter, DownloadUiEvent};
use crate::extensions::{ExtensionAdapter, ExtensionUiEvent};
use crate::frames::{self, RawFrame};
use crate::hub::{self, startup};
use crate::hub_adapter::{HubTabAdapter, PageCapture};
use crate::sync_adapter::{SyncAdapter, SyncUiEvent};
use crate::ui::devtools::{CompositorLayersWindowHost, TaskManagerWindowHost};
use crate::ui::page::surface_store::{
    PageSurfaceData, ValidationBubble, clear_global_view_mounts, os_windows_for_view,
};
use crate::ui::page_info::PageInfoWindowHost;
use crate::ui::pip::PipWindowHost;
use crate::ui::settings::SettingsWindowHost;
use crate::webchat_ask::WebChatController;
use freya::prelude::*;
use hub_protocol::ipc_types::hub_client::messages as client;
use hub_protocol::ipc_types::hub_server::messages as server;
use hub_protocol::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use zendia_browser_core::BrowserCore;
use zendia_browser_core::agent_source::AgentSource;
use zendia_browser_core::commands::Command;
use zendia_browser_core::download_source::DownloadSource;
use zendia_browser_core::events::{Event as CoreEvent, ViewRequest};
use zendia_browser_core::extension_source::ExtensionSource;
use zendia_browser_core::model::{FaviconImage, TabId, WindowId};
use zendia_browser_core::modules::ExtensionContextMenuItem;
use zendia_browser_core::page_dialog::PageDialogKind;
use zendia_browser_core::stub::StubBackend;
use zendia_browser_core::sync_source::SyncSource;
use zendia_browser_core::tab_source::TabSource;
use zendia_browser_core::windows::WindowKind;

/// Hints the OS allocator to return freed heap pages. This runs after every tab change, so it must not take memory that is
/// in use: see [`crate::idle_memory`] for that.
pub fn trim_process_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim(0)` is a thread-safe glibc call returning free top-of-heap arena pages to Linux.
    unsafe {
        let _ = libc::malloc_trim(0);
    }

    #[cfg(target_os = "windows")]
    {
        unsafe extern "C" {
            fn _heapmin() -> std::ffi::c_int;
        }
        // SAFETY: `_heapmin()` only asks the CRT to release unused heap memory.
        unsafe {
            let _ = _heapmin();
        }
    }
}

/// Latest surface metadata cached per live Hub `view_id` so newly opened windows inherit
/// background/cursor/overlay state immediately. Pixel frames themselves live in [`crate::frames`].
#[derive(Clone, Default)]
pub struct SharedSurfaceSnapshot {
    pub has_frame: bool,
    pub background: (u8, u8, u8),
    pub cursor: CursorIcon,
    pub hovered_link: Option<String>,
    pub tooltip: Option<String>,
    pub validation: Option<ValidationBubble>,
}

impl SharedSurfaceSnapshot {
    pub fn to_surface_data(&self) -> PageSurfaceData {
        PageSurfaceData {
            has_frame: self.has_frame,
            background: self.background,
            cursor: self.cursor,
            hovered_link: self.hovered_link.clone(),
            tooltip: self.tooltip.clone(),
            validation: self.validation.clone(),
        }
    }
}

/// View-local updates fanned out from the global Hub / ExtensionServer tasks to open browser OS windows.
pub enum WindowInboxMsg {
    /// Emitted once when a view paints its first frame so pending tab slides / loading spinners release.
    FirstFrameReady {
        view_id: u64,
    },
    Background {
        view_id: u64,
        rgb: (u8, u8, u8),
    },
    Cursor {
        view_id: u64,
        cursor: CursorIcon,
    },
    LinkHover {
        view_id: u64,
        url: Option<String>,
    },
    Validation {
        view_id: u64,
        bubble: Option<ValidationBubble>,
    },
    Tooltip {
        view_id: u64,
        text: Option<String>,
    },
    ClearOverlays {
        view_id: u64,
    },
    ContextMenu {
        view_id: u64,
        request: Box<WebView_ContextMenuRequest>,
        can_view_source: bool,
        can_report_website_issue: bool,
        search_engine_name: Option<String>,
        extension_items: Vec<ExtensionContextMenuItem>,
        target_json: String,
    },
    SelectDropdown {
        view_id: u64,
        content_position: Gfx_IntPoint,
        minimum_width: i32,
        items: Vec<Web_HTML_SelectItem>,
    },
    LinkToHighlight {
        tab_id: TabId,
        enabled: bool,
    },
    /// The words of the link whose context menu is open.
    ContextMenuLinkText {
        tab_id: TabId,
        url: String,
        text: String,
    },
    ExtensionPopupSize {
        view_id: u64,
        width: f32,
        height: f32,
    },
    ExtensionPopupReady {
        view_id: u64,
    },
    ExtensionPopupClose {
        view_id: u64,
    },
    ExtensionServiceDisconnected,
    /// The page finished a key event (F11 fullscreen leaves on an Escape the page did not consume).
    KeyEventFinished {
        view_id: u64,
        event: Box<Web_KeyEvent>,
    },
    /// The compositor answered a wheel event; the window that sent it correlates `input_id` for swipe navigation.
    WheelFinished {
        view_id: u64,
        input_id: u64,
        result: Web_EventResult,
    },
    /// The Hub let go of an input event the UI sent; a wheel step released unanswered was consumed by the compositor.
    InputReleased {
        view_id: u64,
        input_id: u64,
    },
    /// Automation World answered a horizontal-scrollability probe for swipe navigation.
    HorizontalScrollability {
        view_id: u64,
        probe_id: u64,
        can_scroll: bool,
    },
    /// A page asked for DOM fullscreen; sent to the window showing the view.
    FullscreenRequest {
        view_id: u64,
    },
    /// A touchpad pinch, forwarded to the focused window (the pinch channel is process-wide).
    Pinch(crate::ui::page::gestures::RawPinchGesture),
    /// A two-finger double-tap gesture (macOS smart magnify -> zoom reset).
    DoubleTap(crate::ui::page::gestures::RawDoubleTapGesture),
    /// A three-finger vertical swipe gesture (macOS swipe up/down -> scroll to top/bottom).
    VerticalSwipe(crate::ui::page::gestures::RawVerticalSwipeGesture),
    /// Stages a captured screenshot file path as an attachment in the Agent panel composer.
    AgentAttachFile {
        path: String,
    },
    /// A drop on the agent panel, read (`dnd.ask`): files to stage, text for the message, and whether it sends now.
    AgentDropReady {
        text: String,
        paths: Vec<String>,
        send: bool,
    },
    /// An incoming external drag-and-drop event from another OS application (X11 XDND / Wayland wl_data_device).
    ExternalDnd(freya_winit::dnd::ExternalDndEvent),
    /// Live status update for an outgoing OS drag session originating from this window.
    OutgoingDragStatus(freya_winit::dnd::OutgoingDragStatus),
    /// The view's page took or released the pointer lock.
    PointerLockChanged {
        view_id: u64,
        locked: bool,
    },
    /// The user started dragging a link, an image or a draggable element inside a page (engine's `view_did_start_drag`).
    PageDragStarted {
        view_id: u64,
        types: Vec<String>,
        values: Vec<String>,
    },
    /// The page finished handling a drag event without consuming it (fallback for unhandled file drops).
    DragEventFinished {
        view_id: u64,
        input_id: u64,
        event_type: Web_DragEvent_Type,
    },
    /// Updated editable-field IME state and caret rectangle reported by Hub for `view_id`.
    ImeStateChanged {
        view_id: u64,
        state: zendia_browser_core::ime::PageImeState,
    },
    /// Winit IME preedit/commit/cancel event routed to the focused web page in this OS window.
    ImeEvent(freya_winit::page_ime::PageImeEvent),
    /// Sanitized web-page accessibility tree received or updated from WebContent (`None` on reset/close).
    A11yTreeUpdated {
        view_id: u64,
        tree: Option<zendia_browser_core::accessibility::PageAccessibilityTree>,
    },
    /// DOM accessibility focus changed inside `view_id`.
    A11yFocusChanged {
        view_id: u64,
        focused_node_id: Option<i64>,
    },
    /// Assistive technology (AT-SPI / screen reader) activated or deactivated on AccessKit.
    A11yLifecycleChanged {
        active: bool,
    },
    /// Assistive technology invoked `Action::Focus` on a web-page node inside `view_id`: focus its `PageSurface`.
    A11yFocusSurface {
        view_id: u64,
    },
}

/// A clear-on-exit request waiting for the engine's answer before quitting: its request id and who to tell.
type ShutdownClearWaiter = (u64, async_channel::Sender<bool>);

struct RegisteredWindow {
    os_window_id: Option<freya::winit::window::WindowId>,
    tx: Option<async_channel::Sender<WindowInboxMsg>>,
}

/// Process-wide browser state shared across all top-level OS windows.
pub struct BrowserRuntime {
    pub core: Arc<StubBackend>,
    pub hub_adapter: Arc<HubTabAdapter>,
    pub ext_adapter: Arc<ExtensionAdapter>,
    pub agent_adapter: Arc<AgentAdapter>,
    /// Whether AI features were on when the settings last changed.
    ai_was_enabled: AtomicBool,
    pub download_adapter: Arc<DownloadAdapter>,
    pub sync_adapter: Arc<SyncAdapter>,
    pub dictation_controller: Arc<DictationController>,
    pub webchat_controller: Arc<WebChatController>,
    pub pip_host: PipWindowHost,
    pub settings_host: SettingsWindowHost,
    pub page_info_host: PageInfoWindowHost,
    pub task_manager_host: TaskManagerWindowHost,
    pub compositor_layers_host: CompositorLayersWindowHost,
    latest_surfaces: Arc<Mutex<HashMap<u64, SharedSurfaceSnapshot>>>,
    page_ime_states: Mutex<HashMap<u64, zendia_browser_core::ime::PageImeState>>,
    page_a11y_trees: Mutex<HashMap<u64, zendia_browser_core::accessibility::PageAccessibilityTree>>,
    windows: Mutex<HashMap<WindowId, RegisteredWindow>>,
    restore_once: bool,
    session_loaded: AtomicBool,
    rich_clipboard: Mutex<Option<Web_Clipboard_SystemClipboardItem>>,
    tasks_started: AtomicBool,
    initial_tabs_opened: AtomicBool,
    quitting: AtomicBool,
    shut_down: AtomicBool,
    clear_on_exit_ran: AtomicBool,
    shutdown_clear_waiter: Arc<Mutex<Option<ShutdownClearWaiter>>>,
    session_save_seq: Arc<AtomicU64>,
    bookmarks_push_seq: AtomicU64,
    dl_save_seq: Arc<AtomicU64>,
    yank_save_seq: Arc<AtomicU64>,
}

static RUNTIME: OnceLock<Arc<BrowserRuntime>> = OnceLock::new();

/// `name` with the extension its image `mime` type has, unless it already ends in an image extension: an image saved
/// from an address without one (`.../photo?w=454`) is then seen as a picture by the agent panel and the agent.
fn with_image_extension(name: &str, mime: &str) -> String {
    let mime = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if !mime.starts_with("image/") {
        return name.to_string();
    }
    let lower = name.to_ascii_lowercase();
    let known = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".bmp", ".svg"];
    if known.iter().any(|ext| lower.ends_with(ext)) {
        return name.to_string();
    }
    format!(
        "{name}.{}",
        zendia_browser_core::webchat::extension_for_image_mime(&mime)
    )
}
static LAST_DISPLAY_ID: AtomicU64 = AtomicU64::new(0);
static LAST_DISPLAY_MILLIHERTZ: AtomicU32 = AtomicU32::new(0);

enum UiFrameTask {
    ReadRawFrame {
        view_id: u64,
        reply_tx: std::sync::mpsc::SyncSender<Option<(RawFrame, f64)>>,
    },
    RemoveViewFrames {
        view_id: u64,
    },
}

static UI_THREAD_ID: OnceLock<std::thread::ThreadId> = OnceLock::new();
static UI_FRAME_TASK_TX: OnceLock<async_channel::Sender<UiFrameTask>> = OnceLock::new();

fn ui_frame_task_channel() -> &'static (async_channel::Sender<UiFrameTask>, async_channel::Receiver<UiFrameTask>) {
    static CHAN: OnceLock<(async_channel::Sender<UiFrameTask>, async_channel::Receiver<UiFrameTask>)> = OnceLock::new();
    CHAN.get_or_init(async_channel::unbounded)
}

/// Called from `freya-winit`'s display metadata hook whenever the active window's display ID or
/// refresh rate is discovered or changes (initial map, monitor drag, display mode change).
pub fn notify_display_metadata(display_id: u64, refresh_rate_fps: f64) {
    if !refresh_rate_fps.is_finite() || refresh_rate_fps < 1.0 {
        return;
    }
    LAST_DISPLAY_ID.store(display_id, Ordering::Relaxed);
    LAST_DISPLAY_MILLIHERTZ.store((refresh_rate_fps * 1000.0).round() as u32, Ordering::Relaxed);
    if let Some(rt) = RUNTIME.get() {
        rt.sync_display_frame_rate();
    }
}

/// Drops cached GPU/CPU backing stores and presented frames for a destroyed Hub `view_id`, safe to
/// invoke from either the UI thread or a background thread.
pub fn remove_view_frames_any_thread(view_id: u64) {
    if UI_THREAD_ID.get() == Some(&std::thread::current().id()) {
        frames::remove_view_frames(view_id);
        if let Some(rt) = RUNTIME.get() {
            rt.latest_surfaces
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&view_id);
        }
        return;
    }
    if let Some(tx) = UI_FRAME_TASK_TX.get() {
        let _ = tx.try_send(UiFrameTask::RemoveViewFrames { view_id });
    }
}

/// Fetches a CPU `RawFrame` for `view_id` either directly (if called on the UI thread) or via a
/// synchronous round-trip to the UI thread (for worker threads doing WebChat image cropping).
fn read_raw_frame_any_thread(view_id: u64) -> Option<(RawFrame, f64)> {
    if let Some(frame) = frames::latest_raw_frame(view_id) {
        return Some(frame);
    }
    let tx = UI_FRAME_TASK_TX.get()?;
    let (reply_tx, reply_rx) = std::sync::mpsc::sync_channel(1);
    tx.try_send(UiFrameTask::ReadRawFrame { view_id, reply_tx }).ok()?;
    reply_rx
        .recv_timeout(std::time::Duration::from_millis(500))
        .ok()
        .flatten()
}

/// Returns the process-wide [`BrowserRuntime`], initializing the core, profile stores, and service adapters once.
pub fn runtime() -> Arc<BrowserRuntime> {
    Arc::clone(RUNTIME.get_or_init(|| Arc::new(BrowserRuntime::new())))
}

/// Starts initializing [`BrowserRuntime`] on a background thread immediately after Hub connects so profile reads and
/// async service startup overlap with OS window and GPU context creation.
pub fn prewarm() {
    let _ = std::thread::Builder::new()
        .name("zendia-runtime-prewarm".to_string())
        .spawn(|| {
            let _ = runtime();
        });
}

type SecretStoreSlot = (
    Mutex<Option<Box<dyn zendia_browser_core::download_prefs::SecretStore>>>,
    std::sync::Condvar,
);

/// Background-warmed wrapper around `open_secret_store` so synchronous OS keyring/D-Bus initialization never stalls
/// Frame 1 while still guaranteeing complete availability before the first secret read or write.
struct LazySecretStore {
    ready: Arc<SecretStoreSlot>,
}

impl LazySecretStore {
    fn spawn(fallback_path: std::path::PathBuf) -> Arc<Self> {
        let ready = Arc::new((Mutex::new(None), std::sync::Condvar::new()));
        let worker_ready = Arc::clone(&ready);
        let _ = std::thread::Builder::new()
            .name("zendia-secret-store".to_string())
            .spawn(move || {
                let opened = zendia_browser_core::secrets::open_secret_store(fallback_path);
                let (lock, cvar) = &*worker_ready;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(opened);
                cvar.notify_all();
            });
        Arc::new(Self { ready })
    }

    fn with_store<R>(&self, f: impl FnOnce(&dyn zendia_browser_core::download_prefs::SecretStore) -> R) -> R {
        let (lock, cvar) = &*self.ready;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        while guard.is_none() {
            guard = cvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        f(guard.as_deref().unwrap())
    }
}

impl zendia_browser_core::download_prefs::SecretStore for LazySecretStore {
    fn get(&self, key: &str) -> Option<String> {
        self.with_store(|s| s.get(key))
    }

    fn set(&self, key: &str, label: &str, value: &str) -> Result<(), String> {
        self.with_store(|s| s.set(key, label, value))
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.with_store(|s| s.delete(key))
    }

    fn location(&self) -> String {
        self.with_store(|s| s.location())
    }
}

/// Cleanly flushes profile state and shuts down background services after Freya's event loop exits.
pub fn shutdown_runtime() {
    if let Some(rt) = RUNTIME.get() {
        rt.shutdown();
    }
}

fn cursor_icon(cursor: &Gfx_Cursor) -> CursorIcon {
    let Gfx_Cursor::Standard(cursor) = cursor else {
        // FIXME: Show the page's own cursor images.
        return CursorIcon::Default;
    };
    match cursor {
        Gfx_StandardCursor::None | Gfx_StandardCursor::Arrow => CursorIcon::Default,
        Gfx_StandardCursor::Hidden => CursorIcon::Default,
        Gfx_StandardCursor::Crosshair => CursorIcon::Crosshair,
        Gfx_StandardCursor::IBeam => CursorIcon::Text,
        Gfx_StandardCursor::ResizeHorizontal => CursorIcon::EwResize,
        Gfx_StandardCursor::ResizeVertical => CursorIcon::NsResize,
        Gfx_StandardCursor::ResizeDiagonalTLBR => CursorIcon::NwseResize,
        Gfx_StandardCursor::ResizeDiagonalBLTR => CursorIcon::NeswResize,
        Gfx_StandardCursor::ResizeColumn => CursorIcon::ColResize,
        Gfx_StandardCursor::ResizeRow => CursorIcon::RowResize,
        Gfx_StandardCursor::Hand => CursorIcon::Pointer,
        Gfx_StandardCursor::Help => CursorIcon::Help,
        Gfx_StandardCursor::OpenHand => CursorIcon::Grab,
        Gfx_StandardCursor::Drag => CursorIcon::Grabbing,
        Gfx_StandardCursor::DragCopy => CursorIcon::Copy,
        Gfx_StandardCursor::DragLink => CursorIcon::Alias,
        Gfx_StandardCursor::Move => CursorIcon::Move,
        Gfx_StandardCursor::Wait => CursorIcon::Wait,
        Gfx_StandardCursor::Progress => CursorIcon::Progress,
        Gfx_StandardCursor::Disallowed => CursorIcon::NotAllowed,
        Gfx_StandardCursor::Eyedropper => CursorIcon::Crosshair,
        Gfx_StandardCursor::ZoomIn => CursorIcon::ZoomIn,
        Gfx_StandardCursor::ZoomOut => CursorIcon::ZoomOut,
    }
}

impl BrowserRuntime {
    fn new() -> Self {
        let stub = Arc::new(StubBackend::new_for_external_tabs());
        stub.attach_wake_lock_backend(zendia_browser_core::wake_lock::platform_wake_lock_backend());
        {
            let stub_mpris = Arc::clone(&stub);
            stub.attach_mpris_backend(zendia_browser_core::mpris::platform_media_backend(Arc::new(
                move |cmd| {
                    stub_mpris.handle_mpris_command(cmd);
                },
            )));
        }
        {
            let stub_tts = Arc::clone(&stub);
            stub.attach_tts_backend(zendia_browser_core::tts::platform_tts_backend(Arc::new(move |event| {
                stub_tts.on_tts_event(event);
            })));
        }
        let adapter = Arc::new(HubTabAdapter::new(Arc::clone(&stub), 1.0));
        stub.attach_tab_source(Arc::clone(&adapter) as Arc<dyn TabSource>);
        adapter.start_media_poller();
        // Before the extensions, which may ask for the bookmarks as soon as they run.
        let bookmark_store_path = zendia_browser_core::bookmark_store::bookmark_store_profile_path();
        let bookmark_store = bookmark_store_path.as_deref().and_then(|path| {
            zendia_browser_core::bookmark_store::load_bookmark_store_from(path).unwrap_or_else(|err| {
                eprintln!("zendia: failed to load bookmarks.json: {err}");
                None
            })
        });
        stub.apply_bookmark_store(bookmark_store_path, bookmark_store);
        let ext = ExtensionAdapter::new(Arc::clone(&stub), Arc::clone(&adapter));
        stub.attach_extension_source(Arc::clone(&ext) as Arc<dyn ExtensionSource>);
        let agent = AgentAdapter::new(Arc::clone(&stub), Arc::clone(&adapter));
        stub.attach_agent_source(Arc::clone(&agent) as Arc<dyn AgentSource>);
        let latest_surfaces = Arc::new(Mutex::new(HashMap::<u64, SharedSurfaceSnapshot>::new()));
        let dictation = DictationController::new(Arc::clone(&stub), Arc::clone(&adapter));
        let webchat_controller = {
            let adapter_for_wc = Arc::clone(&adapter);
            WebChatController::new(
                Arc::clone(&stub),
                Arc::clone(&adapter),
                Arc::new(move |tab_id| {
                    let view_id = adapter_for_wc.view_id_for_tab_opt(tab_id).unwrap_or(tab_id.0);
                    let (raw, raw_dpr) = read_raw_frame_any_thread(view_id)?;
                    let frame = raw.to_image_handle()?;
                    let dpr = if raw_dpr > 0.0 { raw_dpr } else { 1.0 };
                    let zoom = adapter_for_wc.view_capabilities(view_id).zoom_level;
                    Some((frame, dpr, zoom))
                }),
            )
        };
        stub.attach_clipboard_reader(Arc::new(|| freya::clipboard::Clipboard::get().ok()));
        if let Some(path) = zendia_browser_core::yank_webchat_actions::yank_ring_profile_path()
            && let Some(ring) = zendia_browser_core::yank_webchat_actions::load_yank_ring_from(&path)
        {
            stub.set_yank_ring(ring);
        }
        let onboarding_profile = zendia_browser_core::onboarding::onboarding_profile_path()
            .and_then(|path| zendia_browser_core::onboarding::load_profile_record_from(&path));
        stub.apply_onboarding_profile(onboarding_profile);
        adapter.sync_startup_search_engine();
        let shell_profile = zendia_browser_core::shell_layout::shell_layout_profile_path()
            .and_then(|path| zendia_browser_core::shell_layout::load_shell_layout_from(&path));
        stub.apply_shell_layout_profile(shell_profile);
        if let Some(path) = zendia_browser_core::shortcuts::shortcuts_profile_path() {
            stub.apply_shortcut_overrides(zendia_browser_core::shortcuts::load_shortcut_overrides_from(&path));
        }
        let user_json_meta =
            zendia_browser_core::settings::load_user_keymap_json().map(|(_, raw)| stub.set_user_keymap_json(Some(raw)));
        // NB: The saved settings come first; the vim profile below carries a few of them too, and agrees.
        let settings_path = zendia_browser_core::settings::browser_settings_profile_path();
        let saved_settings = settings_path
            .as_deref()
            .and_then(zendia_browser_core::settings::load_browser_settings);
        // NB: A damaged file is left for the user to inspect until they change a setting.
        let had_saved_settings = saved_settings.is_some();
        let may_save_settings = had_saved_settings || settings_path.as_deref().is_some_and(|path| !path.exists());
        if let Some(settings) = saved_settings {
            stub.apply_browser_settings(settings);
        }
        let vim_cfg = zendia_browser_core::settings::vim_config_profile_path()
            .and_then(|path| zendia_browser_core::settings::load_vim_config_from(&path));
        stub.apply_vim_config_profile(vim_cfg);
        let downloads_record = zendia_browser_core::downloads_store::downloads_store_profile_path().and_then(|path| {
            match zendia_browser_core::downloads_store::load_downloads_store_from(&path) {
                Ok(rec) => rec,
                Err(err) => {
                    eprintln!("zendia: failed to load downloads.json: {err}");
                    None
                }
            }
        });
        stub.apply_downloads_store_profile(downloads_record);
        let site_store_path = zendia_browser_core::site_store::site_store_profile_path();
        let site_store = site_store_path
            .as_deref()
            .map(|path| {
                zendia_browser_core::site_store::load_site_store_from(path).unwrap_or_else(|err| {
                    eprintln!("zendia: failed to load site-settings.json: {err}");
                    Default::default()
                })
            })
            .unwrap_or_default();
        stub.apply_site_store(site_store_path, site_store);
        let push_path = zendia_browser_core::profiles::active_profile_file("push.json");
        let protocol_handlers_path = zendia_browser_core::profiles::active_profile_file("protocol-handlers.json");
        let protocol_handlers = protocol_handlers_path
            .as_deref()
            .map(zendia_browser_core::protocol_handlers::ProtocolHandlers::load)
            .unwrap_or_default();
        stub.apply_protocol_handlers(protocol_handlers_path, protocol_handlers);
        if let Some(path) = zendia_browser_core::results_learner::learner_profile_path() {
            stub.apply_results_learner(zendia_browser_core::results_learner::load_learner(&path));
        }
        let download_prefs_path = zendia_browser_core::download_prefs::download_prefs_profile_path();
        match download_prefs_path
            .as_deref()
            .map(zendia_browser_core::download_prefs::load_download_prefs)
        {
            Some(Ok(prefs)) => stub.apply_download_prefs(download_prefs_path.clone(), prefs),
            Some(Err(err)) => {
                // Keep the damaged file for the user to inspect: run on defaults without saving over it.
                eprintln!("zendia: failed to load download-prefs.json: {err}");
                stub.apply_download_prefs(None, Default::default());
            }
            None => stub.apply_download_prefs(None, Default::default()),
        }
        let secrets_path = download_prefs_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|dir| dir.join("secrets.json"))
            .unwrap_or_else(|| startup().data_directory.join("secrets.json"));
        let secrets: Arc<dyn zendia_browser_core::download_prefs::SecretStore> = LazySecretStore::spawn(secrets_path);
        stub.set_secret_store(Arc::clone(&secrets));
        let logins_path = zendia_browser_core::passwords::logins_profile_path();
        let autofill_path = zendia_browser_core::autofill::profile_file(zendia_browser_core::autofill::AUTOFILL_FILE);
        let form_history_path =
            zendia_browser_core::autofill::profile_file(zendia_browser_core::autofill::FORM_HISTORY_FILE);
        let history_path = zendia_browser_core::history_store::history_profile_path();
        let has_pending_clear = stub.has_pending_clear_on_startup();
        // Only load history/autofill synchronously when an interrupted Clear-on-Exit must purge them before session
        // restore; on normal launches defer logins (OS keyring D-Bus), history, autofill, and sync IDs off Frame 1.
        if has_pending_clear {
            stub.attach_autofill(autofill_path.clone(), form_history_path.clone());
        }
        stub.feed_engine_site_settings(
            startup().settings.content_blocker_disabled_sites.clone(),
            startup().settings.autoplay_site_filters.clone(),
        );
        stub.feed_engine_permission_defaults(startup().settings.permission_defaults);
        stub.feed_engine_website_scheme(startup().settings.website_scheme);
        adapter.load_persisted_engine_permissions(&startup().config_directory);
        stub.apply_new_profile_start();
        // NB: Before any page opens, so that none starts with the old scheme. Nothing listens for changed settings yet.
        // On a brand-new profile with no `settings.json` yet and the default `System` website scheme, keep the
        // one-time flag in memory without forcing a startup disk write.
        let had_non_system_website_scheme =
            stub.model().theme.websites != zendia_browser_core::model::ThemeScheme::System;
        let should_persist_website_scheme = had_saved_settings || had_non_system_website_scheme;
        if may_save_settings
            && stub.follow_theme_on_websites_once()
            && should_persist_website_scheme
            && let Some(path) = &settings_path
            && let Err(error) = zendia_browser_core::settings::save_browser_settings(path, &stub.model().settings)
        {
            eprintln!("zendia: failed to save settings.json: {error}");
        }
        {
            let interaction_adapter = Arc::clone(&adapter);
            crate::ui::page::set_page_interaction_hook(move |view_id| {
                interaction_adapter.on_view_user_interaction(view_id);
            });
        }
        let downloads = DownloadAdapter::new(Arc::clone(&stub));
        downloads.enable_hub_offers();
        stub.attach_download_source(Arc::clone(&downloads) as Arc<dyn DownloadSource>);
        if let Some(rss_path) = download_prefs_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(zendia_browser_core::downloads::rss::rss_path)
        {
            match zendia_browser_core::downloads::rss::load_rss(&rss_path) {
                Ok(rss) => stub.apply_rss(Some(rss_path), rss),
                Err(err) => eprintln!("zendia: failed to load rss.json: {err}"),
            }
        }
        if let Some(queues_path) = download_prefs_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(zendia_browser_core::downloads::queues::queues_path)
        {
            match zendia_browser_core::downloads::queues::load_queues(&queues_path) {
                Ok(queues) => stub.apply_queues(Some(queues_path), queues),
                Err(err) => eprintln!("zendia: failed to load queues.json: {err}"),
            }
        }
        let torrents = crate::torrents::TorrentAdapter::new(Arc::clone(&stub));
        downloads.set_torrents(Arc::clone(&torrents));
        downloads.seed_initial_hub_downloads(&startup().initial_downloads);
        if let Some(meta) = user_json_meta
            && let Some(err) = meta.error
        {
            let _ = stub.invoke(Command::ToastShow {
                message: format!("Invalid zendia.json keymap config: {err}"),
                action_label: None,
                action_command: None,
                timeout_ms: Some(5000),
            });
        }
        if has_pending_clear {
            stub.attach_history(history_path.clone());
        }
        stub.feed_engine_privacy_snapshot(startup().settings.privacy_snapshot.clone());
        // Retry any Clear-on-Exit that did not finish before the previous process exited (before session restore).
        if has_pending_clear {
            stub.run_pending_clear_on_startup();
        }
        stub.sync_startup_privacy_settings_to_engine();
        let sync_ids_path = zendia_browser_core::sync::sync_ids_profile_path()
            .or_else(|| Some(startup().data_directory.join(zendia_browser_core::sync::SYNC_IDS_FILE)));
        let sync_dir =
            zendia_browser_core::sync::sync_state_dir().unwrap_or_else(|| startup().data_directory.join("sync"));
        let sync_adapter = SyncAdapter::new(
            Arc::clone(&stub),
            Arc::clone(&adapter),
            Arc::clone(&ext),
            Arc::clone(&secrets),
            sync_dir,
            startup().data_directory.join("Extensions"),
        );
        {
            let sync_for_wc = Arc::clone(&sync_adapter);
            adapter.set_webchannel_sink(Arc::new(
                move |tab_id, origin, channel_id, command, message_id, data_json, is_private| {
                    sync_for_wc
                        .on_webchannel_message(tab_id, origin, channel_id, command, message_id, data_json, is_private);
                },
            ));
        }
        stub.attach_sync_source(Arc::clone(&sync_adapter) as Arc<dyn SyncSource>);

        {
            let ext_for_wake = Arc::clone(&ext);
            adapter.set_before_view_created_hook(Arc::new(move || {
                ext_for_wake.wake_runtime_if_deferred();
            }));
        }

        let restore_once = std::env::var("ZENDIA_RESTORE_SESSION_ONCE")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "yes"));
        let has_initial_web_urls = startup()
            .initial_urls
            .iter()
            .any(|u| u.as_str() != "about:welcome" && crate::settings::new_tab_url(u.as_str()) != "about:newtab");
        let will_restore_session = restore_once
            || (stub.model().settings.continue_where_left_off
                && zendia_browser_core::session_store::session_profile_path().is_some_and(|p| p.exists()));
        let opens_initial_web_view = will_restore_session
            || has_initial_web_urls
            || !startup().initial_downloads.is_empty()
            || startup().settings.new_tab_page_url != "about:newtab"
            || !startup().load_extensions.is_empty();
        let defer_ext_runtime = !opens_initial_web_view;
        ext.set_defer_runtime_on_init(defer_ext_runtime);

        // Start ExtensionServer asynchronously so it overlaps with window/GPU startup; if no extensions are installed
        // on disk or passed on the CLI, or if startup opens on viewless `about:newtab` with runtime deferred, unblock
        // initial tab setup immediately (0 ms wait).
        let has_startup_exts = ExtensionAdapter::has_startup_extensions();
        if !has_startup_exts || defer_ext_runtime {
            ext.signal_startup_network_ready();
        }
        let shield_enabled = stub.model().shield_enabled;
        if has_startup_exts || shield_enabled {
            let ext_boot = Arc::clone(&ext);
            let _ = std::thread::Builder::new()
                .name("zendia-ext-boot".to_string())
                .spawn(move || {
                    if let Err(err) = ext_boot.ensure_started() {
                        ext_boot.signal_startup_network_ready();
                        eprintln!("zendia: ExtensionServer failed to start: {err}");
                    }
                });
        }

        // Pre-warm AgentServer asynchronously off the Frame 1 path for those who use agents, so that opening the Agent
        // panel is instant without flashing "Starting AgentServer…". For everybody else it stays unspawned until they
        // open that panel.
        let ai_enabled = stub.model().settings.ai_enabled;
        if ai_enabled && crate::agents::was_used() {
            let agent_boot = Arc::clone(&agent);
            let _ = std::thread::Builder::new()
                .name("zendia-agent-boot".to_string())
                .spawn(move || {
                    if let Err(err) = agent_boot.ensure_started() {
                        eprintln!("zendia: AgentServer failed to start: {err}");
                    }
                });
        }

        // Defer non-critical platform probes, OS keyring / large profile stores, and conditional background helper
        // services off the Frame 1 critical path so cold gnome-keyring D-Bus or large JSON files never stall the
        // Wayland/Win32 event loop during window creation.
        {
            let deferred_stub = Arc::clone(&stub);
            let deferred_adapter = Arc::clone(&adapter);
            let deferred_downloads = Arc::clone(&downloads);
            let deferred_torrents = Arc::clone(&torrents);
            let deferred_sync = Arc::clone(&sync_adapter);
            let deferred_secrets = Arc::clone(&secrets);
            let _ = std::thread::Builder::new()
                .name("zendia-deferred-init".to_string())
                .spawn(move || {
                    if !has_pending_clear {
                        deferred_stub.attach_history(history_path);
                        deferred_stub.attach_autofill(autofill_path, form_history_path);
                    }
                    deferred_stub.attach_sync_ids(sync_ids_path);
                    deferred_stub.attach_logins(logins_path, deferred_secrets);
                    crate::hub_adapter::push::start_push_service(push_path);
                    deferred_adapter.start_notification_backend();
                    deferred_adapter.start_geolocation_backend();
                    deferred_adapter.start_spell_check_backend();
                    deferred_adapter.start_translation_backend();
                    deferred_adapter.start_default_browser_backend();
                    deferred_adapter.start_import_discovery();
                    deferred_stub.refresh_profile_manager_state();
                    crate::updater::start_updater(Arc::clone(&deferred_stub));
                    crate::widevine::start_widevine(Arc::clone(&deferred_stub));
                    crate::passwords::fetch_breaches(Arc::clone(&deferred_stub));
                    crate::aria2::apply(&deferred_stub);

                    if !deferred_stub.active_engine_downloads().is_empty() {
                        if let Err(err) = deferred_downloads.start() {
                            eprintln!("zendia: DownloadServer failed to start: {err}");
                        } else {
                            deferred_downloads.enable_hub_offers();
                            deferred_stub.on_download_server_started();
                        }
                    }

                    let needs_torrents = {
                        let model = deferred_stub.model();
                        !model.rss.feeds.is_empty()
                            || model
                                .downloads
                                .iter()
                                .any(|d| d.kind == zendia_browser_core::model::DownloadKind::Torrent)
                    };
                    if needs_torrents && let Err(err) = deferred_torrents.ensure_started() {
                        eprintln!("zendia: TorrentServer failed to start: {err}");
                    }

                    if deferred_sync.has_saved_account()
                        && let Err(err) = deferred_sync.ensure_started()
                    {
                        eprintln!("zendia: SyncServer failed to start: {err}");
                    }

                    deferred_stub.refresh_archive_password_count();
                    trim_process_memory();
                });
        }

        Self {
            core: stub,
            hub_adapter: adapter,
            ext_adapter: ext,
            agent_adapter: agent,
            ai_was_enabled: AtomicBool::new(ai_enabled),
            download_adapter: downloads,
            sync_adapter,
            dictation_controller: dictation,
            webchat_controller,
            pip_host: PipWindowHost::new(),
            settings_host: SettingsWindowHost::new(),
            page_info_host: PageInfoWindowHost::default(),
            task_manager_host: TaskManagerWindowHost::default(),
            compositor_layers_host: CompositorLayersWindowHost::default(),
            latest_surfaces,
            page_ime_states: Mutex::new(HashMap::new()),
            page_a11y_trees: Mutex::new(HashMap::new()),
            windows: Mutex::new(HashMap::new()),
            restore_once,
            session_loaded: AtomicBool::new(false),
            rich_clipboard: Mutex::new(None),
            tasks_started: AtomicBool::new(false),
            initial_tabs_opened: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            shut_down: AtomicBool::new(false),
            clear_on_exit_ran: AtomicBool::new(false),
            shutdown_clear_waiter: Arc::new(Mutex::new(None)),
            session_save_seq: Arc::new(AtomicU64::new(0)),
            bookmarks_push_seq: AtomicU64::new(0),
            dl_save_seq: Arc::new(AtomicU64::new(0)),
            yank_save_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Applies the current display metadata and Settings' 60 FPS limit to both Freya and Hub views.
    pub fn sync_display_frame_rate(&self) {
        let limit = self.core.model().settings.limit_frame_rate_60;
        self.apply_frame_rate_limit(limit);
    }

    /// Updates Freya's frame cap and Hub's display metadata reactively (no polling timer).
    pub fn apply_frame_rate_limit(&self, limit: bool) {
        freya_winit::set_frame_rate_cap(limit.then_some(60.0));
        let (display_id, display_fps) = {
            let millihertz = LAST_DISPLAY_MILLIHERTZ.load(Ordering::Relaxed);
            if millihertz > 0 {
                let id = LAST_DISPLAY_ID.load(Ordering::Relaxed);
                ((id != 0).then_some(id), millihertz as f64 / 1000.0)
            } else if let Some((id, fps)) = freya_winit::display_metadata() {
                ((id != 0).then_some(id), fps)
            } else {
                (None, freya_winit::display_refresh_rate().unwrap_or(60.0))
            }
        };
        let target_fps = if limit { display_fps.min(60.0) } else { display_fps };
        self.hub_adapter.set_display_metadata(display_id, target_fps);
    }

    /// Registers a mounted browser OS window and returns a snapshot of all currently painted surfaces.
    pub fn register_window(
        &self,
        window_id: WindowId,
        os_window_id: freya::winit::window::WindowId,
        tx: async_channel::Sender<WindowInboxMsg>,
    ) -> HashMap<u64, PageSurfaceData> {
        {
            let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            let entry = windows.entry(window_id).or_insert_with(|| RegisteredWindow {
                os_window_id: Some(os_window_id),
                tx: None,
            });
            entry.os_window_id = Some(os_window_id);
            entry.tx = Some(tx);
        }
        self.latest_surfaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(&view_id, snap)| (view_id, snap.to_surface_data()))
            .collect()
    }

    /// Unregisters a browser OS window when its component tree drops.
    pub fn unregister_window(&self, window_id: WindowId) {
        self.windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&window_id);
        // Reconcile if an OS window vanished outside `TabAction::WindowClose` (e.g. WM destroy or forced close)
        // so it can never linger as a ghost window in `BrowserCore` or `session.json`.
        if !self.quitting.load(Ordering::SeqCst) && !self.shut_down.load(Ordering::SeqCst) {
            let model = self.core.model();
            if model.window(window_id).is_some() {
                let is_last = model.windows.len() <= 1;
                drop(model);
                if is_last {
                    let _ = self.core.complete_app_quit();
                } else {
                    let _ = self.core.complete_window_close(window_id);
                }
            }
        }
    }

    /// Opens the initial tabs or restores the multi-window startup session once the first stage knows its size.
    pub fn open_initial_tabs_once(self: &Arc<Self>) {
        if self.initial_tabs_opened.swap(true, Ordering::SeqCst) {
            return;
        }
        // Always open initial tabs / restore the session off the UI thread so Frame 1 paints without blocking on
        // synchronous `CreateView` IPC, while still waiting for startup `webRequest`/`webNavigation` extensions
        // (e.g. uBlock Origin) to register blocking listeners when present.
        let rt = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zendia-initial-tabs".to_string())
            .spawn(move || {
                // Before the wait: it replaces the spaces and tabs, and the user can already add some.
                let restored = rt.restore_last_session();
                if !rt.ext_adapter.is_startup_network_ready() {
                    rt.ext_adapter
                        .wait_for_startup_network_ready(std::time::Duration::from_millis(1500));
                }
                rt.finish_open_initial_tabs(restored);
            });
    }

    /// Puts the saved session into the model. No page loads yet.
    fn restore_last_session(&self) -> Option<zendia_browser_core::session_store::RestoredSession> {
        // Read the saved session off the UI thread (protected by `session_loaded` so an early quit never overwrites
        // `session.json` before restore finishes).
        let should_restore_session = self.restore_once || self.core.model().settings.continue_where_left_off;
        let saved_session = zendia_browser_core::session_store::session_profile_path()
            .and_then(|path| zendia_browser_core::session_store::load(&path));
        // NB: Before the restore, which notes that the session is back; `session.restore` would bring it a second time.
        self.core
            .set_last_session(zendia_browser_core::session::rotate_session_on_startup());
        let restored = if should_restore_session {
            saved_session.map(|file| {
                // NB: A restart after an update carries on where it was; opening the browser starts on the empty tab.
                if self.restore_once {
                    self.core.restore_session_file(&file)
                } else {
                    self.core.restore_session_at_startup(&file)
                }
            })
        } else {
            if let Some(file) = saved_session {
                self.core.restore_lasting_tabs_at_startup(&file);
            }
            None
        };
        self.session_loaded.store(true, Ordering::Release);
        self.core.note_spaces_are_here();
        restored
    }

    fn finish_open_initial_tabs(&self, restored: Option<zendia_browser_core::session_store::RestoredSession>) {
        let had_restored = restored.is_some();
        self.hub_adapter.open_initial_tabs(restored);
        // What is there at every start is not a tab to start on.
        if !had_restored
            && !self
                .core
                .model()
                .tabs
                .iter()
                .any(|t| t.kind == zendia_browser_core::model::TabKind::Normal && t.folder_id.is_none())
        {
            let _ = self.hub_adapter.open_url_tab(None, None, true);
        }
        // Reclaim transient JSON/session-file parsing buffers immediately after startup restore.
        trim_process_memory();
    }

    /// Launches a real OS Freya window for `window` if one is not already registered/launching.
    fn launch_os_window(self: &Arc<Self>, window: &zendia_browser_core::model::Window) {
        let window_id = window.id;
        {
            let mut windows = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            if windows.contains_key(&window_id) {
                return;
            }
            windows.insert(
                window_id,
                RegisteredWindow {
                    os_window_id: None,
                    tx: None,
                },
            );
        }
        let config = match window.popup {
            Some(popup) => crate::browser::popup_window_config(window_id, popup.placement),
            None => browser_window_config(window_id, window.kind),
        };
        let rt = Arc::clone(self);
        spawn_global(async move {
            let launched_id = Platform::get().launch_window(config).await;
            let still_open = rt.core.model().window(window_id).is_some();
            if !still_open {
                rt.windows.lock().unwrap_or_else(|e| e.into_inner()).remove(&window_id);
                Platform::get().close_window(launched_id);
                return;
            }
            let mut windows = rt.windows.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = windows.get_mut(&window_id) {
                entry.os_window_id = Some(launched_id);
            }
        });
    }

    /// Closes the OS window associated with `window_id` if still open.
    fn close_os_window(&self, window_id: WindowId) {
        let os_wid = self
            .windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&window_id)
            .and_then(|entry| entry.os_window_id);
        if let Some(os_wid) = os_wid {
            Platform::get().close_window(os_wid);
        }
    }

    /// Runs `f` on the OS window of the popup window that shows `view_id`, if that view is a popup window's page.
    fn with_popup_window_of_view(&self, view_id: u64, f: impl FnOnce(&mut freya::winit::window::Window) + 'static) {
        let tab_id = self.hub_adapter.tab_id_for_view(view_id);
        let window_id = {
            let model = self.core.model();
            model
                .window_for_tab(tab_id)
                .filter(|id| model.window(*id).is_some_and(|w| w.kind.is_popup()))
        };
        let Some(window_id) = window_id else {
            return;
        };
        let os_wid = self
            .windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&window_id)
            .and_then(|entry| entry.os_window_id);
        if let Some(os_wid) = os_wid {
            Platform::get().with_window(os_wid, f);
        }
    }

    fn os_window(&self, window_id: WindowId) -> Option<freya::winit::window::WindowId> {
        self.windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&window_id)
            .and_then(|entry| entry.os_window_id)
    }

    /// Takes the addresses out of `urls` that ask for this browser's window (`stub::show_address`), and brings the
    /// window that was used last forward if there is one. Returns whether it did.
    fn take_show_addresses(&self, urls: &mut Vec<hub_protocol::URL_URL>) -> bool {
        let mut asked = None;
        urls.retain(|url| match zendia_browser_core::stub::parse_show(url.as_str()) {
            Some(token) => {
                asked = Some(token);
                false
            }
            None => true,
        });
        let window = self.core.model().focused_window().and_then(|id| self.os_window(id));
        match (asked, window) {
            (Some(token), Some(window)) => {
                Platform::get().activate_window(window, token);
                true
            }
            _ => false,
        }
    }

    /// Starts AgentServer on a thread of its own, if it isn't running yet and AI features are enabled.
    fn start_agent_server(&self) {
        if !self.core.model().settings.ai_enabled || self.agent_adapter.is_started() {
            return;
        }
        let agent = Arc::clone(&self.agent_adapter);
        let _ = std::thread::Builder::new()
            .name("zendia-agent-warm".to_string())
            .spawn(move || {
                if let Err(err) = agent.ensure_started() {
                    eprintln!("zendia: AgentServer failed to start: {err}");
                }
            });
    }

    /// Focuses the OS window associated with `window_id`.
    fn focus_os_window(&self, window_id: WindowId) {
        if let Some(os_wid) = self.os_window(window_id) {
            Platform::get().with_window(os_wid, |window| {
                window.set_minimized(false);
                window.focus_window();
            });
        }
    }

    fn all_window_senders(&self) -> Vec<async_channel::Sender<WindowInboxMsg>> {
        self.windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter_map(|entry| entry.tx.clone())
            .collect()
    }

    fn sender_for_window(&self, window_id: WindowId) -> Option<async_channel::Sender<WindowInboxMsg>> {
        self.windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&window_id)
            .and_then(|entry| entry.tx.clone())
    }

    fn sender_for_os_window(
        &self,
        os_window_id: freya::winit::window::WindowId,
    ) -> Option<async_channel::Sender<WindowInboxMsg>> {
        let matched = self
            .windows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .find(|entry| entry.os_window_id == Some(os_window_id))
            .and_then(|entry| entry.tx.clone());
        matched.or_else(|| {
            let focused = self.core.model().focused_window().unwrap_or(WindowId(1));
            self.sender_for_window(focused)
                .or_else(|| self.all_window_senders().into_iter().next())
        })
    }

    fn sender_for_view(&self, view_id: u64) -> Option<async_channel::Sender<WindowInboxMsg>> {
        let tab_id = self.hub_adapter.tab_id_for_view(view_id);
        let model = self.core.model();
        let target_wid = model
            .window_for_tab(tab_id)
            .or_else(|| model.focused_window())
            .unwrap_or(WindowId(1));
        drop(model);
        self.sender_for_window(target_wid)
            .or_else(|| self.all_window_senders().into_iter().next())
    }

    fn broadcast_msg(&self, make_msg: impl Fn() -> WindowInboxMsg) {
        for tx in self.all_window_senders() {
            let _ = tx.try_send(make_msg());
        }
    }

    fn schedule_session_save(self: &Arc<Self>) {
        if !self.session_loaded.load(Ordering::Acquire) {
            return;
        }
        let mine = self.session_save_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let seq = Arc::clone(&self.session_save_seq);
        let core = Arc::clone(&self.core);
        let rt = Arc::clone(self);
        spawn_global(async move {
            timer(std::time::Duration::from_millis(700)).await;
            if seq.load(Ordering::Relaxed) != mine || !rt.session_loaded.load(Ordering::Acquire) {
                return;
            }
            if let Some(path) = zendia_browser_core::session_store::session_profile_path()
                && let Err(error) = zendia_browser_core::session_store::save(&path, &core.session_file())
            {
                eprintln!("zendia: failed to save session.json: {error}");
            }
            if let Some((session_path, _)) = zendia_browser_core::session::session_profile_paths() {
                let snap = zendia_browser_core::session::snapshot_from_model(&core.model());
                let _ = zendia_browser_core::session::save_session_to(&session_path, &snap);
            }
            // Return transient session JSON serialization buffers to the OS (especially with large tab/folder trees).
            trim_process_memory();
        });
    }

    /// Tells extensions of changed bookmarks, once for a run of changes (an import, a sync).
    fn schedule_bookmarks_push(self: &Arc<Self>) {
        let mine = self.bookmarks_push_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let runtime = Arc::clone(self);
        spawn_global(async move {
            timer(std::time::Duration::from_millis(250)).await;
            if runtime.bookmarks_push_seq.load(Ordering::Relaxed) == mine {
                runtime.ext_adapter.push_bookmarks();
            }
        });
    }

    fn save_session_now(&self) {
        if !self.session_loaded.load(Ordering::Acquire) {
            return;
        }
        if let Some(path) = zendia_browser_core::session_store::session_profile_path() {
            let _ = zendia_browser_core::session_store::save(&path, &self.core.session_file());
        }
        if let Some((session_path, _)) = zendia_browser_core::session::session_profile_paths() {
            let snap = zendia_browser_core::session::snapshot_from_model(&self.core.model());
            let _ = zendia_browser_core::session::save_session_to(&session_path, &snap);
        }
    }

    fn schedule_downloads_save(self: &Arc<Self>, ms: u64) {
        let mine = self.dl_save_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let seq = Arc::clone(&self.dl_save_seq);
        let core = Arc::clone(&self.core);
        spawn_global(async move {
            timer(std::time::Duration::from_millis(ms)).await;
            if seq.load(Ordering::Relaxed) == mine
                && let Some(path) = zendia_browser_core::downloads_store::downloads_store_profile_path()
            {
                let _ = zendia_browser_core::downloads_store::save_downloads_store_to(
                    &path,
                    &core.downloads_store_record(),
                );
            }
        });
    }

    fn save_downloads_now(&self) {
        if let Some(path) = zendia_browser_core::downloads_store::downloads_store_profile_path() {
            let _ = zendia_browser_core::downloads_store::save_downloads_store_to(
                &path,
                &self.core.downloads_store_record(),
            );
        }
    }

    fn save_vim_cfg(&self) {
        if let Some(path) = zendia_browser_core::settings::vim_config_profile_path() {
            let _ = zendia_browser_core::settings::save_vim_config_to(&path, &self.core.vim_config_record());
        }
    }

    /// Starts all process-wide async tasks once via [`spawn_global`] so they survive closing any individual OS window.
    pub fn ensure_global_tasks_started(self: &Arc<Self>) {
        if self.tasks_started.swap(true, Ordering::SeqCst) {
            return;
        }

        // Subscribe synchronously BEFORE spawning so early events (like startup multi-window restore) are never missed.
        let core_sub = self.core.subscribe();

        // Task 1: Global CoreEvent loop (multi-window lifecycle, persistence, quit, secondary OS windows).
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                while let Ok(event) = core_sub.recv().await {
                    rt.handle_global_core_event(&event);
                }
            });
        }

        // A setup that replaces Zendia's files closes it first. It has asked the user already.
        {
            let core = Arc::clone(&self.core);
            crate::setup_handoff::listen_for_quit(move || {
                let _ = core.complete_app_quit();
            });
        }

        // Touchpad pinch (winit / Wayland pointer gestures) goes to the focused browser window.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::ui::page::gestures::pinch_gesture_receiver();
                while let Ok(pinch) = rx.recv().await {
                    let focused = rt.core.model().focused_window().unwrap_or(WindowId(1));
                    if let Some(tx) = rt.sender_for_window(focused) {
                        let _ = tx.try_send(WindowInboxMsg::Pinch(pinch));
                    }
                }
            });
        }

        // Two-finger double-tap (macOS smart magnify) goes to the focused browser window.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::ui::page::gestures::double_tap_gesture_receiver();
                while let Ok(tap) = rx.recv().await {
                    let focused = rt.core.model().focused_window().unwrap_or(WindowId(1));
                    if let Some(tx) = rt.sender_for_window(focused) {
                        let _ = tx.try_send(WindowInboxMsg::DoubleTap(tap));
                    }
                }
            });
        }

        // Three-finger vertical swipe (macOS swipe up/down) goes to the focused browser window.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::ui::page::gestures::vertical_swipe_gesture_receiver();
                while let Ok(swipe) = rx.recv().await {
                    let focused = rt.core.model().focused_window().unwrap_or(WindowId(1));
                    if let Some(tx) = rt.sender_for_window(focused) {
                        let _ = tx.try_send(WindowInboxMsg::VerticalSwipe(swipe));
                    }
                }
            });
        }

        // Incoming OS drag-and-drop events (X11 XDND / Wayland wl_data_device) route to the matching OS window.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::ui::dnd::external_dnd_receiver();
                while let Ok(ev) = rx.recv().await {
                    if let Some(tx) = rt.sender_for_os_window(ev.window_id) {
                        let _ = tx.try_send(WindowInboxMsg::ExternalDnd(ev));
                    }
                }
            });
        }

        // Outgoing OS drag status updates route back to the originating browser window.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::ui::dnd::outgoing_drag_status_receiver();
                while let Ok(status) = rx.recv().await {
                    let os_wid = match status {
                        freya_winit::dnd::OutgoingDragStatus::TargetAccepted { window_id }
                        | freya_winit::dnd::OutgoingDragStatus::TargetRejected { window_id }
                        | freya_winit::dnd::OutgoingDragStatus::InsideSourceWindow { window_id }
                        | freya_winit::dnd::OutgoingDragStatus::Finished { window_id, .. } => window_id,
                    };
                    if let Some(tx) = rt.sender_for_os_window(os_wid) {
                        let _ = tx.try_send(WindowInboxMsg::OutgoingDragStatus(status));
                    }
                }
            });
        }

        // Winit IME preedit/commit/cancel events route to the matching OS window's focused page surface.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::page_a11y::ime_event_receiver();
                while let Ok(ev) = rx.recv().await {
                    let os_wid = match &ev {
                        freya_winit::page_ime::PageImeEvent::Enabled { window_id }
                        | freya_winit::page_ime::PageImeEvent::Preedit { window_id, .. }
                        | freya_winit::page_ime::PageImeEvent::Commit { window_id, .. }
                        | freya_winit::page_ime::PageImeEvent::Disabled { window_id } => *window_id,
                    };
                    if let Some(tx) = rt.sender_for_os_window(os_wid) {
                        let _ = tx.try_send(WindowInboxMsg::ImeEvent(ev));
                    }
                }
            });
        }

        // AccessKit screen-reader activation / deactivation notifies core and triggers web-page tree requests.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::page_a11y::a11y_lifecycle_receiver();
                while let Ok((_os_wid, active)) = rx.recv().await {
                    crate::page_a11y::set_screen_reader_active(active);
                    rt.core.set_screen_reader_active(active);
                    rt.broadcast_msg(|| WindowInboxMsg::A11yLifecycleChanged { active });
                    if active {
                        let view_ids: Vec<u64> = rt.core.model().tabs.iter().filter_map(|tab| tab.view_id).collect();
                        let hub = hub::connection();
                        for view_id in view_ids {
                            hub.post_or_log(server::ViewRequestAccessibilityTree { view_id });
                        }
                    }
                }
            });
        }

        // Assistive technology actions on spliced web-page nodes forward directly to Hub.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = crate::page_a11y::page_a11y_action_receiver();
                while let Ok(ev) = rx.recv().await {
                    if let Some(action) = crate::page_a11y::map_accesskit_action(ev.request.action) {
                        if action == zendia_browser_core::accessibility::PageAccessibilityAction::Focus
                            && let Some(tx) = rt.sender_for_os_window(ev.window_id)
                        {
                            let _ = tx.try_send(WindowInboxMsg::A11yFocusSurface { view_id: ev.view_id });
                        }
                        hub::connection().post_or_log(server::ViewPerformAccessibilityAction {
                            view_id: ev.view_id,
                            node_id: ev.engine_node_id,
                            action: libipc_rust::wire::Utf8String::from(action.as_hub_action()),
                            value: hub_protocol::WebView_AccessibilityActionValue::Empty,
                        });
                    }
                }
            });
        }

        // Task 2: Hub IPC incoming loop.
        {
            let rt = Arc::clone(self);
            let rt_frames = Arc::clone(self);
            let _ = UI_THREAD_ID.set(std::thread::current().id());
            let (task_tx, task_rx) = ui_frame_task_channel();
            let _ = UI_FRAME_TASK_TX.set(task_tx.clone());
            spawn_global(async move {
                while let Ok(task) = task_rx.recv().await {
                    match task {
                        UiFrameTask::ReadRawFrame { view_id, reply_tx } => {
                            let _ = reply_tx.send(frames::latest_raw_frame(view_id));
                        }
                        UiFrameTask::RemoveViewFrames { view_id } => {
                            frames::remove_view_frames(view_id);
                            rt_frames
                                .latest_surfaces
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .remove(&view_id);
                        }
                    }
                }
            });
            self.sync_display_frame_rate();
            spawn_global(async move {
                let incoming = startup().incoming.clone();
                while let Ok(incoming) = incoming.recv().await {
                    match incoming {
                        Incoming::Message(message) => rt.handle_hub_message(*message),
                        Incoming::Disconnected => {
                            eprintln!("zendia: The Hub went away");
                            if !rt.quitting.load(Ordering::SeqCst) && !rt.shut_down.load(Ordering::SeqCst) {
                                crate::log_crash_event(
                                    "Hub disconnected",
                                    "The Hub process closed its IPC connection unexpectedly while Zendia was running.",
                                );
                            }
                            Platform::get().exit();
                            break;
                        }
                    }
                }
            });
        }

        // Task 3: Download scheduler and clipboard watcher.
        {
            let core = Arc::clone(&self.core);
            spawn_global(async move {
                // What was on the clipboard before we watched it is not news.
                let mut last_clip: Option<String> = None;
                let mut skip_reads = 0u32;
                let mut elapsed_since_tick = 0u32;
                loop {
                    let watching = core.model().download_prefs.general.clipboard.enabled;
                    // Sleep 20 s when clipboard watching is disabled (matching the download-scheduler cadence)
                    // instead of waking the UI event loop every 2 s while idle.
                    let step_secs = if watching { 2 } else { 20 };
                    timer(std::time::Duration::from_secs(step_secs)).await;
                    elapsed_since_tick += step_secs as u32;
                    if elapsed_since_tick >= 20 {
                        elapsed_since_tick = 0;
                        core.tick_downloads(zendia_browser_core::downloads::current_unix_seconds());
                    }
                    let watching = core.model().download_prefs.general.clipboard.enabled;
                    if !watching {
                        last_clip = None;
                        continue;
                    }
                    if skip_reads > 0 {
                        skip_reads -= 1;
                        continue;
                    }
                    let started = std::time::Instant::now();
                    let text = freya::clipboard::Clipboard::get();
                    // NB: Reading waits, on this thread, for the app that owns the clipboard. One that is stuck would
                    //     keep every window waiting for most of the time.
                    if started.elapsed() >= std::time::Duration::from_secs(1) {
                        skip_reads = 30;
                    }
                    if let Ok(text) = text
                        && last_clip.as_ref() != Some(&text)
                    {
                        if last_clip.is_some() {
                            core.clipboard_changed(&text);
                        }
                        last_clip = Some(text);
                    }
                }
            });
        }

        // Task 4: DownloadServer crash/restart supervisor.
        {
            let download_adapter = Arc::clone(&self.download_adapter);
            let core = Arc::clone(&self.core);
            spawn_global(async move {
                let rx = download_adapter.receiver();
                let mut consecutive_restarts = 0u32;
                while let Ok(event) = rx.recv().await {
                    match event {
                        DownloadUiEvent::ServiceDisconnected { reason, uptime } => {
                            let is_manual = reason == "Restarting DownloadServer";
                            if is_manual || uptime >= std::time::Duration::from_secs(10) {
                                consecutive_restarts = if is_manual { 0 } else { 1 };
                            } else {
                                consecutive_restarts = consecutive_restarts.saturating_add(1);
                            }
                            if consecutive_restarts <= 5 {
                                if !is_manual {
                                    let backoff_ms =
                                        200u64.saturating_mul(1u64 << consecutive_restarts.saturating_sub(1).min(4));
                                    eprintln!(
                                        "zendia: {reason}; restarting DownloadServer in {backoff_ms}ms (attempt {consecutive_restarts})"
                                    );
                                    timer(std::time::Duration::from_millis(backoff_ms)).await;
                                }
                                let (done_tx, done_rx) = async_channel::bounded(1);
                                let adapter_bg = Arc::clone(&download_adapter);
                                let _ = std::thread::Builder::new().name("zendia-dl-restart".to_string()).spawn(
                                    move || {
                                        let _ = done_tx.send_blocking(adapter_bg.start());
                                    },
                                );
                                match done_rx.recv().await {
                                    Ok(Ok(())) => {
                                        download_adapter.enable_hub_offers();
                                        download_adapter.resume_active_after_restart();
                                        core.on_download_server_started();
                                    }
                                    Ok(Err(err)) => {
                                        eprintln!("zendia: DownloadServer restart failed: {err}");
                                    }
                                    Err(_) => {}
                                }
                            } else {
                                eprintln!(
                                    "zendia: DownloadServer crashed too many times; falling back to page downloads"
                                );
                                hub::connection().post_or_log(server::ZendiaSetDownloadOffers { enabled: false });
                            }
                        }
                    }
                }
            });
        }

        // Task 4b: SyncServer crash/restart supervisor.
        {
            let sync_adapter = Arc::clone(&self.sync_adapter);
            spawn_global(async move {
                let rx = sync_adapter.receiver();
                let mut consecutive_restarts = 0u32;
                while let Ok(event) = rx.recv().await {
                    match event {
                        SyncUiEvent::ServiceDisconnected { reason, uptime } => {
                            let is_manual = reason == "Restarting SyncServer";
                            if is_manual || uptime >= std::time::Duration::from_secs(10) {
                                consecutive_restarts = if is_manual { 0 } else { 1 };
                            } else {
                                consecutive_restarts = consecutive_restarts.saturating_add(1);
                            }
                            if consecutive_restarts <= 5 {
                                if !is_manual {
                                    let backoff_ms =
                                        250u64.saturating_mul(1u64 << consecutive_restarts.saturating_sub(1).min(4));
                                    eprintln!(
                                        "zendia: {reason}; restarting SyncServer in {backoff_ms}ms (attempt {consecutive_restarts})"
                                    );
                                    timer(std::time::Duration::from_millis(backoff_ms)).await;
                                }
                                let (done_tx, done_rx) = async_channel::bounded(1);
                                let adapter_bg = Arc::clone(&sync_adapter);
                                let _ = std::thread::Builder::new()
                                    .name("zendia-sync-restart".to_string())
                                    .spawn(move || {
                                        let _ = done_tx.send_blocking(adapter_bg.start());
                                    });
                                if let Ok(Err(err)) = done_rx.recv().await {
                                    eprintln!("zendia: SyncServer restart failed: {err}");
                                }
                            } else {
                                eprintln!("zendia: SyncServer crashed too many times; staying paused");
                            }
                        }
                    }
                }
            });
        }

        // Task 5: ExtensionServer supervisor & popup forwarding.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = rt.ext_adapter.receiver();
                let mut consecutive_restarts = 0u32;
                while let Ok(event) = rx.recv().await {
                    match event {
                        ExtensionUiEvent::OpenPopup {
                            extension_id,
                            popup_url,
                        } => {
                            rt.core.open_extension_popup(extension_id, popup_url);
                        }
                        ExtensionUiEvent::PopupSize { view_id, width, height } => {
                            rt.broadcast_msg(|| WindowInboxMsg::ExtensionPopupSize { view_id, width, height });
                        }
                        ExtensionUiEvent::PopupReady { view_id } => {
                            rt.broadcast_msg(|| WindowInboxMsg::ExtensionPopupReady { view_id });
                        }
                        ExtensionUiEvent::ClosePopup { view_id } => {
                            rt.broadcast_msg(|| WindowInboxMsg::ExtensionPopupClose { view_id });
                        }
                        ExtensionUiEvent::HostCall {
                            token,
                            extension_id,
                            function,
                            args,
                        } => {
                            rt.ext_adapter.handle_host_call(token, &extension_id, &function, &args);
                        }
                        ExtensionUiEvent::ServiceDisconnected { reason } => {
                            rt.broadcast_msg(|| WindowInboxMsg::ExtensionServiceDisconnected);
                            let is_manual = reason == "Restarting ExtensionServer";
                            if is_manual {
                                consecutive_restarts = 0;
                            } else {
                                consecutive_restarts = consecutive_restarts.saturating_add(1);
                            }
                            if consecutive_restarts <= 5 {
                                if !is_manual {
                                    eprintln!(
                                        "zendia: {reason}; restarting ExtensionServer (attempt {consecutive_restarts})"
                                    );
                                }
                                let (done_tx, done_rx) = async_channel::bounded(1);
                                let adapter_bg = Arc::clone(&rt.ext_adapter);
                                let _ = std::thread::Builder::new()
                                    .name("zendia-ext-restart".to_string())
                                    .spawn(move || {
                                        let _ = done_tx.send_blocking(adapter_bg.start());
                                    });
                                if let Ok(Err(err)) = done_rx.recv().await {
                                    eprintln!("zendia: ExtensionServer restart failed: {err}");
                                }
                            } else {
                                eprintln!(
                                    "zendia: ExtensionServer crashed too many times; keeping paused until manual restart"
                                );
                            }
                        }
                    }
                }
            });
        }

        // Task 6: AgentServer supervisor & cross-window screenshot servicing.
        {
            let rt = Arc::clone(self);
            spawn_global(async move {
                let rx = rt.agent_adapter.receiver();
                let mut consecutive_restarts = 0u32;
                while let Ok(event) = rx.recv().await {
                    match event {
                        AgentUiEvent::ScreenshotRequest { tab_id, reply } => {
                            let view_id = rt.core.model().tab(tab_id).and_then(|t| t.view_id);
                            let Some(view_id) = view_id else {
                                let _ = reply.send(Err("tab is unloaded or has no active view".to_string()));
                                continue;
                            };
                            if let Some((frame, _, _)) = frames::latest_image_handle(view_id) {
                                let _ = reply.send(encode_screenshot_jpeg(&frame));
                            } else {
                                // Background tab has no mounted Freya surface frame yet: ask Hub to render it directly.
                                let hub = Arc::clone(&rt.hub_adapter);
                                std::thread::spawn(move || {
                                    hub.set_tab_keep_awake(tab_id, true);
                                    let req_id = hub.request_screenshot(view_id, false);
                                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
                                    let res = loop {
                                        if let Some(captured) = hub.take_screenshot_result(req_id) {
                                            break match captured {
                                                Some((w, h, rgba)) => {
                                                    crate::agents::encode_rgba_screenshot_jpeg(w, h, &rgba)
                                                }
                                                None => {
                                                    Err("Hub could not capture screenshot for this tab".to_string())
                                                }
                                            };
                                        }
                                        if std::time::Instant::now() >= deadline {
                                            break Err("background tab screenshot timed out".to_string());
                                        }
                                        std::thread::sleep(std::time::Duration::from_millis(30));
                                    };
                                    let _ = reply.send(res);
                                });
                            }
                        }
                        AgentUiEvent::CaptchaCaptureCrops {
                            tab_id,
                            crops,
                            view_width_css,
                            reply,
                        } => {
                            let view_id = rt.core.model().tab(tab_id).and_then(|t| t.view_id);
                            let Some(view_id) = view_id else {
                                let _ = reply.send(Err("tab is unloaded or has no active view".to_string()));
                                continue;
                            };
                            let zoom = rt.hub_adapter.view_capabilities(view_id).zoom_level;
                            let hints = rt.core.page_hints_for_tab(tab_id);
                            if let Some((frame, _, dpr)) = frames::latest_image_handle(view_id) {
                                let results = crops
                                    .iter()
                                    .map(|spec| {
                                        crate::captcha_shot::render_crop_jpeg(
                                            &frame.image,
                                            dpr,
                                            zoom,
                                            spec,
                                            hints.as_ref(),
                                        )
                                    })
                                    .collect();
                                let _ = reply.send(Ok(results));
                            } else {
                                let hub = Arc::clone(&rt.hub_adapter);
                                std::thread::spawn(move || {
                                    hub.set_tab_keep_awake(tab_id, true);
                                    let req_id = hub.request_screenshot(view_id, false);
                                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
                                    let res = loop {
                                        if let Some(captured) = hub.take_screenshot_result(req_id) {
                                            break match captured {
                                                Some((w, h, rgba)) => {
                                                    match crate::captcha_shot::image_from_rgba(w, h, &rgba) {
                                                        Ok(img) => {
                                                            let z = if zoom.is_finite() && zoom > 0.05 {
                                                                zoom
                                                            } else {
                                                                1.0
                                                            };
                                                            let dpr = view_width_css
                                                                .filter(|vw| vw.is_finite() && *vw > 1.0)
                                                                .map(|vw| f64::from(w) / (f64::from(vw) * f64::from(z)))
                                                                .unwrap_or(1.0);
                                                            Ok(crops
                                                                .iter()
                                                                .map(|spec| {
                                                                    crate::captcha_shot::render_crop_jpeg(
                                                                        &img,
                                                                        dpr,
                                                                        z,
                                                                        spec,
                                                                        hints.as_ref(),
                                                                    )
                                                                })
                                                                .collect())
                                                        }
                                                        Err(err) => Err(err),
                                                    }
                                                }
                                                None => {
                                                    Err("Hub could not capture screenshot for this tab".to_string())
                                                }
                                            };
                                        }
                                        if std::time::Instant::now() >= deadline {
                                            break Err("Challenge tab screenshot timed out".to_string());
                                        }
                                        std::thread::sleep(std::time::Duration::from_millis(30));
                                    };
                                    let _ = reply.send(res);
                                });
                            }
                        }
                        AgentUiEvent::OpenLogFile { path } => {
                            let url = if path.starts_with("file://") {
                                path
                            } else {
                                format!("file://{path}")
                            };
                            let _ = rt.core.invoke(Command::TabNew {
                                url: Some(url),
                                after: None,
                                activate: true,
                            });
                        }
                        AgentUiEvent::Toast { message } => {
                            let _ = rt.core.invoke(Command::ToastShow {
                                message,
                                action_label: None,
                                action_command: None,
                                timeout_ms: Some(4000),
                            });
                        }
                        AgentUiEvent::ServiceDisconnected { reason } => {
                            if !rt.core.model().settings.ai_enabled {
                                continue;
                            }
                            let is_manual = reason == "Restarting AgentServer";
                            if is_manual {
                                consecutive_restarts = 0;
                            } else {
                                consecutive_restarts = consecutive_restarts.saturating_add(1);
                            }
                            if consecutive_restarts <= 5 {
                                if !is_manual {
                                    eprintln!(
                                        "zendia: {reason}; restarting AgentServer (attempt {consecutive_restarts})"
                                    );
                                }
                                let (done_tx, done_rx) = async_channel::bounded(1);
                                let adapter_bg = Arc::clone(&rt.agent_adapter);
                                let _ = std::thread::Builder::new()
                                    .name("zendia-agent-restart".to_string())
                                    .spawn(move || {
                                        let _ = done_tx.send_blocking(adapter_bg.start());
                                    });
                                if let Ok(Err(err)) = done_rx.recv().await {
                                    eprintln!("zendia: AgentServer restart failed: {err}");
                                }
                            } else {
                                eprintln!(
                                    "zendia: AgentServer crashed too many times; keeping paused until manual restart"
                                );
                            }
                        }
                    }
                }
            });
        }
    }

    fn handle_global_core_event(self: &Arc<Self>, event: &CoreEvent) {
        match event {
            CoreEvent::WindowOpened { window } => {
                self.launch_os_window(window);
                self.schedule_session_save();
            }
            CoreEvent::WindowClosed { window_id } => {
                self.close_os_window(*window_id);
                let next = self.core.model().focused_window().and_then(|id| self.os_window(id));
                if let Some(next) = next {
                    Platform::get().with_window(next, |window| {
                        // A window the user put in the taskbar stays there.
                        if window.is_minimized() != Some(true) {
                            window.focus_window();
                        }
                    });
                }
                self.schedule_session_save();
                crate::idle_memory::schedule_post_close_trim();
            }
            CoreEvent::WindowsChanged { .. }
            | CoreEvent::ClosedWindowsChanged { .. }
            | CoreEvent::ImportFinished { .. } => {
                self.schedule_session_save();
            }
            CoreEvent::TabOpened { tab, .. } | CoreEvent::TabUpdated { tab } => {
                self.core.note_tabs_of_new_profile();
                self.ext_adapter.push_browser_state();
                let ephemeral_bg = tab.kind == zendia_browser_core::model::TabKind::Background
                    && !self.core.model().pinned_background_tabs.contains(&tab.id);
                if !ephemeral_bg {
                    self.schedule_session_save();
                }
            }
            CoreEvent::ZoomChanged { .. } => {
                self.ext_adapter.push_browser_state();
            }
            CoreEvent::BookmarksChanged { .. } | CoreEvent::BookmarkFoldersChanged { .. } => {
                self.schedule_bookmarks_push();
            }
            CoreEvent::TabsReordered { .. }
            | CoreEvent::PinnedTabsChanged { .. }
            | CoreEvent::TabUnloadedChanged { .. } => {
                self.ext_adapter.push_browser_state();
                self.schedule_session_save();
            }
            CoreEvent::BackgroundTabsChanged { pinned, .. } => {
                // Only pinned background tabs are persisted in `session.json`; avoid disk writes when
                // ephemeral agent/user background tabs open, update, or close.
                static LAST_PINNED_BG: std::sync::OnceLock<
                    std::sync::Mutex<std::collections::BTreeSet<zendia_browser_core::model::TabId>>,
                > = std::sync::OnceLock::new();
                let mut prev = LAST_PINNED_BG
                    .get_or_init(|| std::sync::Mutex::new(std::collections::BTreeSet::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if *prev != *pinned {
                    *prev = pinned.clone();
                    drop(prev);
                    self.schedule_session_save();
                }
            }
            CoreEvent::SpaceSwitched { .. }
            | CoreEvent::SpacesUpdated { .. }
            | CoreEvent::TabPinnedUrlsChanged { .. }
            | CoreEvent::EssentialsChanged { .. }
            | CoreEvent::FolderCreated { .. }
            | CoreEvent::FolderUpdated { .. }
            | CoreEvent::FolderDeleted { .. }
            | CoreEvent::FolderHierarchyChanged { .. } => {
                self.schedule_session_save();
            }
            CoreEvent::TabClosed { tab_id } => {
                let view_id = self.hub_adapter.closed_view_id_for_tab(*tab_id).unwrap_or(tab_id.0);
                frames::remove_view_frames(view_id);
                if view_id != tab_id.0 {
                    frames::remove_view_frames(tab_id.0);
                }
                self.latest_surfaces
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&view_id);
                self.page_ime_states
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&view_id);
                self.page_a11y_trees
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&view_id);
                clear_global_view_mounts(view_id);
                self.ext_adapter.push_browser_state();
                self.schedule_session_save();
                crate::idle_memory::schedule_post_close_trim();
            }
            CoreEvent::PrintDialogChanged { dialog: None } => {
                crate::print::clear_jobs();
            }
            CoreEvent::TabActivated { .. } => {
                let model = self.core.model();
                for prompt in &model.permission_prompts {
                    if prompt.open
                        && !prompt.shown_reported
                        && (prompt.is_dictation || prompt.tab_id == model.active_tab)
                    {
                        self.core.mark_permission_prompt_shown(prompt.view_id, prompt.answer_id);
                    }
                }
                self.ext_adapter.push_browser_state();
                self.schedule_session_save();
            }
            CoreEvent::PermissionPromptsChanged { prompts } => {
                let active_tab = self.core.model().active_tab;
                for prompt in prompts {
                    if prompt.open && !prompt.shown_reported && (prompt.is_dictation || prompt.tab_id == active_tab) {
                        self.core.mark_permission_prompt_shown(prompt.view_id, prompt.answer_id);
                    }
                }
            }
            CoreEvent::QuitRequested => {
                self.quitting.store(true, Ordering::SeqCst);
                // Picture-in-picture closes first, as in Firefox: its window goes before the browser's. (The Hub's own
                // teardown handles an open one too, see `Hub::Application::~Application`.)
                if self.core.model().pip.is_some() {
                    let _ = self.core.invoke(Command::PipClose { keep_playing: false });
                }
                // The user is done with the browser: nothing below, such as clearing data, keeps its windows open.
                let windows: Vec<_> = self
                    .windows
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .values()
                    .filter_map(|entry| entry.os_window_id)
                    .collect();
                for window in windows {
                    Platform::get().with_window(window, |window| window.set_visible(false));
                }
                let settings = self.core.model().settings;
                let wipes_session = settings.clear_history_on_close
                    && settings.clear_on_shutdown_selection.browsing_history_and_downloads;
                if !wipes_session {
                    // NB: Write the session now: a save still waiting on its timer would be lost with the process.
                    self.save_session_now();
                }
                let pending_clear_req = if !self.clear_on_exit_ran.swap(true, Ordering::SeqCst) {
                    self.core.perform_clear_on_exit()
                } else {
                    None
                };
                self.save_downloads_now();
                if let Some(req_id) = pending_clear_req {
                    let (tx, rx) = async_channel::bounded::<bool>(1);
                    *self.shutdown_clear_waiter.lock().unwrap_or_else(|e| e.into_inner()) = Some((req_id, tx.clone()));
                    spawn_global(async move {
                        timer(std::time::Duration::from_millis(1500)).await;
                        let _ = tx.try_send(false);
                    });
                    let waiter_slot = Arc::clone(&self.shutdown_clear_waiter);
                    spawn_global(async move {
                        let _ = rx.recv().await;
                        *waiter_slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                        Platform::get().exit();
                    });
                } else {
                    Platform::get().exit();
                }
            }
            CoreEvent::ClipboardCopyRequested { text } if !text.is_empty() => {
                *self.rich_clipboard.lock().unwrap_or_else(|error| error.into_inner()) = None;
                let _ = freya::clipboard::Clipboard::set(text.clone());
            }
            CoreEvent::ClipboardFilesCopyRequested { paths } => {
                *self.rich_clipboard.lock().unwrap_or_else(|error| error.into_inner()) = None;
                if !crate::clipboard_write::copy_files(paths) {
                    eprintln!("zendia: the clipboard did not take the copied files");
                }
            }
            CoreEvent::LibraryMediaScanRequested { folders } => {
                let core = Arc::clone(&self.core);
                let folders = folders.clone();
                let _ = std::thread::Builder::new()
                    .name("zendia-media-scan".into())
                    .spawn(move || {
                        use zendia_browser_core::library_media::{
                            MAX_SCAN_DEPTH, MAX_SCAN_FOLDERS, MAX_SCAN_ITEMS, scan_media_folders,
                        };
                        core.feed_library_media(scan_media_folders(
                            &folders,
                            MAX_SCAN_DEPTH,
                            MAX_SCAN_FOLDERS,
                            MAX_SCAN_ITEMS,
                        ));
                    });
            }
            CoreEvent::DownloadStarted { .. } => {
                self.schedule_downloads_save(150);
            }
            CoreEvent::DownloadUpdated { download } => {
                if !zendia_browser_core::downloads::is_active_transfer(download) {
                    self.schedule_downloads_save(150);
                } else {
                    self.schedule_downloads_save(1200);
                }
            }
            CoreEvent::DownloadRemoved { .. } | CoreEvent::DownloadsClearedFinished => {
                self.save_downloads_now();
            }
            CoreEvent::YankRingChanged => {
                let mine = self.yank_save_seq.fetch_add(1, Ordering::Relaxed) + 1;
                let seq = Arc::clone(&self.yank_save_seq);
                let core = Arc::clone(&self.core);
                spawn_global(async move {
                    timer(std::time::Duration::from_millis(2000)).await;
                    if seq.load(Ordering::Relaxed) == mine
                        && let Some(path) = zendia_browser_core::yank_webchat_actions::yank_ring_profile_path()
                    {
                        let ring = core.yank_ring_snapshot();
                        let _ = zendia_browser_core::yank_webchat_actions::save_yank_ring_to(&path, &ring);
                    }
                });
            }
            CoreEvent::VimModeChanged { .. } | CoreEvent::StatuslineSettingsChanged { .. } => {
                self.save_vim_cfg();
            }
            CoreEvent::ShortcutsChanged { overrides } => {
                if let Some(path) = zendia_browser_core::shortcuts::shortcuts_profile_path()
                    && let Err(error) = zendia_browser_core::shortcuts::save_shortcut_overrides_to(&path, overrides)
                {
                    eprintln!("zendia: failed to save shortcuts.json: {error}");
                }
            }
            CoreEvent::ShieldChanged { enabled } => {
                self.save_vim_cfg();
                if *enabled {
                    crate::ublock::allow_retry();
                    crate::ublock::ensure(&self.core, &self.ext_adapter);
                }
            }
            CoreEvent::ExtensionsChanged { .. } => {
                // The ExtensionServer's list arrived or changed: install uBlock Origin if the Shield wants it.
                crate::ublock::ensure(&self.core, &self.ext_adapter);
            }
            CoreEvent::DownloadPrefsChanged { .. } => {
                self.hub_adapter.push_download_keys_config();
                crate::aria2::apply(&self.core);
            }
            CoreEvent::BrowserSettingsChanged { settings } => {
                // NB: This comes for every setting. AgentServer starts only for the switch, whose page lists the agents.
                let was_enabled = self.ai_was_enabled.swap(settings.ai_enabled, Ordering::Relaxed);
                if !settings.ai_enabled && self.agent_adapter.is_started() {
                    self.agent_adapter.stop_if_running();
                } else if settings.ai_enabled && !was_enabled {
                    self.start_agent_server();
                }
                self.hub_adapter.push_glance_config();
                self.hub_adapter.push_pip_config();
                crate::widevine::sync_cdm_to_hub(&self.core);
                self.save_vim_cfg();
                if let Some(path) = zendia_browser_core::settings::browser_settings_profile_path()
                    && let Err(error) = zendia_browser_core::settings::save_browser_settings(&path, settings)
                {
                    eprintln!("zendia: failed to save settings.json: {error}");
                }
            }
            CoreEvent::OnboardingChanged { state } => {
                if let Some(path) = zendia_browser_core::onboarding::onboarding_profile_path() {
                    let _ = zendia_browser_core::onboarding::save_profile_record_to(&path, &state.to_profile_record());
                }
                self.save_vim_cfg();
            }
            CoreEvent::LayoutSettingsChanged { .. } | CoreEvent::PanelPrefsChanged { .. } => {
                if let Some(path) = zendia_browser_core::shell_layout::shell_layout_profile_path() {
                    let model = self.core.model();
                    let record = zendia_browser_core::shell_layout::ShellLayoutRecord {
                        layout: model.layout,
                        panel_prefs: model.side_panel_prefs,
                        user_customized_compact: self.core.user_customized_compact(),
                    };
                    let _ = zendia_browser_core::shell_layout::save_shell_layout_to(&path, &record);
                }
            }
            CoreEvent::ViewRequested { window, request } => match request {
                ViewRequest::DndAsk {
                    payload,
                    target,
                    prompt_id,
                } => match target {
                    zendia_browser_core::dnd::DropAskTarget::WebChat { site_id, all } => {
                        let target = if *all {
                            zendia_browser_core::webchat::WebChatAskTarget::All
                        } else {
                            zendia_browser_core::webchat::WebChatAskTarget::Site(site_id.clone())
                        };
                        self.webchat_controller
                            .ask_dropped(payload.clone(), target, prompt_id.clone());
                    }
                    zendia_browser_core::dnd::DropAskTarget::Agent => {
                        self.ask_agent_dropped(*window, payload.clone(), prompt_id.clone());
                    }
                },
                ViewRequest::SavePage { tab_id } => {
                    crate::save_page::save_page(Arc::clone(&self.hub_adapter), Arc::clone(&self.core), *tab_id);
                }
                ViewRequest::PrintRender { tab_id, job, settings } => {
                    crate::print::render(
                        Arc::clone(&self.hub_adapter),
                        Arc::clone(&self.core),
                        *tab_id,
                        *job,
                        settings.clone(),
                    );
                }
                ViewRequest::PrintOutput {
                    job,
                    settings,
                    title,
                    url,
                } => {
                    crate::print::output(
                        Arc::clone(&self.core),
                        *job,
                        settings.clone(),
                        title.clone(),
                        url.clone(),
                    );
                }
                ViewRequest::ReaderSaveSimplified {
                    html, suggested_name, ..
                } => {
                    crate::save_page::save_simplified_page(
                        Arc::clone(&self.core),
                        html.clone(),
                        suggested_name.clone(),
                    );
                }
                ViewRequest::SettingsOpen { group } => {
                    if *group == Some(zendia_browser_core::settings::SettingsGroupId::Privacy) {
                        let _ = self.core.invoke(Command::PrivacyRefreshEngineSettings);
                    } else if *group == Some(zendia_browser_core::settings::SettingsGroupId::Agents) {
                        self.start_agent_server();
                    }
                    self.settings_host
                        .open_os_window(Arc::clone(&self.core) as Arc<dyn BrowserCore>, *group);
                }
                ViewRequest::SettingsClose => {
                    self.settings_host.close_os_window();
                }
                ViewRequest::TaskManagerOpen => {
                    self.task_manager_host
                        .open_os_window(Arc::clone(&self.core) as Arc<dyn BrowserCore>);
                }
                ViewRequest::TaskManagerClose => {
                    self.task_manager_host.close_os_window();
                }
                ViewRequest::CompositorLayersOpen { tab_id } => {
                    self.compositor_layers_host
                        .open_os_window(Arc::clone(&self.core) as Arc<dyn BrowserCore>, *tab_id);
                }
                ViewRequest::CompositorLayersClose => {
                    self.compositor_layers_host.close_os_window();
                }
                ViewRequest::PageInfoOpen { tab_id, section } => {
                    let model = self.core.model();
                    if let Some(tab) = model.tab(*tab_id) {
                        self.page_info_host.open(
                            Arc::clone(&self.core) as Arc<dyn BrowserCore>,
                            Some(Arc::clone(&self.hub_adapter)),
                            *tab_id,
                            tab.url.clone(),
                            tab.display_title(),
                            *section,
                        );
                    }
                }
                ViewRequest::PipWindowOpen {
                    pip_view_id,
                    video_size,
                    is_document,
                    ..
                } => {
                    self.pip_host.open_window(
                        Arc::clone(&self.core) as Arc<dyn BrowserCore>,
                        *pip_view_id,
                        *video_size,
                        *is_document,
                    );
                }
                ViewRequest::PipWindowResize {
                    pip_view_id,
                    video_size,
                } => {
                    self.pip_host.resize_window(*pip_view_id, *video_size);
                }
                ViewRequest::PipWindowHide { pip_view_id } => {
                    self.pip_host.close_window(*pip_view_id, false);
                }
                ViewRequest::PipWindowClose { pip_view_id } => {
                    self.pip_host.close_window(*pip_view_id, true);
                }
                ViewRequest::FocusMainWindow => {
                    let target = self
                        .core
                        .model()
                        .focused_window()
                        .or_else(|| self.core.model().windows.first().map(|w| w.id))
                        .unwrap_or(WindowId(1));
                    self.focus_os_window(target);
                }
                ViewRequest::FocusWindow => {
                    if let Some(wid) = window.or_else(|| self.core.model().focused_window()) {
                        self.focus_os_window(wid);
                    }
                }
                ViewRequest::WindowForceClose => {
                    if let Some(wid) = *window {
                        self.close_os_window(wid);
                    }
                }
                // NB: The shortcut and the sidebar's button toggle a panel, which may be what opens it. The agent's own
                //     panel and the list of agents both show what AgentServer knows.
                ViewRequest::PanelToggle { panel_id }
                    if panel_id.as_str() == zendia_browser_core::agent::AGENT_PANEL_ID
                        || panel_id.as_str() == zendia_browser_core::agent::AGENTS_PANEL_ID =>
                {
                    self.start_agent_server();
                }
                ViewRequest::PanelOpen { panel_id, .. } => {
                    if panel_id.as_str() == zendia_browser_core::webchat::WEBCHAT_PANEL_ID {
                        self.webchat_controller.on_panel_visibility(true);
                    } else if panel_id.as_str() == zendia_browser_core::agent::AGENTS_PANEL_ID {
                        self.start_agent_server();
                    } else if panel_id.as_str() == zendia_browser_core::agent::AGENT_PANEL_ID {
                        self.start_agent_server();
                        let model = self.core.model();
                        let tab_id = window
                            .and_then(|wid| model.window(wid).and_then(|w| w.active_tab))
                            .or(model.active_tab);
                        if let Some(tab_id) = tab_id
                            && let Some(view_id) = self.hub_adapter.view_id_for_tab_opt(tab_id)
                        {
                            let feed = Arc::clone(self.agent_adapter.devtools_network());
                            std::thread::spawn(move || {
                                let _ = feed.watch_tab(tab_id, view_id, false);
                            });
                        }
                    }
                }
                ViewRequest::PanelClose { panel_id } => {
                    if panel_id.as_str() == zendia_browser_core::webchat::WEBCHAT_PANEL_ID {
                        self.webchat_controller.on_panel_visibility(false);
                    }
                }
                ViewRequest::PickerClosed { .. } => {
                    self.webchat_controller.on_picker_closed();
                }
                ViewRequest::WebChatAskRun { request } => {
                    self.webchat_controller.run_ask((**request).clone());
                }
                ViewRequest::WebChatAskPrepared { token, prompt_id, send } => {
                    self.webchat_controller
                        .run_prepared_ask(token.clone(), prompt_id.clone(), *send);
                }
                ViewRequest::WebChatPutReply { tab_id } => {
                    self.webchat_controller.put_reply(*tab_id);
                }
                ViewRequest::WebChatPickImage { tab_id, site_id, all } => {
                    self.webchat_controller.pick_image(*tab_id, site_id.clone(), *all);
                }
                ViewRequest::WebChatNewChatAll => {
                    self.webchat_controller.new_chat_all();
                }
                ViewRequest::WebChatMarkSeen { site_id } => {
                    self.webchat_controller.on_site_seen(site_id);
                }
                ViewRequest::WebChatAttach { site_id, paths, image } => {
                    if let Some(img) = image.clone() {
                        self.webchat_controller.attach_dropped_image(site_id.clone(), *img);
                    } else {
                        self.webchat_controller
                            .attach_dropped_files(site_id.clone(), paths.clone());
                    }
                }
                ViewRequest::WebChatDropData {
                    site_id,
                    text,
                    urls,
                    title,
                    local_x,
                    local_y,
                } => {
                    self.webchat_controller.drop_data(
                        site_id.clone(),
                        text.clone(),
                        urls.clone(),
                        title.clone(),
                        *local_x,
                        *local_y,
                    );
                }
                ViewRequest::WebChatAccountRemoved { container } => {
                    self.webchat_controller.remove_container_views(container);
                }
                ViewRequest::ProfileLaunchRequested { root_dir, .. } => {
                    let pressed_in = self.core.model().focused_window().and_then(|id| self.os_window(id));
                    let token = match pressed_in {
                        Some(window) => Platform::get().request_activation_token(window),
                        None => std::sync::mpsc::channel().1,
                    };
                    crate::profile_windows::go_to(root_dir.into(), token);
                }
                _ => {}
            },
            CoreEvent::ProfileCloseRequested {
                profile_id,
                zendia_dir,
                delete_files,
            } => {
                let (core, profile_id) = (Arc::clone(&self.core), profile_id.clone());
                let (zendia_dir, delete_files) = (zendia_dir.clone(), *delete_files);
                std::thread::spawn(move || {
                    if !crate::profile_windows::close(&zendia_dir) {
                        eprintln!("zendia: the browser of the profile {profile_id} could not be closed");
                    }
                    let _ = core.finish_profile_delete(&profile_id, delete_files);
                });
            }
            CoreEvent::ProfileCopyRequested { item } => {
                let (core, item) = (Arc::clone(&self.core), *item);
                std::thread::spawn(move || core.run_profile_copy(item));
            }
            CoreEvent::UpdateCheckRequested => {
                crate::updater::trigger_check(Arc::clone(&self.core));
            }
            CoreEvent::UpdateDownloadRequested => {
                crate::updater::trigger_download(Arc::clone(&self.core));
            }
            CoreEvent::UpdateRestartRequested => {
                self.save_session_now();
                self.save_downloads_now();
                crate::updater::trigger_restart(Arc::clone(&self.core));
            }
            CoreEvent::DrmStateChanged { .. } => {
                crate::widevine::sync_cdm_to_hub(&self.core);
            }
            CoreEvent::DrmCheckUpdatesRequested => {
                crate::widevine::trigger_manual_check(Arc::clone(&self.core));
            }
            CoreEvent::DrmEnableFromBarRequested { tab_id } => {
                crate::widevine::on_enable_from_bar(Arc::clone(&self.core), *tab_id);
            }
            CoreEvent::RegionCaptured { capture } => {
                self.handle_region_captured(capture.clone());
            }
            _ => {}
        }
    }

    /// A drop on the agent panel that asks about itself (`dnd.ask`): read off the UI thread (a page's or link's text, an
    /// image, a video frame), its files saved with the agent's attachments, then staged in `window`'s composer with
    /// its text, and sent when a prompt was chosen.
    fn ask_agent_dropped(
        self: &Arc<Self>,
        window: Option<zendia_browser_core::model::WindowId>,
        payload: zendia_browser_core::dnd::DragPayload,
        prompt_id: Option<String>,
    ) {
        let this = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zendia-agent-drop-ask".into())
            .spawn(move || {
                // Files and downloads are staged as they are (the core gives them no prompt).
                let local = payload.local_paths();
                let result = if !local.is_empty() && zendia_browser_core::dnd::drop_ask_kind(&payload).is_none() {
                    let staged = crate::webchat_ask::AgentDropResult {
                        text: String::new(),
                        files: Vec::new(),
                        send: false,
                    };
                    Ok((staged, local))
                } else {
                    this.webchat_controller
                        .agent_drop(&payload, prompt_id.as_deref())
                        .map(|r| (r, Vec::new()))
                };
                let (result, mut paths) = match result {
                    Ok(read) => read,
                    Err(message) => {
                        this.core.show_webchat_toast(message);
                        return;
                    }
                };
                let dir = startup().data_directory.join("agent").join("attachments");
                if !result.files.is_empty()
                    && let Err(err) = std::fs::create_dir_all(&dir)
                {
                    eprintln!("zendia: failed to create agent attachments dir: {err}");
                    return;
                }
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                for (idx, (name, mime, bytes)) in result.files.iter().enumerate() {
                    let safe: String = name
                        .chars()
                        .map(|c| {
                            if c == '/' || c == '\\' || c.is_control() {
                                '_'
                            } else {
                                c
                            }
                        })
                        .collect();
                    let safe = safe.trim_start_matches('.');
                    let safe = if safe.is_empty() { "file" } else { safe };
                    let safe = with_image_extension(safe, mime);
                    let path = dir.join(format!("drop-{ts}-{idx}-{safe}"));
                    if let Err(err) = std::fs::write(&path, bytes) {
                        eprintln!("zendia: failed to save a dropped file: {err}");
                        continue;
                    }
                    paths.push(path);
                }
                this.send_agent_drop(window, result.text, paths, result.send);
            });
    }

    /// Files dropped on a sidebar tab: the tab is shown, and once its page has loaded its upload area takes them
    /// (`page_upload_files`). A page with nowhere to upload opens them in the tab, as a drop on a tab did before.
    pub fn upload_files_to_tab(self: &Arc<Self>, tab_id: TabId, payload: zendia_browser_core::dnd::DragPayload) {
        let _ = self.core.invoke(Command::TabActivate { tab_id });
        let this = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zendia-tab-upload".into())
            .spawn(move || {
                let open_instead = |this: &Arc<Self>| {
                    let _ = this.core.invoke(Command::DndDrop {
                        payload: payload.clone(),
                        target: zendia_browser_core::dnd::DropTarget::Tab { tab_id },
                        in_background: false,
                    });
                };
                // The page must be there: an unloaded tab loads when shown.
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                loop {
                    let ready = this.hub_adapter.view_id_for_tab_opt(tab_id).is_some()
                        && this.core.model().tab(tab_id).is_some_and(|t| !t.is_loading);
                    if ready {
                        break;
                    }
                    if std::time::Instant::now() > deadline {
                        open_instead(&this);
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
                let files: Vec<zendia_automation::WebChatFilePayload> =
                    zendia_browser_core::webchat::filter_dropped_files(&payload.local_paths())
                        .into_iter()
                        .filter_map(|path| {
                            use base64::Engine as _;
                            let bytes = std::fs::read(&path).ok()?;
                            Some(zendia_automation::WebChatFilePayload {
                                name: path.file_name()?.to_str()?.to_string(),
                                mime: zendia_browser_core::webchat::infer_mime_type(&path, &bytes),
                                data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                            })
                        })
                        .collect();
                if files.is_empty() {
                    open_instead(&this);
                    return;
                }
                let uploaded = matches!(
                    this.hub_adapter.eval_automation_sync(
                        tab_id,
                        zendia_automation::AutomationRequest::PageUploadFiles { files },
                        std::time::Duration::from_secs(10),
                    ),
                    Ok(zendia_automation::AutomationResponse::WebChatResult { ref data })
                        if data.get("ok").and_then(serde_json::Value::as_bool) == Some(true)
                );
                if !uploaded {
                    open_instead(&this);
                }
            });
    }

    /// Opens the agent panel in `window` (the focused one when `None`) and hands it a drop's text and files.
    fn send_agent_drop(
        &self,
        window: Option<zendia_browser_core::model::WindowId>,
        text: String,
        paths: Vec<std::path::PathBuf>,
        send: bool,
    ) {
        let _ = self.core.invoke(Command::PanelOpen {
            panel_id: zendia_browser_core::contributions::SidePanelId::new(zendia_browser_core::agent::AGENT_PANEL_ID),
            focus: true,
        });
        let target_win = window.or_else(|| self.core.model().focused_window());
        let tx = {
            let wins = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            target_win
                .and_then(|wid| wins.get(&wid).and_then(|w| w.tx.clone()))
                .or_else(|| wins.values().find_map(|w| w.tx.clone()))
        };
        if let Some(tx) = tx {
            let _ = tx.try_send(WindowInboxMsg::AgentDropReady {
                text,
                paths: paths.iter().map(|p| p.to_string_lossy().into_owned()).collect(),
                send,
            });
        }
    }

    /// Opens the agent panel and stages `path` in its composer, in the focused window (or every window).
    fn send_agent_attachment(&self, path: &std::path::Path) {
        let path_str = path.to_string_lossy().into_owned();
        let _ = self.core.invoke(Command::PanelOpen {
            panel_id: zendia_browser_core::contributions::SidePanelId::new(zendia_browser_core::agent::AGENT_PANEL_ID),
            focus: true,
        });
        let target_win = self.core.model().focused_window();
        let txs: Vec<async_channel::Sender<WindowInboxMsg>> = {
            let wins = self.windows.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(wid) = target_win
                && let Some(tx) = wins.get(&wid).and_then(|w| w.tx.clone())
            {
                vec![tx]
            } else {
                wins.values().filter_map(|w| w.tx.clone()).collect()
            }
        };
        for tx in txs {
            let _ = tx.try_send(WindowInboxMsg::AgentAttachFile { path: path_str.clone() });
        }
    }

    /// An image dropped on the agent panel (from a page, the library or another application): fetched with its
    /// page's credentials when it is a link, saved with the agent's attachments, and staged in the composer.
    pub fn attach_agent_image(self: &Arc<Self>, image: zendia_browser_core::webchat::WebChatImageAttachment) {
        let this = Arc::clone(self);
        let _ = std::thread::Builder::new()
            .name("zendia-agent-drop-image".into())
            .spawn(move || {
                let Some((name, mime, bytes)) = this.webchat_controller.resolve_dropped_image_bytes(image) else {
                    eprintln!("zendia: the dropped image could not be read");
                    return;
                };
                let dir = startup().data_directory.join("agent").join("attachments");
                if let Err(err) = std::fs::create_dir_all(&dir) {
                    eprintln!("zendia: failed to create agent attachments dir: {err}");
                    return;
                }
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                // The image's own name, kept to a plain file name.
                let safe: String = name
                    .chars()
                    .map(|c| {
                        if c == '/' || c == '\\' || c.is_control() {
                            '_'
                        } else {
                            c
                        }
                    })
                    .collect();
                let safe = safe.trim_start_matches('.');
                let safe = if safe.is_empty() { "image" } else { safe };
                let safe = with_image_extension(safe, &mime);
                let path = dir.join(format!("drop-{ts}-{safe}"));
                if let Err(err) = std::fs::write(&path, &bytes) {
                    eprintln!("zendia: failed to save the dropped image: {err}");
                    return;
                }
                this.send_agent_attachment(&path);
            });
    }

    fn handle_region_captured(self: &Arc<Self>, capture: zendia_browser_core::region::RegionCapture) {
        let tab_id = capture.tab_id.or_else(|| self.core.model().active_tab);
        let Some(tab_id) = tab_id else {
            return;
        };
        let view_id = self.hub_adapter.view_id_for_tab_opt(tab_id).unwrap_or(tab_id.0);
        let Some((frame, _, raw_dpr)) = frames::latest_image_handle(view_id) else {
            self.core.show_webchat_toast("Could not capture the page frame yet.");
            return;
        };
        let dpr = if raw_dpr > 0.0 { raw_dpr } else { 1.0 };
        let zoom = self.hub_adapter.view_capabilities(view_id).zoom_level;
        let Ok((png_bytes, _, _)) = crop_frame_to_png(&frame, capture.rect, capture.whole_page, dpr, zoom) else {
            self.core.show_webchat_toast("Failed to encode the captured region.");
            return;
        };

        match capture.target {
            zendia_browser_core::region::RegionCaptureTarget::Agent => {
                let dir = startup().data_directory.join("agent").join("attachments");
                if let Err(err) = std::fs::create_dir_all(&dir) {
                    eprintln!("zendia: failed to create agent attachments dir: {err}");
                    return;
                }
                let ts = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let path = dir.join(format!("region-{ts}.png"));
                if let Err(err) = std::fs::write(&path, &png_bytes) {
                    eprintln!("zendia: failed to write region capture PNG: {err}");
                    return;
                }
                self.send_agent_attachment(&path);
            }
            zendia_browser_core::region::RegionCaptureTarget::WebChat { site_id, all } => {
                self.webchat_controller
                    .handle_region_captured(Some(tab_id), png_bytes, site_id, all);
            }
        }
    }

    fn handle_hub_message(self: &Arc<Self>, message: HubMessage) {
        let hub = hub::connection();
        let adapter = &self.hub_adapter;
        let core = self.core.as_ref();
        let download_adapter = &self.download_adapter;
        let pip_host = &self.pip_host;

        match message {
            HubMessage::ViewInstallBackingStores(client::ViewInstallBackingStores {
                view_id,
                page_id,
                bitmap_ids,
                backing_stores,
            }) => {
                if pip_host.is_pip_view(view_id) {
                    pip_host.install_backing_stores(view_id, page_id, bitmap_ids, backing_stores);
                    return;
                }
                if !adapter.has_view(view_id) {
                    if let Some(front) = bitmap_ids.first() {
                        hub.post_or_log(server::ReleaseBackingStore {
                            page_id,
                            bitmap_id: *front,
                        });
                    }
                    return;
                }
                adapter.record_page_view(page_id, view_id);
                let result = frames::install_view_backing_stores(view_id, page_id, bitmap_ids, backing_stores);
                if let Some(front_id) = result.release_front_id {
                    hub.post_or_log(server::ReleaseBackingStore {
                        page_id,
                        bitmap_id: front_id,
                    });
                }
                if result.dmabuf_import_failed {
                    hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
                        view_id,
                        presents_from_cpu_memory: true,
                    });
                }
            }
            HubMessage::ViewAddBackingStores(client::ViewAddBackingStores {
                view_id,
                bitmap_ids,
                backing_stores,
            }) => {
                if pip_host.is_pip_view(view_id) {
                    pip_host.add_backing_stores(view_id, bitmap_ids, backing_stores);
                    return;
                }
                if frames::add_view_backing_stores(view_id, bitmap_ids, backing_stores) {
                    hub.post_or_log(server::ViewSetPresentsFromCpuMemory {
                        view_id,
                        presents_from_cpu_memory: true,
                    });
                }
            }
            HubMessage::ViewRetireBackingStores(client::ViewRetireBackingStores { view_id, bitmap_ids }) => {
                if pip_host.is_pip_view(view_id) {
                    pip_host.retire_backing_stores(view_id, &bitmap_ids);
                    return;
                }
                frames::retire_view_backing_stores(view_id, &bitmap_ids);
            }
            HubMessage::ViewClearBackingStores(client::ViewClearBackingStores { view_id }) => {
                if pip_host.is_pip_view(view_id) {
                    pip_host.clear_backing_stores(view_id);
                    return;
                }
                frames::clear_view_backing_stores(view_id);
            }
            HubMessage::ViewPresentBackingStore(present) => {
                if pip_host.is_pip_view(present.view_id) {
                    if let Some(bitmap_id) =
                        pip_host.present_backing_store(present.view_id, present.bitmap_id, present.size)
                    {
                        hub.post_or_log(server::ReleaseBackingStore {
                            page_id: present.page_id,
                            bitmap_id,
                        });
                    }
                    return;
                }
                let result = frames::present_view_backing_store(
                    present.view_id,
                    present.page_id,
                    present.bitmap_id,
                    present.size,
                    present.device_pixel_ratio,
                );
                if let Some(bitmap_id) = result.immediate_release {
                    hub.post_or_log(server::ReleaseBackingStore {
                        page_id: present.page_id,
                        bitmap_id,
                    });
                }
                if result.presented {
                    crate::perf::page_frame(present.view_id, result.first_frame);
                    if result.first_frame {
                        {
                            let mut latest = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                            latest.entry(present.view_id).or_default().has_frame = true;
                        }
                        self.broadcast_msg(|| WindowInboxMsg::FirstFrameReady {
                            view_id: present.view_id,
                        });
                    }
                    let platform = Platform::get();
                    for os_wid in os_windows_for_view(present.view_id) {
                        if !freya_winit::request_redraw_immediate(os_wid)
                            && let Some(window) = platform.try_window(os_wid)
                        {
                            window.request_redraw();
                        }
                    }
                }
            }
            HubMessage::ViewAcceptPresentedBackingStore(client::ViewAcceptPresentedBackingStore {
                view_id,
                bitmap_id,
                damage_rect,
            }) => {
                frames::record_view_damage_rect(view_id, bitmap_id, damage_rect);
            }
            HubMessage::ZendiaScreenshotTaken(client::ZendiaScreenshotTaken { request_id, bitmap, .. }) => {
                let rgba = bitmap
                    .and_then(|bitmap| bitmap.0)
                    .and_then(|bitmap| crate::frames::read_bitmap_as_rgba(&bitmap));
                adapter.on_screenshot_taken(request_id, rgba);
            }
            HubMessage::ZendiaPageCaptured(client::ZendiaPageCaptured {
                request_id,
                bitmap,
                document,
                ..
            }) => {
                let picture = bitmap
                    .and_then(|bitmap| bitmap.0)
                    .and_then(|bitmap| crate::frames::read_bitmap_as_rgba(&bitmap))
                    .map(PageCapture::Picture);
                let document = || {
                    document
                        .as_ref()
                        .and_then(crate::frames::read_shared_memory)
                        .map(PageCapture::Document)
                };
                adapter.on_page_captured(request_id, picture.or_else(document));
            }
            HubMessage::SettingsChanged(client::SettingsChanged { settings_json, .. }) => {
                adapter.on_settings_json(&settings_json.0);
            }
            HubMessage::ViewStateChanged(client::ViewStateChanged { view_id, state }) => {
                let rgb = (
                    state.page_background_color.red(),
                    state.page_background_color.green(),
                    state.page_background_color.blue(),
                );
                let bg_changed = {
                    let mut map = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                    match map.get_mut(&view_id) {
                        Some(entry) if entry.background == rgb => false,
                        Some(entry) => {
                            entry.background = rgb;
                            true
                        }
                        None => {
                            map.insert(
                                view_id,
                                SharedSurfaceSnapshot {
                                    background: rgb,
                                    ..SharedSurfaceSnapshot::default()
                                },
                            );
                            true
                        }
                    }
                };
                if bg_changed {
                    self.broadcast_msg(|| WindowInboxMsg::Background { view_id, rgb });
                }
                let ime_state = crate::page_a11y::page_ime_state_from_hub(&state.input_method_state);
                let ime_changed = {
                    let mut map = self.page_ime_states.lock().unwrap_or_else(|e| e.into_inner());
                    if map.get(&view_id) != Some(&ime_state) {
                        map.insert(view_id, ime_state.clone());
                        true
                    } else {
                        false
                    }
                };
                if ime_changed {
                    self.broadcast_msg(|| WindowInboxMsg::ImeStateChanged {
                        view_id,
                        state: ime_state.clone(),
                    });
                }
                adapter.on_view_state_changed(view_id, &state);
            }
            HubMessage::ViewTitleChange(client::ViewTitleChange { view_id, title }) => {
                adapter.on_title_changed(view_id, title.to_string_lossy());
            }
            HubMessage::ViewFaviconChange(client::ViewFaviconChange { view_id, favicon, .. }) => {
                let image = favicon
                    .and_then(|bitmap| bitmap.0)
                    .and_then(|bitmap| crate::frames::read_bitmap_as_rgba(&bitmap))
                    .and_then(|(width, height, rgba)| {
                        FaviconImage::new_capped(width, height, rgba, zendia_browser_core::model::MAX_FAVICON_SIDE)
                    });
                adapter.on_favicon_changed(view_id, image);
            }
            HubMessage::ViewUrlChange(client::ViewUrlChange { view_id, url }) => {
                adapter.on_url_changed(view_id, url.as_str().to_string());
                // Without any extension the server isn't running, and the store page has nothing to install one with.
                if zendia_browser_core::site_info::is_extension_store_page(url.as_str()) {
                    let hub_adapter = Arc::clone(&self.hub_adapter);
                    self.ext_adapter
                        .start_for_page(move || hub_adapter.load_store_page_again(view_id));
                }
            }
            HubMessage::ViewLoadingStateChange(client::ViewLoadingStateChange { view_id, is_loading }) => {
                adapter.note_auxiliary_loading(view_id, is_loading);
                adapter.on_loading_state_changed(view_id, is_loading);
            }
            HubMessage::ViewLoadStart(start) => {
                adapter.on_load_start(start.view_id);
            }
            HubMessage::ViewLoadFinish(finish) => {
                adapter.on_load_finish(finish.view_id);
            }
            HubMessage::ViewPageBackgroundColorChange(client::ViewPageBackgroundColorChange { view_id, color }) => {
                let rgb = (color.red(), color.green(), color.blue());
                let changed = {
                    let mut map = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = map.entry(view_id).or_default();
                    if entry.background != rgb {
                        entry.background = rgb;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    self.broadcast_msg(|| WindowInboxMsg::Background { view_id, rgb });
                }
            }
            HubMessage::ViewCursorChange(client::ViewCursorChange { view_id, cursor }) => {
                let cursor = cursor_icon(&cursor);
                let changed = {
                    let mut map = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = map.entry(view_id).or_default();
                    if entry.cursor != cursor {
                        entry.cursor = cursor;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    self.broadcast_msg(|| WindowInboxMsg::Cursor { view_id, cursor });
                }
            }
            HubMessage::ViewLinkHover(client::ViewLinkHover { view_id, url }) => {
                let url_str = url.as_str().to_string();
                let changed = {
                    let mut map = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = map.entry(view_id).or_default();
                    if entry.hovered_link.as_deref() != Some(url_str.as_str()) {
                        entry.hovered_link = Some(url_str.clone());
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    self.broadcast_msg(|| WindowInboxMsg::LinkHover {
                        view_id,
                        url: Some(url_str.clone()),
                    });
                }
            }
            HubMessage::ViewLinkUnhover(client::ViewLinkUnhover { view_id }) => {
                let changed = {
                    let mut map = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = map.entry(view_id).or_default();
                    entry.hovered_link.take().is_some()
                };
                if changed {
                    self.broadcast_msg(|| WindowInboxMsg::LinkHover { view_id, url: None });
                }
            }
            HubMessage::ViewFinishHandlingKeyEvent(client::ViewFinishHandlingKeyEvent { view_id, event, .. }) => {
                if let Some(tx) = self.sender_for_view(view_id) {
                    let _ = tx.try_send(WindowInboxMsg::KeyEventFinished {
                        view_id,
                        event: Box::new(event),
                    });
                }
            }
            HubMessage::ViewFinishHandlingMouseEvent(client::ViewFinishHandlingMouseEvent {
                view_id,
                input_id,
                event,
                result,
            }) => {
                if event.r#type == Web_MouseEvent_Type::MouseWheel {
                    // Only the window that recorded `input_id` acts on it.
                    self.broadcast_msg(|| WindowInboxMsg::WheelFinished {
                        view_id,
                        input_id,
                        result,
                    });
                }
            }
            // The agent's network feed, for views it watches through the Hub while DevTools is off.
            HubMessage::ZendiaNetworkEvent(client::ZendiaNetworkEvent { view_id, event_json }) => {
                if let Ok(json) = event_json.as_str() {
                    self.agent_adapter.devtools_network().feed_hub_event(view_id, json);
                }
            }
            HubMessage::ZendiaNetworkBody(client::ZendiaNetworkBody {
                view_id,
                request_id,
                data,
            }) => {
                self.agent_adapter
                    .devtools_network()
                    .feed_hub_body(view_id, request_id, data.as_ref());
            }
            HubMessage::ViewPointerLockChange(client::ViewPointerLockChange { view_id, locked, .. }) => {
                if let Some(tx) = self.sender_for_view(view_id) {
                    let _ = tx.try_send(WindowInboxMsg::PointerLockChanged { view_id, locked });
                }
            }
            HubMessage::ZendiaBrowsingDataEstimated(client::ZendiaBrowsingDataEstimated { request_id, sizes_json }) => {
                let raw = sizes_json.as_str().unwrap_or("");
                if let Some(sizes) = zendia_browser_core::privacy::BrowsingDataSizes::from_engine_json(raw) {
                    self.core.feed_browsing_data_estimate(request_id, sizes);
                }
            }
            HubMessage::ZendiaBrowsingDataCleared(client::ZendiaBrowsingDataCleared { request_id, ok }) => {
                self.core.feed_browsing_data_cleared(request_id, ok);
                let waiter = {
                    let mut guard = self.shutdown_clear_waiter.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.as_ref().is_some_and(|(id, _)| *id == request_id) {
                        guard.take().map(|(_, tx)| tx)
                    } else {
                        None
                    }
                };
                if let Some(tx) = waiter {
                    let _ = tx.try_send(ok);
                }
            }
            HubMessage::ViewDidStartDrag(client::ViewDidStartDrag { view_id, types, values }) => {
                if let Some(tx) = self.sender_for_view(view_id) {
                    let _ = tx.try_send(WindowInboxMsg::PageDragStarted {
                        view_id,
                        types: types.into_iter().map(|t| t.into_string().unwrap_or_default()).collect(),
                        values: values
                            .into_iter()
                            .map(|v| v.into_string().unwrap_or_default())
                            .collect(),
                    });
                }
            }
            HubMessage::ViewFinishHandlingDragEvent(client::ViewFinishHandlingDragEvent {
                view_id,
                input_id,
                event,
            }) => {
                if let Some(tx) = self.sender_for_view(view_id) {
                    let _ = tx.try_send(WindowInboxMsg::DragEventFinished {
                        view_id,
                        input_id,
                        event_type: event.r#type,
                    });
                }
            }
            HubMessage::ViewFullscreenWindow(client::ViewFullscreenWindow { view_id }) => {
                match self.sender_for_view(view_id) {
                    Some(tx) => {
                        let _ = tx.try_send(WindowInboxMsg::FullscreenRequest { view_id });
                    }
                    // No window shows it: answer the page (denied) instead of leaving its promise pending.
                    None => self.core.feed_view_fullscreen_request(view_id, None),
                }
            }
            HubMessage::ViewExitFullscreenWindow(client::ViewExitFullscreenWindow { view_id }) => {
                self.core.feed_view_exit_fullscreen_request(view_id);
            }
            HubMessage::ViewReleaseInput(client::ViewReleaseInput { view_id, input_id }) => {
                // NB: Events sent without an id (keys, most mouse events) are released as 0; nothing waits on those.
                if input_id != 0 {
                    // Only the window that recorded `input_id` acts on it.
                    self.broadcast_msg(|| WindowInboxMsg::InputReleased { view_id, input_id });
                }
            }
            HubMessage::ViewOpenNewView(client::ViewOpenNewView {
                view_id,
                new_view_id,
                new_view_state,
                activate_tab,
                hints,
            }) => {
                let rgb = (
                    new_view_state.page_background_color.red(),
                    new_view_state.page_background_color.green(),
                    new_view_state.page_background_color.blue(),
                );
                self.latest_surfaces
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(new_view_id)
                    .or_default()
                    .background = rgb;
                self.broadcast_msg(|| WindowInboxMsg::Background {
                    view_id: new_view_id,
                    rgb,
                });
                if hints.popup {
                    adapter.adopt_popup_view(new_view_id, &new_view_state, adapter.tab_id_for_view(view_id), &hints);
                } else {
                    adapter.adopt_opened_view(
                        new_view_id,
                        &new_view_state,
                        adapter.tab_id_for_view(view_id),
                        activate_tab == Web_HTML_ActivateTab::Yes,
                    );
                }
            }
            // A popup's page moves or resizes its window (window.moveTo and friends; `Window.cpp`'s Zendia seam), or
            // WebDriver does. Applied to popup windows only, as Firefox does: a page in a tab doesn't move the browser.
            HubMessage::ViewRepositionWindow(client::ViewRepositionWindow { view_id, position }) => {
                self.with_popup_window_of_view(view_id, move |window| {
                    window.set_outer_position(freya::winit::dpi::LogicalPosition::new(
                        f64::from(position.x),
                        f64::from(position.y),
                    ));
                });
            }
            HubMessage::ViewResizeWindow(client::ViewResizeWindow { view_id, size }) => {
                self.with_popup_window_of_view(view_id, move |window| {
                    // Firefox keeps a window at 100 CSS px or more each way.
                    let _ = window.request_inner_size(freya::winit::dpi::LogicalSize::new(
                        f64::from(size.width.max(100)),
                        f64::from(size.height.max(100)),
                    ));
                });
            }
            HubMessage::ViewMinimizeWindow(client::ViewMinimizeWindow { view_id }) => {
                self.with_popup_window_of_view(view_id, |window| window.set_minimized(true));
            }
            HubMessage::ViewMaximizeWindow(client::ViewMaximizeWindow { view_id }) => {
                self.with_popup_window_of_view(view_id, |window| window.set_maximized(true));
            }
            HubMessage::ViewRestoreWindow(client::ViewRestoreWindow { view_id }) => {
                self.with_popup_window_of_view(view_id, |window| {
                    window.set_minimized(false);
                    window.set_maximized(false);
                });
            }
            HubMessage::AppOpenViewInNewTab(client::AppOpenViewInNewTab {
                view_id,
                source_view_id,
                activate_tab,
                ..
            }) => match hub.send_sync(server::ViewDescription { view_id }) {
                Ok(description) => {
                    let rgb = (
                        description.state.page_background_color.red(),
                        description.state.page_background_color.green(),
                        description.state.page_background_color.blue(),
                    );
                    self.latest_surfaces
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .entry(view_id)
                        .or_default()
                        .background = rgb;
                    self.broadcast_msg(|| WindowInboxMsg::Background { view_id, rgb });
                    adapter.adopt_view(
                        view_id,
                        &description.state,
                        source_view_id.map(|view| adapter.tab_id_for_view(view)),
                        activate_tab == Web_HTML_ActivateTab::Yes,
                    );
                }
                Err(error) => eprintln!("zendia: Unable to show view {view_id}: {error}"),
            },
            HubMessage::AppOpenUrlsInNewTabs(client::AppOpenUrlsInNewTabs { urls }) => {
                // Upstream's `open_urls_in_new_tabs`: every URL in a background tab (`ActivateTab::No`).
                for url in urls {
                    let _ = adapter.open_url_tab(Some(url), None, false);
                }
            }
            HubMessage::AppOpenUrlInNewTab(client::AppOpenUrlInNewTab {
                url,
                activate_tab,
                source_view_id,
                ..
            }) => {
                let _ = adapter.open_url_tab(
                    Some(url),
                    source_view_id.map(|view| adapter.tab_id_for_view(view)),
                    activate_tab == Web_HTML_ActivateTab::Yes,
                );
            }
            HubMessage::GamepadStart(client::GamepadStart { ignore_system_gamepads }) => {
                crate::hub_adapter::gamepads::start(ignore_system_gamepads);
            }
            HubMessage::GamepadSetPolling(client::GamepadSetPolling { polling }) => {
                crate::hub_adapter::gamepads::set_polling(polling);
            }
            HubMessage::GamepadRumble(client::GamepadRumble {
                handle,
                low_frequency_magnitude,
                high_frequency_magnitude,
                duration_ms,
            }) => {
                crate::hub_adapter::gamepads::rumble(
                    handle,
                    low_frequency_magnitude,
                    high_frequency_magnitude,
                    duration_ms,
                );
            }
            HubMessage::GamepadRumbleTriggers(_) => {
                // NB: Trigger rumble is not offered (supports_trigger_rumble is false).
            }
            HubMessage::AppOpenNavigationInNewTab(client::AppOpenNavigationInNewTab {
                navigation,
                activate_tab,
                source_view_id,
                is_private,
            }) => {
                let _ = adapter.open_navigation_tab(
                    navigation,
                    source_view_id.map(|view| adapter.tab_id_for_view(view)),
                    activate_tab == Web_HTML_ActivateTab::Yes,
                    is_private == WebView_IsPrivate::Yes,
                );
            }
            HubMessage::AppOpenNavigationInNewWindow(client::AppOpenNavigationInNewWindow {
                navigation,
                is_private,
            }) => {
                let kind = if is_private == WebView_IsPrivate::Yes {
                    WindowKind::Private
                } else {
                    WindowKind::Normal
                };
                let source = Arc::clone(adapter) as Arc<dyn TabSource>;
                // The window opens on a blank page, whose tab then loads the navigation as the engine prepared it.
                if let Ok(window_id) = core.open_window(kind, Some("about:blank".to_string()), Some(&source)) {
                    let active = core.model().window(window_id).and_then(|window| window.active_tab);
                    if let Some(tab_id) = active
                        && let Ok(view_id) = adapter.view_id_for_tab(tab_id, "app.open_navigation_in_new_window")
                    {
                        adapter.load_navigation_in_view(view_id, navigation);
                    }
                }
            }
            HubMessage::AppOpenUrlInNewWindow(client::AppOpenUrlInNewWindow { url, is_private }) => {
                let kind = if is_private == WebView_IsPrivate::Yes {
                    WindowKind::Private
                } else {
                    WindowKind::Normal
                };
                let source = Arc::clone(adapter) as Arc<dyn TabSource>;
                let _ = core.open_window(kind, Some(url.as_str().to_string()), Some(&source));
            }
            HubMessage::AppOpenNewTab(client::AppOpenNewTab { mut urls }) => {
                crate::single_instance::took_launch();
                if self.take_show_addresses(&mut urls) && urls.is_empty() {
                    return;
                }
                let new_tab = Command::TabNew {
                    url: None,
                    after: None,
                    activate: true,
                };
                if urls.is_empty() {
                    let _ = core.invoke(new_tab.clone());
                }
                for url in urls {
                    // Without an address to open, the Hub gives the new tab page's.
                    let _ = match crate::settings::new_tab_url(url.as_str()) {
                        "about:newtab" => core.invoke(new_tab.clone()),
                        _ => adapter.open_url_tab(Some(url), None, true),
                    };
                }
            }
            HubMessage::AppOpenNewWindow(client::AppOpenNewWindow { mut urls, is_private }) => {
                crate::single_instance::took_launch();
                if self.take_show_addresses(&mut urls) && urls.is_empty() {
                    return;
                }
                // A private window's empty tab is a blank page.
                let first = urls.first().map(|url| match is_private {
                    WebView_IsPrivate::Yes => url.as_str().to_string(),
                    WebView_IsPrivate::No => crate::settings::new_tab_url(url.as_str()).to_string(),
                });
                let source = Arc::clone(adapter) as Arc<dyn TabSource>;
                let kind = if is_private == WebView_IsPrivate::Yes {
                    WindowKind::Private
                } else {
                    WindowKind::Normal
                };
                if let Ok(new_wid) = core.open_window(kind, first, Some(&source)) {
                    for url in urls.into_iter().skip(1) {
                        let _ = adapter.create_and_adopt_tab_in_window(new_wid, Some(url), None, true, false);
                    }
                }
            }
            HubMessage::ViewActivateTab(client::ViewActivateTab { view_id }) => {
                adapter.activate_view(view_id);
            }
            HubMessage::ViewClose(client::ViewClose { view_id }) => {
                self.page_ime_states
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&view_id);
                self.page_a11y_trees
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&view_id);
                self.broadcast_msg(|| WindowInboxMsg::A11yTreeUpdated { view_id, tree: None });
                adapter.finish_close_tab(view_id);
            }
            HubMessage::ViewDiscard(client::ViewDiscard { view_id }) => {
                let model = core.model();
                let target_tab = model
                    .tabs
                    .iter()
                    .find(|tab| tab.view_id == Some(view_id))
                    .map(|tab| tab.id);
                if let Some(tab_id) = target_tab {
                    let visible = model.windows.iter().any(|w| w.active_tab == Some(tab_id))
                        || model.tab(tab_id).is_some_and(|t| t.split_group_id.is_some())
                        || model.glance.as_ref().is_some_and(|g| g.tab_id == tab_id);
                    if !visible && !model.unloaded_tabs.contains(&tab_id) {
                        self.page_ime_states
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&view_id);
                        self.page_a11y_trees
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&view_id);
                        self.broadcast_msg(|| WindowInboxMsg::A11yTreeUpdated { view_id, tree: None });
                        let _ = core.invoke(Command::TabUnload { tab_id: Some(tab_id) });
                    }
                }
            }
            HubMessage::AppSetClipboardText(client::AppSetClipboardText { text, .. }) => {
                if let Ok(text) = text.into_string() {
                    *self.rich_clipboard.lock().unwrap_or_else(|error| error.into_inner()) = None;
                    let _ = freya::clipboard::Clipboard::set(text);
                }
            }
            HubMessage::AppReadClipboardText(client::AppReadClipboardText { request_id, .. }) => {
                let text = freya::clipboard::Clipboard::get().unwrap_or_default();
                hub.post_or_log(server::AnswerClipboardText {
                    request_id,
                    text: libipc_rust::wire::Utf16String::from(text.as_str()),
                });
            }
            HubMessage::AppReadClipboardItem(client::AppReadClipboardItem { request_id }) => {
                let text = freya::clipboard::Clipboard::get().unwrap_or_default();
                let rich = self
                    .rich_clipboard
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .as_ref()
                    .filter(|saved| !text.is_empty() && saved.plain_text_of().as_deref() == Some(text.as_str()))
                    .map(Web_Clipboard_SystemClipboardItem::clone_bytes_only);
                let item = rich.unwrap_or_else(|| {
                    if text.is_empty() {
                        Web_Clipboard_SystemClipboardItem::default()
                    } else {
                        Web_Clipboard_SystemClipboardItem::plain_text(&text)
                    }
                });
                // Copied files and images are read off the UI thread: the app that copied them answers at its own pace,
                // and an image is re-encoded as PNG.
                std::thread::spawn(move || {
                    let item = crate::clipboard_read::complete_item(item);
                    hub::connection().post_or_log(server::AnswerClipboardItem { request_id, item });
                });
            }
            HubMessage::AppInsertClipboardItem(client::AppInsertClipboardItem { item }) => {
                let cloned = item.clone_bytes_only();
                if let Some(text) = cloned.plain_text_of() {
                    let _ = freya::clipboard::Clipboard::set(text);
                } else if let Some(png) = cloned.png_of() {
                    // Decoding it and handing it over takes a while for a large image.
                    std::thread::spawn(move || {
                        if !crate::clipboard_write::copy_png(&png) {
                            eprintln!("zendia: the clipboard did not take the copied image");
                        }
                    });
                }
                *self.rich_clipboard.lock().unwrap_or_else(|error| error.into_inner()) = Some(cloned);
            }
            HubMessage::AppQuitForSignal(_) => Platform::get().exit(),
            HubMessage::ViewRequestContextMenu(client::ViewRequestContextMenu { view_id, request }) => {
                let caps = adapter.view_capabilities(view_id);
                let page_url = core
                    .model()
                    .tab_by_view_id(view_id)
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                let media_type = match request.kind {
                    WebView_ContextMenuKind::Image => Some("image"),
                    WebView_ContextMenuKind::Media => {
                        if request.media.as_ref().is_some_and(|m| m.is_video) {
                            Some("video")
                        } else {
                            Some("audio")
                        }
                    }
                    _ => None,
                };
                let mut target = serde_json::json!({
                    "tabId": view_id as i64,
                    "pageUrl": page_url,
                    "editable": request.is_editable,
                });
                if let Some(link) = request.link_navigation.as_ref() {
                    target["linkUrl"] = serde_json::json!(link.url.as_str());
                }
                if let Some(sel) = request.selected_text.as_ref().and_then(|s| s.as_str().ok())
                    && !sel.is_empty()
                {
                    target["selectionText"] = serde_json::json!(sel);
                }
                if let Some(mt) = media_type {
                    target["mediaType"] = serde_json::json!(mt);
                    if let Some(m) = request.media.as_ref().and_then(|m| m.media_url.as_ref()) {
                        target["srcUrl"] = serde_json::json!(m.as_str());
                    } else if let Some(nav) = request.navigation.as_ref() {
                        target["srcUrl"] = serde_json::json!(nav.url.as_str());
                    }
                }
                let target_json = target.to_string();
                let extension_items = core.extension_context_menu_items(&target_json);
                if let Some(tx) = self.sender_for_view(view_id) {
                    let link_url = request
                        .link_navigation
                        .as_ref()
                        .map(|link| link.url.as_str().to_string());
                    let _ = tx.try_send(WindowInboxMsg::ContextMenu {
                        view_id,
                        request: Box::new(request),
                        can_view_source: caps.can_view_source,
                        can_report_website_issue: caps.can_report_website_issue,
                        search_engine_name: adapter.search_engine_name(),
                        extension_items,
                        target_json,
                    });
                    if let Some(url) = link_url {
                        let hub = Arc::clone(&self.hub_adapter);
                        let tab_id = hub.tab_id_for_view(view_id);
                        let _ = std::thread::Builder::new()
                            .name("zendia-link-text".into())
                            .spawn(move || {
                                let request = zendia_automation::AutomationRequest::LinkText { url: url.clone() };
                                let answer =
                                    hub.eval_automation_sync(tab_id, request, std::time::Duration::from_secs(2));
                                if let Ok(zendia_automation::AutomationResponse::LinkText { text }) = answer
                                    && !text.is_empty()
                                {
                                    let _ = tx.send_blocking(WindowInboxMsg::ContextMenuLinkText { tab_id, url, text });
                                }
                            });
                    }
                }
            }
            HubMessage::ViewRequestSelectDropdown(client::ViewRequestSelectDropdown {
                view_id,
                request_id,
                select_rect,
                item_font_size: _,
                items,
            }) => {
                adapter.set_select_dropdown_request_id(view_id, request_id);
                if let Some(tx) = self.sender_for_view(view_id) {
                    let _ = tx.try_send(WindowInboxMsg::SelectDropdown {
                        view_id,
                        content_position: hub_protocol::Gfx_IntPoint {
                            x: select_rect.x,
                            y: select_rect.y + select_rect.height,
                        },
                        minimum_width: select_rect.width,
                        items,
                    });
                }
            }
            HubMessage::ViewSelectedText(client::ViewSelectedText { text, .. }) => {
                if let Some(bytes) = text {
                    let text = String::from_utf8_lossy(&bytes.0).into_owned();
                    if !text.is_empty() {
                        let _ = freya::clipboard::Clipboard::set(text);
                    }
                }
            }
            HubMessage::ViewFindInPage(client::ViewFindInPage {
                view_id,
                current_match_index,
                total_match_count,
            }) => {
                adapter.on_find_in_page(view_id, current_match_index, total_match_count);
            }
            HubMessage::ViewRequestPermission(client::ViewRequestPermission {
                view_id,
                answer_id,
                request,
            }) => {
                adapter.on_request_permission(view_id, answer_id, request);
            }
            HubMessage::ViewCancelPermissionPrompt(client::ViewCancelPermissionPrompt { view_id, request }) => {
                adapter.on_cancel_permission_prompt(view_id, &request);
            }
            HubMessage::ViewRequestPasskeyChoice(client::ViewRequestPasskeyChoice {
                view_id,
                answer_id,
                kind,
                rp_id,
                options,
            }) => {
                let step = crate::hub_adapter::passkey_choice_step(answer_id, kind, &options);
                adapter.on_passkey_step(view_id, &rp_id, step);
            }
            HubMessage::ViewRequestSecurityKeyPrompt(client::ViewRequestSecurityKeyPrompt {
                view_id,
                answer_id,
                kind,
                rp_id,
                qr_code,
            }) => {
                let step = crate::hub_adapter::passkey_security_key_step(answer_id, kind, qr_code);
                adapter.on_passkey_step(view_id, &rp_id, step);
            }
            HubMessage::ViewUpdatePhonePrompt(client::ViewUpdatePhonePrompt { view_id, state }) => {
                adapter.on_passkey_phone_state(view_id, state);
            }
            HubMessage::ViewDismissPasskeyPrompt(client::ViewDismissPasskeyPrompt { view_id }) => {
                adapter.on_passkey_dismiss(view_id);
            }
            HubMessage::ViewRequestPin(client::ViewRequestPin {
                view_id,
                answer_id,
                reason,
                rp_id,
            }) => {
                let step = crate::hub_adapter::passkey_pin_step(answer_id, reason);
                adapter.on_passkey_step(view_id, &rp_id, step);
            }
            HubMessage::ZendiaHttpAuthRequested(client::ZendiaHttpAuthRequested {
                view_id,
                answer_id,
                details_json,
            }) => {
                adapter.on_http_auth_requested(view_id, answer_id, details_json.as_str().unwrap_or_default());
            }
            HubMessage::ZendiaServiceWorkerRequest(client::ZendiaServiceWorkerRequest {
                answer_id,
                kind,
                details_json,
            }) => {
                adapter.on_service_worker_request(
                    answer_id,
                    kind.as_str().unwrap_or_default(),
                    details_json.as_str().unwrap_or_default(),
                );
            }
            HubMessage::ZendiaPageRequest(client::ZendiaPageRequest {
                view_id,
                answer_id,
                kind,
                details_json,
                blobs,
            }) => {
                adapter.on_page_request(
                    view_id,
                    answer_id,
                    kind.as_str().unwrap_or_default(),
                    details_json.as_str().unwrap_or_default(),
                    blobs,
                );
            }
            HubMessage::ZendiaPasskeysLoaded(client::ZendiaPasskeysLoaded { passkeys_json, .. }) => {
                adapter.on_passkeys_loaded(passkeys_json.as_str().unwrap_or_default());
            }
            HubMessage::ViewShowPasskeyMessage(client::ViewShowPasskeyMessage {
                view_id,
                message,
                rp_id,
            }) => {
                let step = crate::hub_adapter::passkey_message_step(message);
                adapter.on_passkey_step(view_id, &rp_id, step);
            }
            HubMessage::NotificationShow(client::NotificationShow {
                id,
                page_id,
                replaces,
                data,
                attribution,
                icon,
            }) => {
                adapter.on_notification_show(
                    id,
                    page_id,
                    replaces,
                    data,
                    attribution.as_str().unwrap_or_default().to_string(),
                    icon,
                );
            }
            HubMessage::NotificationClose(client::NotificationClose { id }) => {
                adapter.on_notification_close(id);
            }
            HubMessage::AppFocusViewFromNotification(client::AppFocusViewFromNotification { view_id }) => {
                adapter.on_app_focus_view_from_notification(view_id);
            }
            HubMessage::AppOpenUrlInNewTabFromNotification(client::AppOpenUrlInNewTabFromNotification {
                url,
                view_id,
                ..
            }) => {
                adapter.on_app_open_url_in_new_tab_from_notification(url, view_id);
            }
            HubMessage::GeolocationStart(_) => adapter.on_geolocation_start(),
            HubMessage::GeolocationRequestPosition(client::GeolocationRequestPosition { id }) => {
                adapter.on_geolocation_request_position(id);
            }
            HubMessage::GeolocationCancelPositionRequest(client::GeolocationCancelPositionRequest { id }) => {
                adapter.on_geolocation_cancel_position_request(id);
            }
            HubMessage::GeolocationStartWatching(client::GeolocationStartWatching { id }) => {
                adapter.on_geolocation_start_watching(id);
            }
            HubMessage::GeolocationStopWatching(client::GeolocationStopWatching { id }) => {
                adapter.on_geolocation_stop_watching(id);
            }
            HubMessage::CaptureRequestAuthorization(client::CaptureRequestAuthorization { device }) => {
                adapter.on_capture_request_authorization(device)
            }
            HubMessage::ViewTabIndicatorChange(client::ViewTabIndicatorChange {
                view_id,
                indicator,
                visible,
            }) => {
                adapter.on_tab_indicator_change(view_id, indicator, visible);
            }
            HubMessage::ViewWebContentCrashed(client::ViewWebContentCrashed { view_id, .. }) => {
                adapter.on_web_content_crashed(view_id);
            }
            HubMessage::ZendiaWidevineCrashed(client::ZendiaWidevineCrashed { view_id, version }) => {
                adapter.on_widevine_crashed(view_id, version.as_str().unwrap_or_default().to_string());
            }
            HubMessage::ViewEmbedderReply(client::ViewEmbedderReply {
                view_id,
                request_id,
                result_json,
                ..
            }) => {
                if let Ok(json) = result_json.as_str()
                    && let Some((probe_id, can_scroll)) = adapter.on_embedder_reply(view_id, request_id, json)
                {
                    self.broadcast_msg(|| WindowInboxMsg::HorizontalScrollability {
                        view_id,
                        probe_id,
                        can_scroll,
                    });
                }
            }
            HubMessage::ZendiaDownloadOffered(offer) => {
                download_adapter.on_hub_download_offered(offer);
            }
            HubMessage::DownloadAdded(client::DownloadAdded { download }) => {
                download_adapter.mirror_hub_download(&download, true);
            }
            HubMessage::DownloadUpdated(client::DownloadUpdated { download }) => {
                download_adapter.mirror_hub_download(&download, false);
            }
            HubMessage::DownloadRemoved(client::DownloadRemoved { id, .. }) => {
                download_adapter.on_hub_download_removed(id);
            }
            HubMessage::AppAskUserForDownloadPath(ask) => {
                download_adapter.on_hub_ask_download_path(ask);
            }
            HubMessage::AppDisplayDownloadConfirmationDialog(_) => {}
            HubMessage::ViewRequestAlert(client::ViewRequestAlert { view_id, message }) => {
                adapter.on_page_dialog(
                    view_id,
                    PageDialogKind::Alert {
                        message: message.to_string_lossy(),
                    },
                    None,
                );
            }
            HubMessage::ViewRequestConfirm(client::ViewRequestConfirm { view_id, message }) => {
                adapter.on_page_dialog(
                    view_id,
                    PageDialogKind::Confirm {
                        message: message.to_string_lossy(),
                    },
                    None,
                );
            }
            HubMessage::ViewRequestPrompt(client::ViewRequestPrompt {
                view_id,
                message,
                default_value,
            }) => {
                let kind = PageDialogKind::Prompt {
                    message: message.to_string_lossy(),
                    text: default_value.to_string_lossy(),
                };
                adapter.on_page_dialog(view_id, kind, None);
            }
            HubMessage::ViewRequestSetPromptText(client::ViewRequestSetPromptText { view_id, message }) => {
                adapter.on_page_dialog_prompt_text(view_id, message.to_string_lossy());
            }
            HubMessage::ViewRequestAcceptDialog(client::ViewRequestAcceptDialog { view_id }) => {
                adapter.on_page_dialog_close(view_id, true);
            }
            HubMessage::ViewRequestDismissDialog(client::ViewRequestDismissDialog { view_id }) => {
                adapter.on_page_dialog_close(view_id, false);
            }
            HubMessage::ViewRequestBeforeUnload(client::ViewRequestBeforeUnload { view_id, answer_id, .. }) => {
                adapter.on_page_dialog(view_id, PageDialogKind::BeforeUnload, Some(answer_id));
            }
            HubMessage::ViewClosePreflightFinished(client::ViewClosePreflightFinished {
                view_id,
                request_id,
                may_close,
            }) => {
                adapter.on_close_preflight_finished(view_id, request_id, may_close);
            }
            HubMessage::ViewSessionHistoryChanged(client::ViewSessionHistoryChanged { view_id, history, .. }) => {
                adapter.on_session_history_changed(view_id, &history);
                self.schedule_session_save();
            }
            HubMessage::ViewBeforeBrowserInitiatedNavigation(client::ViewBeforeBrowserInitiatedNavigation {
                view_id,
            }) => {
                adapter.on_before_browser_initiated_navigation(view_id);
            }
            HubMessage::ViewTopLevelNavigationCommit(client::ViewTopLevelNavigationCommit { view_id, .. })
            | HubMessage::ViewBrowserHistoryTraversalComplete(client::ViewBrowserHistoryTraversalComplete {
                view_id,
            }) => {
                adapter.on_document_committed(view_id);
                {
                    let mut latest = self.latest_surfaces.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = latest.entry(view_id).or_default();
                    entry.validation = None;
                    entry.tooltip = None;
                }
                self.broadcast_msg(|| WindowInboxMsg::ClearOverlays { view_id });
                self.page_a11y_trees
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&view_id);
                self.broadcast_msg(|| WindowInboxMsg::A11yTreeUpdated { view_id, tree: None });
                if crate::page_a11y::is_screen_reader_active() {
                    hub.post_or_log(server::ViewRequestAccessibilityTree { view_id });
                }
            }
            HubMessage::ViewRequestFilePicker(client::ViewRequestFilePicker {
                view_id,
                accepted_file_types,
                allow_multiple_files,
            }) => {
                adapter.on_file_picker(
                    view_id,
                    accepted_file_types,
                    allow_multiple_files == Web_HTML_AllowMultipleFiles::Yes,
                );
            }
            HubMessage::ViewRequestColorPicker(client::ViewRequestColorPicker { view_id, current_color }) => {
                let rgba = crate::hub_adapter::rgba_of(current_color);
                adapter.on_page_picker(view_id, PageDialogKind::Color { rgba, initial: rgba });
            }
            HubMessage::ViewRequestDatePicker(client::ViewRequestDatePicker {
                view_id,
                input_type,
                value,
                minimum,
                maximum,
            }) => {
                let kind = PageDialogKind::Date {
                    input: crate::hub_adapter::date_kind(&input_type.to_string_lossy()),
                    value: value.to_string_lossy(),
                    min: minimum.to_string_lossy(),
                    max: maximum.to_string_lossy(),
                };
                adapter.on_page_picker(view_id, kind);
            }
            HubMessage::ViewShowValidationMessage(client::ViewShowValidationMessage {
                view_id,
                position,
                message,
            }) => {
                static NEXT_BUBBLE: AtomicU64 = AtomicU64::new(1);
                let bubble = ValidationBubble {
                    position: (position.x, position.y),
                    message: message.to_string_lossy(),
                    seq: NEXT_BUBBLE.fetch_add(1, Ordering::Relaxed),
                };
                self.latest_surfaces
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(view_id)
                    .or_default()
                    .validation = Some(bubble.clone());
                self.broadcast_msg(|| WindowInboxMsg::Validation {
                    view_id,
                    bubble: Some(bubble.clone()),
                });
            }
            HubMessage::ViewEnterTooltipArea(client::ViewEnterTooltipArea { view_id, tooltip }) => {
                let text = String::from_utf8_lossy(&tooltip.0).trim().to_string();
                let opt = (!text.is_empty()).then_some(text);
                self.latest_surfaces
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(view_id)
                    .or_default()
                    .tooltip = opt.clone();
                self.broadcast_msg(|| WindowInboxMsg::Tooltip {
                    view_id,
                    text: opt.clone(),
                });
            }
            HubMessage::ViewLeaveTooltipArea(client::ViewLeaveTooltipArea { view_id }) => {
                self.latest_surfaces
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .entry(view_id)
                    .or_default()
                    .tooltip = None;
                self.broadcast_msg(|| WindowInboxMsg::Tooltip { view_id, text: None });
            }
            HubMessage::ViewRequestExternalUrlConfirmation(client::ViewRequestExternalUrlConfirmation {
                view_id,
                answer_id,
                url,
                application_name,
                ..
            }) => {
                let url = url.as_str().to_string();
                let scheme = url.split(':').next().unwrap_or_default().to_string();
                let application = application_name.as_str().map(str::to_string).unwrap_or_default();
                let kind = PageDialogKind::ExternalUrl {
                    url,
                    scheme,
                    application,
                    web_handlers: Vec::new(),
                };
                adapter.on_page_dialog(view_id, kind, Some(answer_id));
            }
            HubMessage::ExternalUrlResolveHandler(client::ExternalUrlResolveHandler { request_id, url }) => {
                adapter.on_external_url_resolve(request_id, url.as_str().to_string());
            }
            HubMessage::ExternalUrlLaunch(client::ExternalUrlLaunch {
                handler_id,
                request_id,
                url,
            }) => {
                adapter.on_external_url_launch(handler_id, request_id, url.as_str().to_string());
            }
            HubMessage::ExternalUrlReleaseHandler(client::ExternalUrlReleaseHandler { handler_id }) => {
                adapter.on_external_url_release(handler_id);
            }
            HubMessage::ViewVisitedPage(client::ViewVisitedPage {
                view_id,
                url,
                title,
                transition,
            }) => {
                let title = title.and_then(|t| t.as_str().ok().map(str::to_string));
                core.feed_visit(
                    adapter.tab_id_for_view(view_id),
                    url.as_str(),
                    title.as_deref(),
                    transition == WebView_HistoryVisitTransition::Reload,
                );
            }
            HubMessage::ViewVisitedPageTitleChange(client::ViewVisitedPageTitleChange { view_id, url, title }) => {
                if let Ok(title) = title.as_str() {
                    core.feed_visit_title(adapter.tab_id_for_view(view_id), url.as_str(), title);
                }
            }
            HubMessage::AppDidClearHistorySince(client::AppDidClearHistorySince { since }) => {
                let secs = since.seconds_since_epoch();
                let since_secs = (secs > 0).then_some(secs as u64);
                core.feed_engine_history_cleared_since(since_secs);
            }
            HubMessage::AppDisplayErrorDialog(client::AppDisplayErrorDialog { message }) => {
                let message = message.as_str().map(str::to_string).unwrap_or_default();
                if !message.is_empty() {
                    let _ = core.invoke(Command::ToastShow {
                        message,
                        action_label: None,
                        action_command: None,
                        timeout_ms: Some(5000),
                    });
                }
            }
            HubMessage::DefaultBrowserMakeDefault(_) => {
                adapter.on_hub_default_browser_make_default();
            }
            HubMessage::SpellCheckerCheck(client::SpellCheckerCheck {
                request_id,
                document_tag,
                text,
            }) => {
                adapter.on_spell_checker_check(request_id, document_tag, text.to_string_lossy());
            }
            HubMessage::SpellCheckerGuesses(client::SpellCheckerGuesses {
                request_id,
                document_tag,
                word,
            }) => {
                adapter.on_spell_checker_guesses(request_id, document_tag, word.to_string_lossy());
            }
            HubMessage::SpellCheckerSuggest(client::SpellCheckerSuggest { request_id, .. }) => {
                adapter.on_spell_checker_suggest(request_id);
            }
            HubMessage::SpellCheckerIgnore(client::SpellCheckerIgnore { document_tag, word }) => {
                adapter.on_spell_checker_ignore(document_tag, word.to_string_lossy());
            }
            HubMessage::SpellCheckerLearn(client::SpellCheckerLearn { word, .. }) => {
                adapter.on_spell_checker_learn(word.to_string_lossy());
            }
            HubMessage::SpellCheckerCloseDocument(client::SpellCheckerCloseDocument { document_tag }) => {
                adapter.on_spell_checker_close_document(document_tag);
            }
            HubMessage::AppDidEnableDevtools(client::AppDidEnableDevtools { port }) => {
                adapter.on_devtools_enabled(port);
            }
            HubMessage::AppDidDisableDevtools(_) => adapter.on_devtools_disabled(),
            HubMessage::CrashReportsChanged(_) => adapter.on_crash_reports_changed(),
            HubMessage::RequestFinished(client::RequestFinished {
                request_id,
                had_network_error,
                response_code,
                response_headers,
                body,
            }) => {
                adapter.on_request_finished(request_id, had_network_error, response_code, response_headers, body);
            }
            HubMessage::ViewPageDumps(client::ViewPageDumps {
                view_id,
                request_id,
                dumps,
            }) => {
                adapter.on_page_dumps(view_id, request_id, dumps);
            }
            HubMessage::PlatformFeaturesDescription(client::PlatformFeaturesDescription {
                request_id,
                description,
            }) => {
                adapter.on_platform_features_description(request_id, description);
            }
            HubMessage::ViewDidMakeLinkToHighlight(client::ViewDidMakeLinkToHighlight { view_id, url }) => {
                let has_link = url.as_ref().is_some_and(|u| !u.as_str().is_empty());
                let tab_id = adapter.tab_id_for_view(view_id);
                adapter.on_link_to_highlight(view_id, url);
                self.broadcast_msg(|| WindowInboxMsg::LinkToHighlight {
                    tab_id,
                    enabled: has_link,
                });
            }
            HubMessage::ViewContentBlockingChange(client::ViewContentBlockingChange { view_id, snapshot }) => {
                adapter.on_content_blocking_change(view_id, snapshot);
            }
            HubMessage::ViewRequestWebsiteIssueReport(client::ViewRequestWebsiteIssueReport { view_id }) => {
                adapter.on_request_website_issue_report(view_id);
            }
            HubMessage::ViewCrashOverlayStateChange(client::ViewCrashOverlayStateChange { view_id, active }) => {
                adapter.on_crash_overlay_state_change(view_id, active);
            }
            HubMessage::ViewCrashReportSaved(client::ViewCrashReportSaved { view_id }) => {
                adapter.on_crash_report_saved(view_id);
            }
            HubMessage::ViewPerformanceStats(client::ViewPerformanceStats { view_id, stats }) => {
                adapter.on_tab_performance_stats(view_id, stats);
            }
            HubMessage::ViewCompositorLayersChange(client::ViewCompositorLayersChange { view_id, layers }) => {
                adapter.on_compositor_layers_change(view_id, layers);
            }
            HubMessage::ZendiaPipIsDocument(client::ZendiaPipIsDocument { view_id }) => {
                adapter.on_pip_is_document(view_id);
            }
            HubMessage::PipOpen(client::PipOpen {
                view_id,
                owner_view_id,
                video_size,
            }) => {
                pip_host.register_pip_view(view_id);
                adapter.on_pip_open(view_id, owner_view_id, video_size);
            }
            HubMessage::PipHide(client::PipHide { view_id }) => adapter.on_pip_hide(view_id),
            HubMessage::PipSetVideoSize(client::PipSetVideoSize { view_id, video_size }) => {
                adapter.on_pip_set_video_size(view_id, video_size);
            }
            HubMessage::PipClose(client::PipClose { view_id }) => adapter.on_pip_close(view_id),
            // The system's one "now playing": Zendia's cards are per tab (below), and MPRIS is fed from them.
            HubMessage::MediaSessionUpdate(_) => {}
            HubMessage::ZendiaViewMediaSessionUpdate(client::ZendiaViewMediaSessionUpdate { view_id, state }) => {
                adapter.on_view_media_session_update(view_id, state);
            }
            HubMessage::ViewPictureInPictureControlActivated(client::ViewPictureInPictureControlActivated {
                view_id,
                control,
            }) => {
                adapter.on_pip_control_activated(view_id, control);
            }
            HubMessage::ViewScreenWakeLockStateChanged(client::ViewScreenWakeLockStateChanged { view_id, state }) => {
                adapter.on_screen_wake_lock_state_changed(view_id, state);
            }
            HubMessage::TranslatorDetectLanguage(client::TranslatorDetectLanguage { request_id, sample }) => {
                adapter.on_translator_detect_language(request_id, sample);
            }
            HubMessage::TranslatorTargetLanguages(client::TranslatorTargetLanguages {
                request_id,
                source_language,
                candidates,
            }) => {
                adapter.on_translator_target_languages(request_id, source_language, candidates);
            }
            HubMessage::TranslatorCreateSession(client::TranslatorCreateSession {
                session_id,
                source_language,
                target_language,
                prefer_higher_quality,
            }) => {
                adapter.on_translator_create_session(
                    session_id,
                    source_language,
                    target_language,
                    prefer_higher_quality,
                );
            }
            HubMessage::TranslatorChooseSessionModelAgain(client::TranslatorChooseSessionModelAgain {
                session_id,
                prefer_higher_quality,
            }) => {
                adapter.on_translator_choose_session_model_again(session_id, prefer_higher_quality);
            }
            HubMessage::TranslatorCloseSession(client::TranslatorCloseSession { session_id }) => {
                adapter.on_translator_close_session(session_id);
            }
            HubMessage::TranslatorTranslate(client::TranslatorTranslate {
                request_id,
                session_id,
                unit,
            }) => {
                adapter.on_translator_translate(request_id, session_id, unit);
            }
            HubMessage::TranslatorOpenLanguageDownloadSettings(_) => {
                adapter.on_translator_open_language_download_settings();
            }
            HubMessage::ViewInputMethodStateChange(client::ViewInputMethodStateChange { view_id }) => {
                let latest = self
                    .page_ime_states
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&view_id)
                    .cloned();
                if let Some(state) = latest {
                    self.broadcast_msg(|| WindowInboxMsg::ImeStateChanged {
                        view_id,
                        state: state.clone(),
                    });
                }
            }
            HubMessage::ViewAccessibilityTreeReceived(client::ViewAccessibilityTreeReceived {
                view_id,
                sequence,
                tree,
            }) => {
                let Ok(nodes) = tree.decode_nodes() else {
                    eprintln!("zendia: view {view_id}: could not read its accessibility tree");
                    return;
                };
                let converted: Vec<_> = nodes.iter().map(crate::page_a11y::a11y_node_from_hub).collect();
                let snapshot = {
                    let mut trees = self.page_a11y_trees.lock().unwrap_or_else(|e| e.into_inner());
                    let entry = trees.entry(view_id).or_default();
                    let _announcements = entry.update_tree(converted, sequence);
                    entry.clone()
                };
                self.broadcast_msg(|| WindowInboxMsg::A11yTreeUpdated {
                    view_id,
                    tree: Some(snapshot.clone()),
                });
            }
            HubMessage::ViewAccessibilityTreeChanged(client::ViewAccessibilityTreeChanged {
                view_id,
                base_sequence,
                sequence,
                delta,
            }) => {
                let Ok(delta) = delta.decode_delta() else {
                    hub.post_or_log(server::ViewRequestAccessibilityTree { view_id });
                    return;
                };
                let converted = crate::page_a11y::a11y_delta_from_hub(&delta);
                let result = {
                    let mut trees = self.page_a11y_trees.lock().unwrap_or_else(|e| e.into_inner());
                    trees.get_mut(&view_id).and_then(|tree| {
                        tree.apply_delta(&converted, base_sequence, sequence)
                            .map(|_| tree.clone())
                    })
                };
                match result {
                    Some(snapshot) => {
                        self.broadcast_msg(|| WindowInboxMsg::A11yTreeUpdated {
                            view_id,
                            tree: Some(snapshot.clone()),
                        });
                    }
                    None => {
                        // Delta out of sync or tree had been repaired: request a fresh full snapshot.
                        hub.post_or_log(server::ViewRequestAccessibilityTree { view_id });
                    }
                }
            }
            HubMessage::ViewAccessibilityFocusChanged(client::ViewAccessibilityFocusChanged { view_id, node_id }) => {
                let effective = {
                    let mut trees = self.page_a11y_trees.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(tree) = trees.get_mut(&view_id) {
                        tree.set_focused_node(node_id);
                        tree.effective_focus_id()
                    } else {
                        None
                    }
                };
                self.broadcast_msg(|| WindowInboxMsg::A11yFocusChanged {
                    view_id,
                    focused_node_id: effective,
                });
            }
        }
    }

    pub fn shutdown(&self) {
        if self.shut_down.swap(true, Ordering::SeqCst) {
            return;
        }
        if !self.clear_on_exit_ran.swap(true, Ordering::SeqCst) {
            let _ = self.core.perform_clear_on_exit();
        }
        self.save_downloads_now();
        self.core.stop_tts();
        self.dictation_controller.shutdown();
        self.sync_adapter.shutdown();
        self.download_adapter.shutdown();
        self.agent_adapter.shutdown();
        self.ext_adapter.shutdown();
        frames::clear_all_view_frames();
    }
}
