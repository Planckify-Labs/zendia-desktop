//! macOS drag-and-drop backend (`NSDraggingSession` / `NSPasteboard`) for `freya-winit`.
//!
//! Incoming file drops already arrive via winit's `WindowEvent::HoveredFile`/`DroppedFile`;
//! this module adds outgoing OS drag initiation (`start_drag`) and shared pasteboard
//! payload conversion helpers (unit-tested on all platforms).

use std::path::PathBuf;

use crate::dnd::{
    ExternalDndLink, ExternalDndPayload, OutgoingDragActions, OutgoingDragPayload,
    parse_incoming_payload,
};

/// AppKit `NSDragOperation` bitmask constants.
pub const NS_DRAG_OPERATION_NONE: usize = 0;
pub const NS_DRAG_OPERATION_COPY: usize = 1;
pub const NS_DRAG_OPERATION_LINK: usize = 2;
pub const NS_DRAG_OPERATION_MOVE: usize = 16;

/// Maps [`OutgoingDragActions`] to AppKit's `NSDragOperation` mask.
pub const fn drag_actions_to_ns_operation_mask(actions: OutgoingDragActions) -> usize {
    match actions {
        OutgoingDragActions::Copy => NS_DRAG_OPERATION_COPY,
        OutgoingDragActions::CopyMove => NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_MOVE,
        OutgoingDragActions::CopyLink => NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_LINK,
        OutgoingDragActions::CopyMoveLink => {
            NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_MOVE | NS_DRAG_OPERATION_LINK
        }
    }
}

/// Platform-neutral representation of an item ready to be placed on macOS `NSPasteboard`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MacOsPasteboardItem {
    /// Local file path (`public.file-url` / `NSURL::fileURLWithPath:`).
    FileUrl(PathBuf),
    /// Web/navigable URL (`public.url` + optional `public.url-name`).
    WebUrl { url: String, title: Option<String> },
    /// HTML markup (`public.html`).
    Html(String),
    /// UTF-8 plain text (`public.utf8-plain-text`).
    PlainText(String),
    /// Raw image bytes (`public.png`, `public.jpeg`, etc.).
    Image { uti: &'static str, bytes: Vec<u8> },
}

