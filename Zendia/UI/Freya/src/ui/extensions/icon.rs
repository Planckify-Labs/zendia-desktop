/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Native renderer for WebExtension icons (`Encoded` SVG/PNG/JPEG/WebP, raw `Rgba` bitmaps, or fallback kit icon).

use crate::ui::kit::{Icon, IconSize};
use crate::ui::theme::ThemeRole;
use freya::elements::image::{ImageHandle, image};
use freya::engine::prelude::{
    AlphaType, ColorType, FilterMode, FontMgr, ISize, Image as SkImage, ImageInfo, MipmapMode, Paint, SamplingOptions,
    SkData, SkRect, raster_from_data, raster_n32_premul, svg,
};
use freya::prelude::*;
use zendia_browser_core::model::FaviconImage;
use zendia_browser_core::modules::ExtensionIcon;

/// Renders a WebExtension's real icon payload when available, falling back cleanly to a named kit [`Icon`].
#[derive(Clone, PartialEq)]
pub struct ExtensionIconView {
    pub cache_key: String,
    pub fallback_icon: String,
    pub icon_data: Option<ExtensionIcon>,
    pub size: f32,
    pub fallback_role: ThemeRole,
}

impl ExtensionIconView {
    pub fn new(
        cache_key: impl Into<String>,
        fallback_icon: impl Into<String>,
        icon_data: Option<ExtensionIcon>,
        size: f32,
        fallback_role: ThemeRole,
    ) -> Self {
        Self {
            cache_key: cache_key.into(),
            fallback_icon: fallback_icon.into(),
            icon_data,
            size,
            fallback_role,
        }
    }
}

fn decode_raster_handle(icon: &ExtensionIcon) -> Option<ImageHandle> {
    match icon {
        ExtensionIcon::Encoded { mime, bytes } => {
            if mime.eq_ignore_ascii_case("image/svg+xml") || bytes.is_empty() {
                return None;
            }
            let owned = Bytes::copy_from_slice(bytes);
            // SAFETY: `ImageHandle` keeps `owned` alive for as long as the Skia image exists.
            let data = unsafe { SkData::new_bytes(&owned) };
            let img = SkImage::from_encoded(data)?;
            Some(ImageHandle::new(img, owned))
        }
        ExtensionIcon::Rgba { width, height, bytes } => {
            let expected = (*width as usize).checked_mul(*height as usize)?.checked_mul(4)?;
            if *width == 0 || *height == 0 || bytes.len() < expected {
                return None;
            }
            let owned = Bytes::copy_from_slice(&bytes[..expected]);
            let info = ImageInfo::new(
                ISize::new(*width as i32, *height as i32),
                ColorType::RGBA8888,
                AlphaType::Unpremul,
                None,
            );
            // SAFETY: `ImageHandle` keeps `owned` alive for as long as the Skia image exists.
            let data = unsafe { SkData::new_bytes(&owned) };
            let img = raster_from_data(&info, data, (*width as usize) * 4)?;
            Some(ImageHandle::new(img, owned))
        }
    }
}

/// The icon's pixels, its longer side at most `side` px, for places that take pixels (a desktop notification).
pub fn icon_pixels(icon: &ExtensionIcon, side: u32) -> Option<FaviconImage> {
    let fitted = |width: f32, height: f32, may_grow: bool| {
        let scale = side as f32 / width.max(height);
        let scale = if may_grow { scale } else { scale.min(1.0) };
        let px = |length: f32| (length * scale).round().max(1.0) as i32;
        (px(width), px(height))
    };
    let mut surface = if let ExtensionIcon::Encoded { mime, bytes } = icon
        && mime.eq_ignore_ascii_case("image/svg+xml")
    {
        let mut dom = svg::Dom::from_bytes(bytes, FontMgr::empty()).ok()?;
        let own = dom.root().intrinsic_size();
        let (width, height) = if own.width > 0.0 && own.height > 0.0 {
            (own.width, own.height)
        } else {
            (1.0, 1.0)
        };
        let out = fitted(width, height, true);
        let mut surface = raster_n32_premul(out)?;
        dom.set_container_size((width, height));
        let canvas = surface.canvas();
        canvas.scale((out.0 as f32 / width, out.1 as f32 / height));
        dom.render(canvas);
        surface
    } else {
        let picture = decode_raster_handle(icon)?;
        let picture = picture.image;
        let out = fitted(picture.width() as f32, picture.height() as f32, false);
        let mut surface = raster_n32_premul(out)?;
        surface.canvas().draw_image_rect_with_sampling_options(
            &picture,
            None,
            SkRect::from_wh(out.0 as f32, out.1 as f32),
            SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear),
            &Paint::default(),
        );
        surface
    };
    let (width, height) = (surface.width(), surface.height());
    let info = ImageInfo::new(
        ISize::new(width, height),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let read = surface.read_pixels(&info, &mut pixels, width as usize * 4, (0, 0));
    read.then(|| FaviconImage::new(width as u32, height as u32, pixels))?
}

impl Component for ExtensionIconView {
    fn render(&self) -> impl IntoElement {
        if let Some(icon_data) = &self.icon_data {
            if let ExtensionIcon::Encoded { mime, bytes } = icon_data
                && mime.eq_ignore_ascii_case("image/svg+xml")
                && !bytes.is_empty()
            {
                return SvgViewer::new((("ext-svg", self.cache_key.clone()), Bytes::copy_from_slice(bytes)))
                    .width(Size::px(self.size))
                    .height(Size::px(self.size))
                    .into_element();
            }
            if let Some(handle) = decode_raster_handle(icon_data) {
                return image(handle)
                    .width(Size::px(self.size))
                    .height(Size::px(self.size))
                    .into_element();
            }
        }

        // The extension's own picture is content and keeps the slot's size; the fallback icon takes the scale's.
        Icon::new(self.fallback_icon.clone())
            .size(IconSize::fit(self.size))
            .role(self.fallback_role)
            .into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_becomes_pixels_that_fit() {
        let rgba = ExtensionIcon::Rgba {
            width: 4,
            height: 2,
            bytes: [255, 0, 0, 255].repeat(8),
        };
        let small = icon_pixels(&rgba, 128).unwrap();
        assert_eq!((small.width, small.height), (4, 2), "a small one stays small");
        assert_eq!(small.decode_rgba().unwrap()[..4], [255, 0, 0, 255]);
        let fitted = icon_pixels(&rgba, 2).unwrap();
        assert_eq!((fitted.width, fitted.height), (2, 1));

        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><path d="M0 0h10v10H0z" fill="blue"/></svg>"#;
        let drawn = icon_pixels(
            &ExtensionIcon::Encoded {
                mime: "image/svg+xml".into(),
                bytes: svg.into(),
            },
            64,
        )
        .unwrap();
        assert_eq!((drawn.width, drawn.height), (64, 64));
        assert_eq!(drawn.decode_rgba().unwrap()[..4], [0, 0, 255, 255]);
        let broken = ExtensionIcon::Encoded {
            mime: "image/png".into(),
            bytes: b"png".to_vec(),
        };
        assert!(icon_pixels(&broken, 64).is_none());
    }
}
