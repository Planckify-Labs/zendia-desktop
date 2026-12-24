/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Web notifications queue, fullscreen/Do Not Disturb holding, and the cross-platform notification backend interface
//! (freedesktop `org.freedesktop.Notifications` over D-Bus on Linux; stubs for macOS and Windows; Zendia toast
//! fallback when no desktop notification service is running).

use crate::model::{FaviconImage, TabId};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Maximum pixel dimension allowed for an icon sent over D-Bus (`image-data`), matching upstream Ladybird.
pub const NOTIFICATION_ICON_MAX_SIDE: u32 = 128;

/// Default auto-dismiss timeout in milliseconds for fallback Zendia notification toasts when `require_interaction` is
/// false.
pub const FALLBACK_TOAST_TIMEOUT_MS: u64 = 7_000;

/// Text direction requested by the page's `Notification` constructor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NotificationDirection {
    #[default]
    Auto,
    Ltr,
    Rtl,
}

/// The ids of extensions' notifications start here; the engine counts those of pages up from 1.
pub const EXTENSION_NOTIFICATION_IDS: u64 = 1 << 62;

/// Whether an extension showed notification `id`, rather than a page.
pub fn is_from_extension(id: u64) -> bool {
    id >= EXTENSION_NOTIFICATION_IDS
}

/// What became of a notification, for the page or the extension that showed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationReport {
    Shown,
    Failed,
    Clicked,
    ButtonClicked(u32),
    Closed { by_user: bool },
}

/// How a web notification is currently being presented (or held).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationDelivery {
    /// Held while the browser is fullscreen or Do Not Disturb is active.
    Held,
    /// Handed to the OS desktop notification service (`org.freedesktop.Notifications`, etc.).
    System,
    /// Shown in-window as a Zendia Liquid Glass notification toast (no desktop notification service available).
    FallbackToast,
}

/// One web notification originating from a page via the Notifications API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebNotification {
    pub id: u64,
    pub page_id: u64,
    pub tab_id: Option<TabId>,
    pub replaces: Option<u64>,
    /// Site name / origin attribution determined by the engine (never page-supplied).
    pub attribution: String,
    pub title: String,
    pub body: String,
    pub tag: String,
    pub language: String,
    pub direction: NotificationDirection,
    pub silent: Option<bool>,
    pub require_interaction: bool,
    pub renotify: bool,
    /// Site or notification icon in straight RGBA.
    pub icon: Option<FaviconImage>,
    /// The labels of its buttons, which only an extension's notification has.
    pub buttons: Vec<String>,
    pub delivery: NotificationDelivery,
}

/// Asynchronous lifecycle events reported back by a [`NotificationBackend`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationBackendEvent {
    Shown(u64),
    Failed(u64),
    Clicked(u64),
    ButtonClicked { id: u64, button: u32 },
    Closed { id: u64, by_user: bool },
}

pub type NotificationBackendCallback = Arc<dyn Fn(NotificationBackendEvent) + Send + Sync>;

/// Cross-platform OS notification delivery interface.
///
/// Linux implements freedesktop `org.freedesktop.Notifications` over D-Bus; macOS (`UNUserNotificationCenter`) and
/// Windows (WinRT toasts) share this same trait so the core and UI never branch on OS.
pub trait NotificationBackend: Send + Sync {
    /// Whether the platform notification daemon/service is currently reachable.
    fn is_available(&self) -> bool;

    /// Attempts to present `notification` via the platform service.
    ///
    /// Returns `Err` if no service is available or refused the request, allowing the core to fall back to a Zendia
    /// in-window notification toast.
    fn show(&self, notification: &WebNotification) -> Result<(), String>;

    /// Closes an active platform notification previously accepted by [`Self::show`].
    fn close(&self, id: u64);
}

/// Queue of live and held web notifications owned by the browser core.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotificationQueue {
    /// Currently displayed notifications (either via OS backend or fallback toast).
    pub active: Vec<WebNotification>,
    /// Notifications held while fullscreen or Do Not Disturb is active.
    pub held: Vec<WebNotification>,
}

/// Result of enqueueing a notification into [`NotificationQueue`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnqueueResult {
    /// Kept in `held` until fullscreen / Do Not Disturb ends.
    Held,
    /// Ready to deliver now to the platform backend (or fallback toast).
    Deliver(WebNotification),
}

impl NotificationQueue {
    /// Whether incoming notifications should be held instead of shown right away.
    pub fn should_hold(window_fullscreen: bool, hold_in_fullscreen: bool, do_not_disturb: bool) -> bool {
        do_not_disturb || (window_fullscreen && hold_in_fullscreen)
    }