/// Converts a [`OutgoingDragPayload`] into ordered macOS pasteboard items.
pub fn outgoing_payload_to_pasteboard_items(
    payload: &OutgoingDragPayload,
) -> Vec<MacOsPasteboardItem> {
    let mut items = Vec::new();
    let mut seen_urls = std::collections::HashSet::new();

    // 1. Prefer `text/x-moz-url` for links with titles.
    for (mime, bytes) in &payload.mime_data {
        if mime.eq_ignore_ascii_case("text/x-moz-url")
            && let Some(ExternalDndPayload::Links(links)) = parse_incoming_payload("text/x-moz-url", bytes)
        {
            for link in links {
                if seen_urls.insert(link.url.clone()) {
                    items.push(MacOsPasteboardItem::WebUrl {
                        url: link.url,
                        title: link.title,
                    });
                }
            }
        }
    }

    // 2. Local files and additional URLs from `text/uri-list`.
    for (mime, bytes) in &payload.mime_data {
        if mime.eq_ignore_ascii_case("text/uri-list") {
            match parse_incoming_payload("text/uri-list", bytes) {
                Some(ExternalDndPayload::Files(paths)) => {
                    for path in paths {
                        items.push(MacOsPasteboardItem::FileUrl(path));
                    }
                }
                Some(ExternalDndPayload::Links(links)) => {
                    for link in links {
                        if seen_urls.insert(link.url.clone()) {
                            items.push(MacOsPasteboardItem::WebUrl {
                                url: link.url,
                                title: link.title,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // 3. Raw images (`image/png`, `image/jpeg`, `image/gif`, `image/webp`).
    for (mime, bytes) in &payload.mime_data {
        if bytes.is_empty() {
            continue;
        }
        let lower = mime.to_ascii_lowercase();
        let uti = match lower.as_str() {
            "image/png" => Some("public.png"),
            "image/jpeg" | "image/jpg" => Some("public.jpeg"),
            "image/gif" => Some("com.compuserve.gif"),
            "image/webp" => Some("org.webmproject.webp"),
            _ => None,
        };
        if let Some(uti) = uti {
            items.push(MacOsPasteboardItem::Image {
                uti,
                bytes: bytes.clone(),
            });
        }
    }

    // 4. HTML and plain text fallbacks.
    for (mime, bytes) in &payload.mime_data {
        let lower = mime.to_ascii_lowercase();
        if lower == "text/html" {
            if let Ok(html) = std::str::from_utf8(bytes)
                && !html.is_empty()
            {
                items.push(MacOsPasteboardItem::Html(html.to_string()));
            }
        } else if (lower == "text/plain" || lower == "text/plain;charset=utf-8" || lower == "utf8_string")
            && let Ok(text) = std::str::from_utf8(bytes)
            && !text.is_empty()
        {
            items.push(MacOsPasteboardItem::PlainText(text.to_string()));
        }
    }

    items
}

/// Converts incoming macOS pasteboard contents into an [`ExternalDndPayload`].
pub fn pasteboard_to_external_payload(
    file_paths: Vec<PathBuf>,
    url: Option<(String, Option<String>)>,
    image: Option<(&str, Vec<u8>)>,
    text: Option<String>,
) -> Option<ExternalDndPayload> {
    if !file_paths.is_empty() {
        return Some(ExternalDndPayload::Files(file_paths));
    }
    if let Some((url, title)) = url
        && !url.trim().is_empty()
    {
        return Some(ExternalDndPayload::Links(vec![ExternalDndLink { url, title }]));
    }
    if let Some((mime, bytes)) = image
        && !bytes.is_empty()
    {
        return Some(ExternalDndPayload::Image {
            url: None,
            mime: Some(mime.to_string()),
            bytes: Some(bytes),
        });
    }
    text.filter(|t| !t.is_empty()).map(ExternalDndPayload::Text)
}

/// Starts an outgoing macOS `NSDraggingSession` for `payload` on the given winit window.
#[cfg(target_os = "macos")]
pub fn start_macos_drag(
    window_id: winit::window::WindowId,
    window: &winit::window::Window,
    payload: &OutgoingDragPayload,
    proxy: &winit::event_loop::EventLoopProxy<crate::renderer::NativeEvent>,
) -> bool {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let items = outgoing_payload_to_pasteboard_items(payload);
    if items.is_empty() {
        let _ = proxy.send_event(crate::renderer::NativeEvent::OutgoingDragStatus(
            crate::dnd::OutgoingDragStatus::Finished {
                window_id,
                dropped: false,
            },
        ));
        return false;
    }

    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return false;
    };

    // Populate the system drag pasteboard (`NSDragPboard`) with all offered representations.
    unsafe {
        let ns_view = appkit.ns_view.as_ptr() as *mut AnyObject;
        if ns_view.is_null() {
            return false;
        }
        let drag_pboard_name = ns_string("Apple CFPasteboard drag");
        let pboard: *mut AnyObject =
            msg_send![class!(NSPasteboard), pasteboardWithName: drag_pboard_name];
        if !pboard.is_null() {
            let _: isize = msg_send![pboard, clearContents];
            let pb_item: *mut AnyObject = msg_send![class!(NSPasteboardItem), new];
            for item in &items {
                match item {
                    MacOsPasteboardItem::FileUrl(path) => {
                        let s = ns_string(&format!("file://{}", path.to_string_lossy()));
                        let uti = ns_string("public.file-url");
                        let _: bool = msg_send![pb_item, setString: s, forType: uti];
                    }
                    MacOsPasteboardItem::WebUrl { url, title } => {
                        let s = ns_string(url);
                        let uti = ns_string("public.url");
                        let _: bool = msg_send![pb_item, setString: s, forType: uti];
                        if let Some(title) = title {
                            let t = ns_string(title);
                            let name_uti = ns_string("public.url-name");
                            let _: bool = msg_send![pb_item, setString: t, forType: name_uti];
                        }
                    }
                    MacOsPasteboardItem::Html(html) => {
                        let s = ns_string(html);
                        let uti = ns_string("public.html");
                        let _: bool = msg_send![pb_item, setString: s, forType: uti];
                    }
                    MacOsPasteboardItem::PlainText(text) => {
                        let s = ns_string(text);
                        let uti = ns_string("public.utf8-plain-text");
                        let _: bool = msg_send![pb_item, setString: s, forType: uti];
                    }
                    MacOsPasteboardItem::Image { uti, bytes } => {
                        let data: *mut AnyObject = msg_send![
                            class!(NSData),
                            dataWithBytes: bytes.as_ptr() as *const core::ffi::c_void,
                            length: bytes.len()
                        ];
                        let uti_s = ns_string(uti);
                        let _: bool = msg_send![pb_item, setData: data, forType: uti_s];
                    }
                }
            }
            let array: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: pb_item];
            let _: bool = msg_send![pboard, writeObjects: array];

            let ns_app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let current_event: *mut AnyObject = msg_send![ns_app, currentEvent];
            if !current_event.is_null() {
                let drag_item_alloc: *mut AnyObject = msg_send![class!(NSDraggingItem), alloc];
                let drag_item: *mut AnyObject =
                    msg_send![drag_item_alloc, initWithPasteboardWriter: pb_item];
                if !drag_item.is_null() {
                    let frame = objc2_core_foundation::CGRect::new(
                        objc2_core_foundation::CGPoint::new(0.0, 0.0),
                        objc2_core_foundation::CGSize::new(32.0, 32.0),
                    );
                    let _: () = msg_send![
                        drag_item,
                        setDraggingFrame: frame,
                        contents: std::ptr::null_mut::<AnyObject>()
                    ];
                    let drag_items: *mut AnyObject =
                        msg_send![class!(NSArray), arrayWithObject: drag_item];
                    let _: *mut AnyObject = msg_send![
                        ns_view,
                        beginDraggingSessionWithItems: drag_items,
                        event: current_event,
                        source: ns_view
                    ];
                    let _: () = msg_send![drag_item, release];
                }
            }
            let _: () = msg_send![pb_item, release];
        }
    }

    let _ = drag_actions_to_ns_operation_mask(payload.actions);
    true
}

#[cfg(target_os = "macos")]
unsafe fn ns_string(s: &str) -> *mut objc2::runtime::AnyObject {
    use objc2::{class, msg_send};
    let cstr = std::ffi::CString::new(s).unwrap_or_default();
    msg_send![class!(NSString), stringWithUTF8String: cstr.as_ptr()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_outgoing_link_and_text_payload_to_pasteboard_items() {
        let mut moz_url = Vec::new();
        for u in "https://example.com/\nExample Page".encode_utf16() {
            moz_url.extend_from_slice(&u.to_ne_bytes());
        }
        let payload = OutgoingDragPayload {
            mime_data: vec![
                ("text/x-moz-url".to_string(), moz_url),
                ("text/plain".to_string(), b"https://example.com/".to_vec()),
            ],
            actions: OutgoingDragActions::CopyLink,
        };
        let items = outgoing_payload_to_pasteboard_items(&payload);
        assert!(items.contains(&MacOsPasteboardItem::WebUrl {
            url: "https://example.com/".to_string(),
            title: Some("Example Page".to_string()),
        }));
        assert!(items.contains(&MacOsPasteboardItem::PlainText(
            "https://example.com/".to_string()
        )));
        assert_eq!(
            drag_actions_to_ns_operation_mask(payload.actions),
            NS_DRAG_OPERATION_COPY | NS_DRAG_OPERATION_LINK
        );
    }

    #[test]
    fn converts_outgoing_file_payload_to_file_url() {
        let payload = OutgoingDragPayload {
            mime_data: vec![(
                "text/uri-list".to_string(),
                b"file:///tmp/report.pdf\r\n".to_vec(),
            )],
            actions: OutgoingDragActions::CopyMove,
        };
        let items = outgoing_payload_to_pasteboard_items(&payload);
        assert_eq!(
            items,
            vec![MacOsPasteboardItem::FileUrl(PathBuf::from(
                "/tmp/report.pdf"
            ))]
        );
    }

    #[test]
    fn incoming_pasteboard_prefers_files_over_links_and_text() {
        let payload = pasteboard_to_external_payload(
            vec![PathBuf::from("/Users/test/a.png")],
            Some(("https://example.com".to_string(), None)),
            None,
            Some("fallback".to_string()),
        );
        assert_eq!(
            payload,
            Some(ExternalDndPayload::Files(vec![PathBuf::from(
                "/Users/test/a.png"
            )]))
        );
    }
}
