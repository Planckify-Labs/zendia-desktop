#[cfg(not(target_os = "android"))]
use freya_clipboard::copypasta::{
    ClipboardContext,
    ClipboardProvider,
};
use freya_clipboard::prelude::Clipboard;
#[cfg(not(target_os = "android"))]
use raw_window_handle::HasDisplayHandle;
#[cfg(target_os = "linux")]
use raw_window_handle::RawDisplayHandle;
use winit::event_loop::{
    EventLoopProxy,
    OwnedDisplayHandle,
};

use crate::renderer::NativeEvent;

pub(crate) struct ClipboardBundle {
    pub(crate) clipboard: Clipboard,
    #[cfg(target_os = "linux")]
    pub(crate) wayland_dnd: Option<crate::wayland_dnd::WaylandDndHandle>,
}

#[cfg(target_os = "android")]
pub(crate) fn create_clipboard(
    _display_handle: OwnedDisplayHandle,
    _event_proxy: EventLoopProxy<NativeEvent>,
) -> ClipboardBundle {
    ClipboardBundle {
        clipboard: Clipboard::create(Some(Box::new(freya_clipboard::android::AndroidClipboard))),
    }
}

#[cfg(not(target_os = "android"))]
pub(crate) fn create_clipboard(
    display_handle: OwnedDisplayHandle,
    #[allow(unused_variables)] event_proxy: EventLoopProxy<NativeEvent>,
) -> ClipboardBundle {
    #[cfg(target_os = "linux")]
    let mut wayland_dnd = None;

    let provider = display_handle.display_handle().ok().and_then(|handle| {
        #[allow(clippy::match_single_binding)]
        match handle.as_raw() {
            #[cfg(target_os = "linux")]
            RawDisplayHandle::Wayland(handle) => {
                let clipboard = unsafe {
                    crate::wayland_dnd::WaylandClipboardAndDnd::new(
                        handle.display.as_ptr(),
                        event_proxy,
                    )
                };
                wayland_dnd = Some(clipboard.handle());
                Some(Box::new(WaylandClipboard {
                    clipboard,
                    _display_handle: display_handle.clone(),
                }) as Box<dyn ClipboardProvider>)
            }
            _ => ClipboardContext::new()
                .ok()
                .map(|clipboard| Box::new(clipboard) as Box<dyn ClipboardProvider>),
        }
    });
    ClipboardBundle {
        clipboard: Clipboard::create(provider),
        #[cfg(target_os = "linux")]
        wayland_dnd,
    }
}

/// Keeps the Wayland display alive for as long as the clipboard + DnD worker uses it.
#[cfg(target_os = "linux")]
struct WaylandClipboard {
    clipboard: crate::wayland_dnd::WaylandClipboardAndDnd,
    _display_handle: OwnedDisplayHandle,
}

#[cfg(target_os = "linux")]
impl ClipboardProvider for WaylandClipboard {
    fn get_contents(&mut self) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
        self.clipboard
            .load()
            .map_err(|err| Box::new(err) as Box<dyn std::error::Error + Send + Sync>)
    }

    fn set_contents(
        &mut self,
        contents: String,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.clipboard.store(contents);
        Ok(())
    }
}