    /// Inserts `notification`, replacing any earlier notification named in `notification.replaces`.
    pub fn enqueue(&mut self, mut notification: WebNotification, hold: bool) -> EnqueueResult {
        if let Some(replaces_id) = notification.replaces {
            self.held.retain(|n| n.id != replaces_id);
            self.active.retain(|n| n.id != replaces_id);
        }
        self.held.retain(|n| n.id != notification.id);
        self.active.retain(|n| n.id != notification.id);

        if hold {
            notification.delivery = NotificationDelivery::Held;
            self.held.push(notification);
            EnqueueResult::Held
        } else {
            notification.delivery = NotificationDelivery::System;
            self.active.push(notification.clone());
            EnqueueResult::Deliver(notification)
        }
    }

    /// Marks an active notification as being presented via Zendia's in-window toast fallback.
    pub fn mark_fallback_toast(&mut self, id: u64) -> bool {
        let Some(entry) = self.active.iter_mut().find(|n| n.id == id) else {
            return false;
        };
        if entry.delivery == NotificationDelivery::FallbackToast {
            return false;
        }
        entry.delivery = NotificationDelivery::FallbackToast;
        true
    }

    /// Moves all held notifications into `active` and returns them for delivery.
    pub fn release_held(&mut self) -> Vec<WebNotification> {
        let mut released = std::mem::take(&mut self.held);
        for notification in &mut released {
            notification.delivery = NotificationDelivery::System;
            self.active.retain(|existing| existing.id != notification.id);
            self.active.push(notification.clone());
        }
        released
    }

    /// Removes notification `id` from whichever list holds it, returning the removed notification.
    pub fn remove(&mut self, id: u64) -> Option<WebNotification> {
        if let Some(pos) = self.held.iter().position(|n| n.id == id) {
            return Some(self.held.remove(pos));
        }
        if let Some(pos) = self.active.iter().position(|n| n.id == id) {
            return Some(self.active.remove(pos));
        }
        None
    }

    pub fn active_by_id(&self, id: u64) -> Option<&WebNotification> {
        self.active.iter().find(|n| n.id == id)
    }

    pub fn fallback_toasts(&self) -> Vec<WebNotification> {
        self.active
            .iter()
            .filter(|n| n.delivery == NotificationDelivery::FallbackToast)
            .cloned()
            .collect()
    }

    pub fn held_count(&self) -> usize {
        self.held.len()
    }
}

/// Capabilities reported by `org.freedesktop.Notifications.GetCapabilities`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FreedesktopCapabilities {
    pub body: bool,
    pub body_markup: bool,
    pub persistence: bool,
    pub actions: bool,
}

impl FreedesktopCapabilities {
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let mut caps = Self::default();
        for name in names {
            match name {
                "body" => caps.body = true,
                "body-markup" => caps.body_markup = true,
                "persistence" => caps.persistence = true,
                "actions" => caps.actions = true,
                _ => {}
            }
        }
        caps
    }
}

/// Freedesktop `image-data` hint tuple: `(width, height, rowstride, has_alpha, bits_per_sample, channels, data)`.
pub type FreedesktopImageData = (i32, i32, i32, bool, i32, i32, Vec<u8>);

/// Arguments prepared for `org.freedesktop.Notifications.Notify`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreedesktopNotifyArgs {
    pub app_name: String,
    pub replaces_id: u32,
    pub app_icon: String,
    pub summary: String,
    pub body: String,
    pub actions: Vec<String>,
    pub urgency: u8,
    pub suppress_sound: bool,
    pub desktop_entry: String,
    pub image_data: Option<FreedesktopImageData>,
    pub expire_timeout: i32,
}

