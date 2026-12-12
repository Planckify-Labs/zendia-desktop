//! What a page reads from the system clipboard beyond its text: copied files and a copied image, as Ladybird's Qt UI
//! gives them (`clipboard_item_from_mime_data` in `UI/Qt/Application.cpp`). Freya's own clipboard reads text only.

use hub_protocol::*;
use libipc_rust::wire::{ByteString, File as WireFile, Utf16String};
use std::io::Read;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use zendia_browser_core::webchat::infer_mime_type;

fn with_clipboard<T>(read: impl FnOnce(&mut arboard::Clipboard) -> Option<T>) -> Option<T> {
    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    let slot = CLIPBOARD.get_or_init(|| Mutex::new(arboard::Clipboard::new().ok()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    read(guard.as_mut()?)
}

/// The clipboard's copied files (`text/uri-list` of local files), each as one representation named by its type, the
/// way a page sees files pasted in other engines. Empty when no files were copied.
pub fn copied_files() -> Vec<Web_Clipboard_SystemClipboardRepresentation> {
    let paths = with_clipboard(|clipboard| clipboard.get().file_list().ok()).unwrap_or_default();
    paths.iter().filter_map(|path| file_representation(path)).collect()
}

fn file_representation(path: &Path) -> Option<Web_Clipboard_SystemClipboardRepresentation> {
    if !path.is_file() {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = [0u8; 16];
    let read = file.read(&mut head).unwrap_or(0);
    // The engine reads the file from its start, so the descriptor goes over rewound (a fresh open, not a seek).
    let file = std::fs::File::open(path).ok()?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    let last_modified = file_last_modified_millis(&file);
    Some(Web_Clipboard_SystemClipboardRepresentation {
        name: IpcUtf8String::from(infer_mime_type(path, &head[..read]).as_str()),
        data: Web_Clipboard_SystemClipboardData::File(Web_HTML_SelectedFile {
            name: Utf16String::from(name.as_str()),
            contents: Web_HTML_SelectedFileContents::File(WireFile(file.into())),
            last_modified,
        }),
    })
}

/// The clipboard's image as PNG bytes (`image/png`, which the engine hands a page as a file named `image.png`).
pub fn copied_image_png() -> Option<Web_Clipboard_SystemClipboardRepresentation> {
    let image = with_clipboard(|clipboard| clipboard.get_image().ok())?;
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, image.width as u32, image.height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&image.bytes).ok()?;
    }
    Some(Web_Clipboard_SystemClipboardRepresentation {
        name: IpcUtf8String::from("image/png"),
        data: Web_Clipboard_SystemClipboardData::Bytes(ByteString(bytes)),
    })
}

/// Completes `text_item` (the clipboard's text, or Zendia's own rich copy of it) with what else is on the clipboard:
/// copied files stand in for everything else, as in Qt, since the text of a file copy is only its paths; otherwise a
/// copied image joins the text.
pub fn complete_item(text_item: Web_Clipboard_SystemClipboardItem) -> Web_Clipboard_SystemClipboardItem {
    let files = copied_files();
    if !files.is_empty() {
        return Web_Clipboard_SystemClipboardItem {
            system_clipboard_representations: files,
        };
    }
    let mut item = text_item;
    let has_image = item
        .system_clipboard_representations
        .iter()
        .any(|each| each.name.as_bytes().starts_with(b"image/"));
    if !has_image && let Some(image) = copied_image_png() {
        item.system_clipboard_representations.push(image);
    }
    item
}
