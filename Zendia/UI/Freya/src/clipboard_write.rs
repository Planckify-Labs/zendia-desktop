/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What Zendia puts on the system clipboard beyond text, which is all Freya's own clipboard takes: images and files.

use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// Runs `copy` with the clipboard. The clipboard object stays alive so X11 keeps serving what was put on it.
pub fn with_clipboard(copy: impl FnOnce(&mut arboard::Clipboard) -> Result<(), arboard::Error>) -> bool {
    static CLIPBOARD: OnceLock<Mutex<Option<arboard::Clipboard>>> = OnceLock::new();
    let slot = CLIPBOARD.get_or_init(|| Mutex::new(arboard::Clipboard::new().ok()));
    let mut guard = slot.lock().unwrap_or_else(|error| error.into_inner());
    guard.as_mut().is_some_and(|clipboard| copy(clipboard).is_ok())
}

/// Copies `rgba` (unpremultiplied, `width` by `height`).
pub fn copy_image(width: u32, height: u32, rgba: &[u8]) -> bool {
    with_clipboard(|clipboard| {
        clipboard.set_image(arboard::ImageData {
            width: width as usize,
            height: height as usize,
            bytes: std::borrow::Cow::Borrowed(rgba),
        })
    })
}

/// Copies a PNG file's image.
pub fn copy_png(png: &[u8]) -> bool {
    decode_png(png).is_some_and(|(width, height, rgba)| copy_image(width, height, &rgba))
}

/// Copies files as a file manager does, so they can be pasted into folders, chats and pages.
pub fn copy_files(paths: &[impl AsRef<Path>]) -> bool {
    with_clipboard(|clipboard| clipboard.set().file_list(paths))
}

fn decode_png(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    pixels.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => pixels,
        png::ColorType::GrayscaleAlpha => pixels
            .chunks_exact(2)
            .flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]])
            .collect(),
        _ => return None,
    };
    Some((frame.width, frame.height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(data).unwrap();
        bytes
    }

    #[test]
    fn a_png_of_any_colour_type_becomes_rgba() {
        let rgba = png(png::ColorType::Rgba, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(decode_png(&rgba), Some((2, 1, vec![1, 2, 3, 4, 5, 6, 7, 8])));
        let rgb = png(png::ColorType::Rgb, &[1, 2, 3, 5, 6, 7]);
        assert_eq!(decode_png(&rgb), Some((2, 1, vec![1, 2, 3, 255, 5, 6, 7, 255])));
        let gray = png(png::ColorType::Grayscale, &[9, 200]);
        assert_eq!(decode_png(&gray), Some((2, 1, vec![9, 9, 9, 255, 200, 200, 200, 255])));
        assert_eq!(decode_png(b"not a png"), None);
    }
}