/// Escapes Pango/HTML markup characters for daemons advertising `body-markup`.
pub fn escape_freedesktop_markup(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

/// The action of a notification's button, before its index.
const BUTTON_ACTION_PREFIX: &str = "button-";

/// What pressing `action` of notification `id` means: one of its buttons, else the notification itself.
fn action_event(id: u64, action: &str) -> NotificationBackendEvent {
    match action
        .strip_prefix(BUTTON_ACTION_PREFIX)
        .and_then(|index| index.parse().ok())
    {
        Some(button) => NotificationBackendEvent::ButtonClicked { id, button },
        None => NotificationBackendEvent::Clicked(id),
    }
}

/// Builds freedesktop `Notify` arguments matching upstream `NotificationFreedesktopArguments.cpp`.
pub fn build_freedesktop_notify_args(
    notification: &WebNotification,
    capabilities: FreedesktopCapabilities,
    replaces_daemon_id: u32,
) -> FreedesktopNotifyArgs {
    const EXPIRE_DEFAULT: i32 = -1;
    const EXPIRE_NEVER: i32 = 0;
    const EXPIRE_WITHOUT_PERSISTENCE_MS: i32 = 25_000;
    const URGENCY_NORMAL: u8 = 1;
    const URGENCY_CRITICAL: u8 = 2;

    let (summary, body) = if capabilities.body {
        let mut attribution = notification.attribution.clone();
        let mut body_text = notification.body.clone();
        if capabilities.body_markup {
            attribution = escape_freedesktop_markup(&attribution);
            body_text = escape_freedesktop_markup(&body_text);
        }
        let formatted_body = if body_text.is_empty() {
            attribution
        } else if attribution.is_empty() {
            body_text
        } else {
            format!("{attribution}\n\n{body_text}")
        };
        (notification.title.clone(), formatted_body)
    } else if notification.attribution.is_empty() {
        (notification.title.clone(), String::new())
    } else {
        (
            format!("{} \u{2014} {}", notification.attribution, notification.title),
            String::new(),
        )
    };

    let mut actions = Vec::new();
    if capabilities.actions {
        actions.extend(["default".to_string(), "Activate".to_string()]);
        for (index, label) in notification.buttons.iter().enumerate() {
            actions.extend([format!("{BUTTON_ACTION_PREFIX}{index}"), label.clone()]);
        }
    }

    let sticky = notification.require_interaction;
    let quiet_replacement = notification.replaces.is_some() && !notification.renotify;
    let suppress_sound = notification.silent == Some(true) || quiet_replacement;

    let image_data = notification.icon.as_ref().and_then(|icon| {
        if icon.width == 0
            || icon.height == 0
            || icon.width > NOTIFICATION_ICON_MAX_SIDE
            || icon.height > NOTIFICATION_ICON_MAX_SIDE
        {
            return None;
        }
        let width = icon.width as i32;
        let height = icon.height as i32;
        let rowstride = width * 4;
        let rgba = icon.decode_rgba()?;
        Some((width, height, rowstride, true, 8, 4, rgba))
    });

    let expire_timeout = if sticky {
        EXPIRE_NEVER
    } else if capabilities.persistence {
        EXPIRE_DEFAULT
    } else {
        EXPIRE_WITHOUT_PERSISTENCE_MS
    };

    FreedesktopNotifyArgs {
        app_name: "Zendia".to_string(),
        replaces_id: replaces_daemon_id,
        app_icon: crate::desktop::app_id(),
        summary,
        body,
        actions,
        urgency: if sticky { URGENCY_CRITICAL } else { URGENCY_NORMAL },
        suppress_sound,
        desktop_entry: crate::desktop::app_id(),
        image_data,
        expire_timeout,
    }
}

/// Creates the platform's default [`NotificationBackend`].
pub fn create_platform_notification_backend(callback: NotificationBackendCallback) -> Arc<dyn NotificationBackend> {
    #[cfg(target_os = "linux")]
    {
        if std::env::var_os("ZENDIA_NOTIFICATIONS_FALLBACK_ONLY").is_none()
            && let Some(backend) = linux::FreedesktopNotificationBackend::connect(Arc::clone(&callback))
        {
            return Arc::new(backend);
        }
        Arc::new(UnavailableNotificationBackend)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = callback;
        Arc::new(macos::MacOsNotificationBackend)
    }
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsNotificationBackend::new(callback))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        let _ = callback;
        Arc::new(UnavailableNotificationBackend)
    }
}

/// Fallback backend indicating no OS notification service is available; triggers Zendia's in-window toast.
pub struct UnavailableNotificationBackend;

impl NotificationBackend for UnavailableNotificationBackend {
    fn is_available(&self) -> bool {
        false
    }

    fn show(&self, _notification: &WebNotification) -> Result<(), String> {
        Err("no desktop notification service is available".to_string())
    }

    fn close(&self, _id: u64) {}
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use std::process::{Command, Stdio};

    /// macOS notification backend via `osascript` (native Notification Center banner).
    pub struct MacOsNotificationBackend;

    impl NotificationBackend for MacOsNotificationBackend {
        fn is_available(&self) -> bool {
            true
        }

        fn show(&self, notification: &WebNotification) -> Result<(), String> {
            let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let script = format!(
                "display notification \"{}\" with title \"{}\"",
                esc(&notification.body),
                esc(&notification.title)
            );
            Command::new("/usr/bin/osascript")
                .args(["-e", &script])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map(|_| ())
                .map_err(|e| format!("macOS notification failed: {e}"))
        }

