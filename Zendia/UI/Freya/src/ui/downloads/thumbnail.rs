// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! A video's own picture, fetched when a panel shows it.

use crate::ui::core_view::use_core;
use freya::elements::image::ImageHandle;
use freya::engine::prelude::{Image as SkImage, SkData};
use freya::prelude::*;
use std::sync::Mutex;
use zendia_download_protocol::ProxyMode;
use zendia_download_protocol::video::info::VideoInfo;

const MOST_BYTES: usize = 4 * 1024 * 1024;
/// How wide a picture must be to stay sharp where the panels show it, on a display drawing two pixels for one.
const SHARP_WIDTH: u32 = 320;
/// How many pictures are kept: going between a video and its playlist asks for each only once.
const KEPT: usize = 8;

static PICTURES: Mutex<Vec<(String, Bytes)>> = Mutex::new(Vec::new());

fn kept(url: &str) -> Option<Bytes> {
    let pictures = PICTURES.lock().ok()?;
    pictures
        .iter()
        .find(|(kept, _)| kept == url)
        .map(|(_, bytes)| bytes.clone())
}

/// Keeps the picture at `url`, so that showing it asks nobody (the gallery's samples come this way too).
pub fn keep(url: &str, bytes: Bytes) {
    if let Ok(mut pictures) = PICTURES.lock() {
        pictures.retain(|(kept, _)| kept != url);
        if pictures.len() >= KEPT {
            pictures.remove(0);
        }
        pictures.push((url.to_string(), bytes));
    }
}

/// The smallest of a video's pictures that stays sharp in a panel, or its largest.
pub fn thumbnail_url(info: &VideoInfo) -> Option<String> {
    info.thumbnails
        .iter()
        .filter(|picture| picture.width.is_some_and(|width| width >= SHARP_WIDTH))
        // A picture as tall as it is wide would lose most of itself in a wide frame.
        .filter(|picture| picture.height.zip(picture.width).is_none_or(|(h, w)| h < w))
        .min_by_key(|picture| picture.width)
        .map(|picture| picture.url.clone())
        .or_else(|| info.best_thumbnail().map(str::to_string))
        .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
}

fn decode(bytes: Bytes) -> Option<ImageHandle> {
    // SAFETY: `ImageHandle` keeps `bytes` alive for as long as the Skia image exists.
    let data = unsafe { SkData::new_bytes(&bytes) };
    let image = SkImage::from_encoded(data)?;
    // Decoded once, now: a lazy image would be decoded again each time it is drawn.
    let image = image.make_raster_image(None, None)?;
    Some(ImageHandle::new(image, bytes))
}

/// The picture at `url` once it is here.
pub fn use_thumbnail(url: Option<String>) -> Option<ImageHandle> {
    let core = use_core();
    let mut shown = use_state(|| None::<(String, Option<ImageHandle>)>);
    let have = shown.read().as_ref().map(|(url, _)| url.clone());
    if let Some(url) = url.clone()
        && have.as_deref() != Some(url.as_str())
    {
        let ready = kept(&url).and_then(decode);
        // A proxy chosen for downloads is there so that nothing goes around it, and this fetch would.
        let proxied = matches!(
            core.model().read().download_prefs.network.proxy_mode,
            ProxyMode::Manual | ProxyMode::Pac { .. }
        );
        let ask = ready.is_none() && !proxied;
        shown.set(Some((url.clone(), ready)));
        if ask {
            let (send, receive) = async_channel::bounded(1);
            let wanted = url.clone();
            let _ = std::thread::Builder::new()
                .name("zendia-thumbnail".to_string())
                .spawn(move || {
                    let _ = send.send_blocking(zendia_site_security::fetch::fetch(&wanted, MOST_BYTES));
                });
            spawn(async move {
                let Ok(Ok(answer)) = receive.recv().await else {
                    return;
                };
                let bytes = Bytes::from(answer.bytes);
                keep(&url, bytes.clone());
                let still = shown.peek().as_ref().is_some_and(|(shown, _)| *shown == url);
                if still {
                    shown.set(Some((url, decode(bytes))));
                }
            });
        }
    }
    let url = url?;
    shown
        .read()
        .as_ref()
        .filter(|(shown, _)| *shown == url)
        .and_then(|(_, picture)| picture.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zendia_download_protocol::video::info::Thumbnail;

    #[test]
    fn the_smallest_sharp_picture_is_asked_for() {
        let picture = |name: &str, width: u32, height: u32| Thumbnail {
            url: format!("https://img.example.org/{name}"),
            width: Some(width),
            height: Some(height),
        };
        let mut info = VideoInfo {
            thumbnails: vec![
                picture("tiny", 120, 90),
                picture("large", 1280, 720),
                picture("right", 480, 270),
                picture("square", 400, 400),
            ],
            ..VideoInfo::default()
        };
        assert_eq!(thumbnail_url(&info).as_deref(), Some("https://img.example.org/right"));
        info.thumbnails.truncate(1);
        assert_eq!(thumbnail_url(&info).as_deref(), Some("https://img.example.org/tiny"));
        info.thumbnails = vec![Thumbnail {
            url: "file:///etc/passwd".into(),
            ..Thumbnail::default()
        }];
        assert_eq!(thumbnail_url(&info), None);
    }
}