        fn close(&self, _id: u64) {}
    }
}

/// Sends a simple one-shot Windows desktop toast (used by `desktop::notify()` for download completions).
#[cfg(target_os = "windows")]
pub fn send_simple_windows_toast(title: &str, body: &str) {
    windows::send_simple_toast(title, body);
}

/// Initializes Zendia's Windows AppUserModelID (`"Zendia"`) on the current process and `HKCU` registry so Windows
/// Taskbar grouping, Jump Lists, and WinRT Toast notifications all bind to the same application identity.
pub fn init_windows_aumid() {
    #[cfg(target_os = "windows")]
    windows::ensure_aumid_registered();
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const AUMID: &str = "Zendia";
    const TOAST_GROUP: &str = "zendia-web";

    pub(super) fn ensure_aumid_registered() {
        static REGISTERED: OnceLock<()> = OnceLock::new();
        REGISTERED.get_or_init(|| {
            use windows_sys::Win32::System::Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
            };
            use windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
            let aumid_w: Vec<u16> = AUMID.encode_utf16().chain(std::iter::once(0)).collect();
            unsafe {
                let _ = SetCurrentProcessExplicitAppUserModelID(aumid_w.as_ptr());
            }
            let subkey: Vec<u16> = format!("Software\\Classes\\AppUserModelId\\{AUMID}")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let mut hkey: HKEY = std::ptr::null_mut();
            let rc = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    subkey.as_ptr(),
                    0,
                    std::ptr::null(),
                    0,
                    KEY_WRITE,
                    std::ptr::null(),
                    &mut hkey,
                    std::ptr::null_mut(),
                )
            };
            if rc == 0 && !hkey.is_null() {
                let name_w: Vec<u16> = "DisplayName\0".encode_utf16().collect();
                let val_w: Vec<u16> = "Zendia\0".encode_utf16().collect();
                unsafe {
                    RegSetValueExW(
                        hkey,
                        name_w.as_ptr(),
                        0,
                        REG_SZ,
                        val_w.as_ptr().cast(),
                        (val_w.len() * 2) as u32,
                    );
                    RegCloseKey(hkey);
                }
            }
        });
    }

    fn xml_escape(input: &str) -> String {
        input
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    fn write_icon_bmp(id: u64, icon: &FaviconImage) -> Option<PathBuf> {
        let w = icon.width;
        let h = icon.height;
        let rgba = icon.decode_rgba()?;
        if w == 0 || h == 0 || rgba.len() < (w as usize) * (h as usize) * 4 {
            return None;
        }
        let pixel_bytes = (w * h * 4) as u32;
        let file_size = 54 + pixel_bytes;
        let mut bmp = Vec::with_capacity(file_size as usize);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&file_size.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&54u32.to_le_bytes());
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(w as i32).to_le_bytes());
        bmp.extend_from_slice(&(-(h as i32)).to_le_bytes()); // top-down
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&pixel_bytes.to_le_bytes());
        bmp.extend_from_slice(&2835i32.to_le_bytes());
        bmp.extend_from_slice(&2835i32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        for px in rgba.chunks_exact(4).take((w * h) as usize) {
            bmp.push(px[2]);
            bmp.push(px[1]);
            bmp.push(px[0]);
            bmp.push(px[3]);
        }
        let path = std::env::temp_dir().join(format!("zendia-notif-icon-{id}.bmp"));
        std::fs::write(&path, &bmp).ok()?;
        Some(path)
    }

    pub fn send_simple_toast(title: &str, body: &str) {
        ensure_aumid_registered();
        let title_xml = xml_escape(title);
        let body_xml = xml_escape(body);
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{title_xml}</text><text>{body_xml}</text></binding></visual></toast>"
        );
        let ps = format!(
            "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
             [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
             $x = New-Object Windows.Data.Xml.Dom.XmlDocument; $x.LoadXml('{}'); \
             $t = [Windows.UI.Notifications.ToastNotification]::new($x); \
             [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{AUMID}').Show($t)",
            xml.replace('\'', "''")
        );
        let _ = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    /// Windows toast notification backend via WinRT `ToastNotificationManager` with click/close callbacks, icons,
    /// silent/reminder support, and tag-based `close(id)`.
    pub struct WindowsNotificationBackend {
        callback: NotificationBackendCallback,
        tags: Mutex<HashMap<u64, String>>,
    }

    impl WindowsNotificationBackend {
        pub fn new(callback: NotificationBackendCallback) -> Self {
            ensure_aumid_registered();
            Self {
                callback,
                tags: Mutex::new(HashMap::new()),
            }
        }
    }

    impl NotificationBackend for WindowsNotificationBackend {
        fn is_available(&self) -> bool {
            true
        }

        fn show(&self, notification: &WebNotification) -> Result<(), String> {
            ensure_aumid_registered();
            let id = notification.id;
            let tag = format!("n{id}");
            self.tags
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, tag.clone());

            let title = xml_escape(&notification.title);
            let body = xml_escape(&notification.body);
            let attr = xml_escape(&notification.attribution);
            let scenario = if notification.require_interaction {
                " scenario=\"reminder\""
            } else {
                ""
            };
            let audio = if notification.silent == Some(true) {
                "<audio silent=\"true\"/>"
            } else {
                ""
            };
            let icon_path = notification.icon.as_ref().and_then(|img| write_icon_bmp(id, img));
            let image_xml = icon_path
                .as_ref()
                .map(|p| {
                    let uri = format!("file:///{}", p.to_string_lossy().replace('\\', "/"));
                    format!("<image placement=\"appLogoOverride\" src=\"{}\"/>", xml_escape(&uri))
                })
                .unwrap_or_default();
            let attr_xml = if attr.is_empty() {
                String::new()
            } else {
                format!("<text placement=\"attribution\">{attr}</text>")
            };

            let buttons: String = notification
                .buttons
                .iter()
                .enumerate()
                .map(|(index, label)| {
                    let label = xml_escape(label);
                    format!("<action content=\"{label}\" arguments=\"{BUTTON_ACTION_PREFIX}{index}\"/>")
                })
                .collect();
            let actions_xml = if buttons.is_empty() {
                String::new()
            } else {
                format!("<actions>{buttons}</actions>")
            };

            let xml = format!(
                "<toast{scenario}><visual><binding template=\"ToastGeneric\">{image_xml}<text>{title}</text><text>{body}</text>{attr_xml}</binding></visual>{actions_xml}{audio}</toast>"
            );
            let xml_ps = xml.replace('\'', "''");
            let ps = format!(
                "$ErrorActionPreference = 'Stop'; \
                 [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
                 [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
                 $x = New-Object Windows.Data.Xml.Dom.XmlDocument; $x.LoadXml('{xml_ps}'); \
                 $t = [Windows.UI.Notifications.ToastNotification]::new($x); \
                 $t.Tag = '{tag}'; $t.Group = '{TOAST_GROUP}'; \
                 $done = [System.Threading.ManualResetEventSlim]::new($false); \
                 $script:evt = 'CLOSED_APP'; \
                 $t.add_Activated({{ param($s,$e); $script:evt = 'CLICKED'; try {{ $a = ([Windows.UI.Notifications.ToastActivatedEventArgs, Windows.UI.Notifications, ContentType = WindowsRuntime]$e).Arguments; if ($a) {{ $script:evt = 'CLICKED ' + $a }} }} catch {{ }}; $done.Set() }}); \
                 $t.add_Dismissed({{ param($s,$e); if ($e.Reason -eq [Windows.UI.Notifications.ToastDismissalReason]::UserCanceled) {{ $script:evt = 'CLOSED_USER' }} else {{ $script:evt = 'CLOSED_APP' }}; $done.Set() }}); \
                 $t.add_Failed({{ $script:evt = 'FAILED'; $done.Set() }}); \
                 [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{AUMID}').Show($t); \
                 [Console]::Out.WriteLine('SHOWN'); [Console]::Out.Flush(); \
                 [void]$done.Wait(30000); \
                 [Console]::Out.WriteLine($script:evt); [Console]::Out.Flush()"
            );

            let mut child = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &ps,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("Windows toast notification failed: {e}"))?;

            let callback = Arc::clone(&self.callback);
            if let Some(stdout) = child.stdout.take() {
                let _ = std::thread::Builder::new()
                    .name(format!("zendia-win-toast-{id}"))
                    .spawn(move || {
                        let reader = BufReader::new(stdout);
                        for line in reader.lines().map_while(Result::ok) {
                            match line.trim() {
                                "SHOWN" => callback(NotificationBackendEvent::Shown(id)),
                                "CLICKED" => callback(NotificationBackendEvent::Clicked(id)),
                                "CLOSED_USER" => callback(NotificationBackendEvent::Closed { id, by_user: true }),
                                "CLOSED_APP" => callback(NotificationBackendEvent::Closed { id, by_user: false }),
                                "FAILED" => callback(NotificationBackendEvent::Failed(id)),
                                other => {
                                    if let Some(action) = other.strip_prefix("CLICKED ") {
                                        callback(action_event(id, action));
                                    }
                                }
                            }
                        }
                        let _ = child.wait();
                        if let Some(p) = icon_path {
                            let _ = std::fs::remove_file(p);
                        }
                    });
            }
            Ok(())
        }

        fn close(&self, id: u64) {
            let tag = self
                .tags
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id)
                .unwrap_or_else(|| format!("n{id}"));
            let ps = format!(
                "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
                 [Windows.UI.Notifications.ToastNotificationManager]::History.Remove('{tag}', '{TOAST_GROUP}', '{AUMID}')"
            );
            let _ = Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-WindowStyle",
                    "Hidden",
                    "-Command",
                    &ps,
                ])
                .creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use zbus::MatchRule;
    use zbus::blocking::{Connection, MessageIterator, Proxy};
    use zbus::zvariant::{Structure, Value};

    const BUS_NAME: &str = "org.freedesktop.Notifications";
    const OBJECT_PATH: &str = "/org/freedesktop/Notifications";
    const INTERFACE_NAME: &str = "org.freedesktop.Notifications";
    const CLOSED_REASON_DISMISSED_BY_USER: u32 = 2;

    #[derive(Default)]
    struct DaemonState {
        daemon_id_for: HashMap<u64, u32>,
        id_for_daemon_id: HashMap<u32, u64>,
        capabilities: Option<FreedesktopCapabilities>,
        daemon_owner: Option<String>,
    }

    /// Freedesktop `org.freedesktop.Notifications` D-Bus client for Linux.
    pub struct FreedesktopNotificationBackend {
        conn: Connection,
        state: Arc<Mutex<DaemonState>>,
        callback: NotificationBackendCallback,
    }

    impl FreedesktopNotificationBackend {
        pub fn connect(callback: NotificationBackendCallback) -> Option<Self> {
            let conn = crate::bounded::session_bus().ok()?;
            let state = Arc::new(Mutex::new(DaemonState::default()));

            // Spawn one listener for ActionInvoked / NotificationClosed and one for NameOwnerChanged.
            if let Ok(rule) = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface(INTERFACE_NAME)
                .map(|b| b.build())
                && let Ok(iter) = MessageIterator::for_match_rule(rule, &conn, Some(64))
            {
                let listener_state = Arc::clone(&state);
                let listener_cb = Arc::clone(&callback);
                let _ = std::thread::Builder::new()
                    .name("zendia-notify-signals".into())
                    .spawn(move || {
                        for msg in iter.flatten() {
                            handle_notification_signal(&msg, &listener_state, &listener_cb);
                        }
                    });
            }

            if let Ok(rule) = MatchRule::builder()
                .msg_type(zbus::message::Type::Signal)
                .interface("org.freedesktop.DBus")
                .and_then(|b| b.member("NameOwnerChanged"))
                .and_then(|b| b.arg(0, BUS_NAME))
                .map(|b| b.build())
                && let Ok(iter) = MessageIterator::for_match_rule(rule, &conn, Some(16))
            {
                let listener_state = Arc::clone(&state);
                let listener_cb = Arc::clone(&callback);
                let _ = std::thread::Builder::new()
                    .name("zendia-notify-owner".into())
                    .spawn(move || {
                        for msg in iter.flatten() {
                            if let Ok((name, _old_owner, new_owner)) =
                                msg.body().deserialize::<(String, String, String)>()
                                && name == BUS_NAME
                            {
                                handle_owner_changed(&new_owner, &listener_state, &listener_cb);
                            }
                        }
                    });
            }

            Some(Self { conn, state, callback })
        }

        fn service_has_owner(&self) -> bool {
            let Ok(dbus) = Proxy::new(
                &self.conn,
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
            ) else {
                return false;
            };
            dbus.call::<_, _, bool>("NameHasOwner", &(BUS_NAME,)).unwrap_or(false)
        }

        fn ensure_capabilities(&self) -> Result<FreedesktopCapabilities, String> {
            if let Some(caps) = self.state.lock().unwrap_or_else(|e| e.into_inner()).capabilities {
                return Ok(caps);
            }
            if !self.service_has_owner() {
                return Err("org.freedesktop.Notifications has no owner on the session bus".to_string());
            }
            let reply = self
                .conn
                .call_method(
                    Some(BUS_NAME),
                    OBJECT_PATH,
                    Some(INTERFACE_NAME),
                    "GetCapabilities",
                    &(),
                )
                .map_err(|e| format!("GetCapabilities failed: {e}"))?;
            let owner = reply.header().sender().map(|s| s.to_string());
            let names: Vec<String> = reply.body().deserialize().unwrap_or_default();
            let caps = FreedesktopCapabilities::from_names(names.iter().map(String::as_str));
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.capabilities = Some(caps);
            if owner.is_some() {
                state.daemon_owner = owner;
            }
            Ok(caps)
        }
    }

    impl NotificationBackend for FreedesktopNotificationBackend {
        fn is_available(&self) -> bool {
            self.service_has_owner()
        }

        fn show(&self, notification: &WebNotification) -> Result<(), String> {
            let caps = self.ensure_capabilities()?;
            let replaces_daemon_id = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                notification
                    .replaces
                    .and_then(|old_id| state.daemon_id_for.remove(&old_id))
                    .inspect(|daemon_id| {
                        state.id_for_daemon_id.remove(daemon_id);
                    })
                    .unwrap_or(0)
            };

            let args = build_freedesktop_notify_args(notification, caps, replaces_daemon_id);
            let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
            hints.insert("urgency", Value::from(args.urgency));
            if args.suppress_sound {
                hints.insert("suppress-sound", Value::from(true));
            }
            hints.insert("desktop-entry", Value::from(args.desktop_entry.as_str()));
            if let Some((w, h, rowstride, has_alpha, bps, channels, pixels)) = args.image_data {
                let image_struct = Structure::from((w, h, rowstride, has_alpha, bps, channels, pixels));
                hints.insert("image-data", Value::from(image_struct));
            }

            let actions: Vec<&str> = args.actions.iter().map(String::as_str).collect();
            let reply = self
                .conn
                .call_method(
                    Some(BUS_NAME),
                    OBJECT_PATH,
                    Some(INTERFACE_NAME),
                    "Notify",
                    &(
                        args.app_name.as_str(),
                        args.replaces_id,
                        args.app_icon.as_str(),
                        args.summary.as_str(),
                        args.body.as_str(),
                        actions,
                        hints,
                        args.expire_timeout,
                    ),
                )
                .map_err(|e| format!("Notify failed: {e}"))?;

            let owner = reply.header().sender().map(|s| s.to_string());
            let daemon_id: u32 = reply
                .body()
                .deserialize()
                .map_err(|e| format!("Notify reply decode failed: {e}"))?;

            {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if owner.is_some() {
                    state.daemon_owner = owner;
                }
                state.daemon_id_for.insert(notification.id, daemon_id);
                state.id_for_daemon_id.insert(daemon_id, notification.id);
            }
            (self.callback)(NotificationBackendEvent::Shown(notification.id));
            Ok(())
        }

        fn close(&self, id: u64) {
            let daemon_id = {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                let Some(daemon_id) = state.daemon_id_for.remove(&id) else {
                    return;
                };
                state.id_for_daemon_id.remove(&daemon_id);
                daemon_id
            };
            let _ = self.conn.call_method(
                Some(BUS_NAME),
                OBJECT_PATH,
                Some(INTERFACE_NAME),
                "CloseNotification",
                &(daemon_id,),
            );
            (self.callback)(NotificationBackendEvent::Closed { id, by_user: false });
        }
    }

    fn handle_notification_signal(
        msg: &zbus::Message,
        state: &Arc<Mutex<DaemonState>>,
        callback: &NotificationBackendCallback,
    ) {
        let header = msg.header();
        let Some(member) = header.member() else {
            return;
        };
        let sender = header.sender().map(|s| s.to_string());

        match member.as_str() {
            "ActionInvoked" => {
                let Ok((daemon_id, action)) = msg.body().deserialize::<(u32, String)>() else {
                    return;
                };
                let id = {
                    let guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.daemon_owner.is_some() && guard.daemon_owner != sender {
                        return;
                    }
                    guard.id_for_daemon_id.get(&daemon_id).copied()
                };
                if let Some(id) = id {
                    callback(action_event(id, &action));
                }
            }
            "NotificationClosed" => {
                let Ok((daemon_id, reason)) = msg.body().deserialize::<(u32, u32)>() else {
                    return;
                };
                let id = {
                    let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.daemon_owner.is_some() && guard.daemon_owner != sender {
                        return;
                    }
                    let id = guard.id_for_daemon_id.remove(&daemon_id);
                    if let Some(id) = id {
                        guard.daemon_id_for.remove(&id);
                    }
                    id
                };
                if let Some(id) = id {
                    callback(NotificationBackendEvent::Closed {
                        id,
                        by_user: reason == CLOSED_REASON_DISMISSED_BY_USER,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_owner_changed(new_owner: &str, state: &Arc<Mutex<DaemonState>>, callback: &NotificationBackendCallback) {
        let orphaned: Vec<u64> = {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            guard.daemon_owner = (!new_owner.is_empty()).then(|| new_owner.to_string());
            guard.capabilities = None;
            guard.id_for_daemon_id.clear();
            guard.daemon_id_for.drain().map(|(id, _)| id).collect()
        };
        for id in orphaned {
            callback(NotificationBackendEvent::Closed { id, by_user: false });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: u64, title: &str) -> WebNotification {
        WebNotification {
            id,
            page_id: 1,
            tab_id: Some(TabId(1)),
            replaces: None,
            attribution: "mail.example.org".to_string(),
            title: title.to_string(),
            body: "New message <urgent> & ready".to_string(),
            tag: String::new(),
            language: "en".to_string(),
            direction: NotificationDirection::Auto,
            silent: None,
            require_interaction: false,
            renotify: false,
            icon: None,
            buttons: Vec::new(),
            delivery: NotificationDelivery::System,
        }
    }

    #[test]
    fn buttons_become_actions_and_their_presses_come_back() {
        let mut notification = sample(1, "Update");
        notification.buttons = vec!["Install".into(), "Later".into()];
        let with_actions = FreedesktopCapabilities::from_names(["body", "actions"]);
        let args = build_freedesktop_notify_args(&notification, with_actions, 0);
        assert_eq!(
            args.actions,
            ["default", "Activate", "button-0", "Install", "button-1", "Later"]
        );
        assert_eq!(
            action_event(1, "button-1"),
            NotificationBackendEvent::ButtonClicked { id: 1, button: 1 }
        );
        assert_eq!(action_event(1, "default"), NotificationBackendEvent::Clicked(1));
        let without = build_freedesktop_notify_args(&notification, FreedesktopCapabilities::default(), 0);
        assert!(without.actions.is_empty());
    }

    #[test]
    fn queue_holds_and_releases_notifications_in_fullscreen_and_dnd() {
        assert!(NotificationQueue::should_hold(true, true, false));
        assert!(!NotificationQueue::should_hold(true, false, false));
        assert!(NotificationQueue::should_hold(false, false, true));
        assert!(!NotificationQueue::should_hold(false, true, false));

        let mut queue = NotificationQueue::default();
        assert_eq!(queue.enqueue(sample(1, "First"), true), EnqueueResult::Held);
        assert_eq!(queue.held_count(), 1);
        assert!(queue.active.is_empty());

        let mut replacement = sample(2, "Updated");
        replacement.replaces = Some(1);
        assert_eq!(queue.enqueue(replacement, true), EnqueueResult::Held);
        assert_eq!(queue.held_count(), 1);
        assert_eq!(queue.held[0].id, 2);

        let released = queue.release_held();
        assert_eq!(released.len(), 1);
        assert_eq!(released[0].id, 2);
        assert_eq!(queue.held_count(), 0);
        assert_eq!(queue.active.len(), 1);

        assert!(queue.mark_fallback_toast(2));
        assert_eq!(queue.fallback_toasts().len(), 1);
        assert!(queue.remove(2).is_some());
        assert!(queue.fallback_toasts().is_empty());
    }

    #[test]
    fn freedesktop_args_honor_capabilities_markup_sticky_and_quiet_replace() {
        let mut n = sample(7, "Meeting");
        n.require_interaction = true;
        n.replaces = Some(5);
        n.renotify = false;
        n.icon = FaviconImage::new(2, 2, vec![255; 16]);

        let caps = FreedesktopCapabilities::from_names(["body", "body-markup", "actions", "persistence"]);
        let args = build_freedesktop_notify_args(&n, caps, 42);
        assert_eq!(args.replaces_id, 42);
        assert_eq!(args.summary, "Meeting");
        assert_eq!(args.body, "mail.example.org\n\nNew message &lt;urgent&gt; &amp; ready");
        assert_eq!(args.actions, vec!["default", "Activate"]);
        assert_eq!(args.urgency, 2);
        assert_eq!(args.expire_timeout, 0);
        assert!(args.suppress_sound);
        assert!(args.image_data.is_some());

        let minimal_caps = FreedesktopCapabilities::default();
        let mut normal = sample(8, "Hello");
        normal.require_interaction = false;
        let args2 = build_freedesktop_notify_args(&normal, minimal_caps, 0);
        assert_eq!(args2.summary, "mail.example.org \u{2014} Hello");
        assert!(args2.body.is_empty());
        assert!(args2.actions.is_empty());
        assert_eq!(args2.urgency, 1);
        assert_eq!(args2.expire_timeout, 25_000);
        assert!(!args2.suppress_sound);
    }
}
