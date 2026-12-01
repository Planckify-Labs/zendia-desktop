/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The favicon square of a tab: the page's own favicon when the engine sent one, otherwise a tinted badge with a
//! built-in icon.

use crate::ui::chrome::sidebar::state::favicon_badge_colors;
use crate::ui::kit::Icon;
use crate::ui::kit::icons::prepared_icon_bytes;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::elements::image::{ImageHandle, image};
use freya::engine::prelude::{AlphaType, ColorType, ISize, ImageInfo, SkData, raster_from_data};
use freya::prelude::*;
use zendia_browser_core::model::FaviconImage;

/// Turns a favicon into an image Freya can draw.
pub fn favicon_image_handle(favicon: &FaviconImage) -> Option<ImageHandle> {
    let bytes = Bytes::copy_from_slice(&favicon.rgba);
    let info = ImageInfo::new(
        ISize::new(favicon.width as i32, favicon.height as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    // SAFETY: The image handle owns `bytes`, which outlives the image made from them.
    let data = unsafe { SkData::new_bytes(&bytes) };
    let sk_image = raster_from_data(&info, data, favicon.width as usize * 4)?;
    Some(ImageHandle::new(sk_image, bytes))
}

/// A `tile`-sized square showing a tab's favicon.
#[derive(Clone, PartialEq)]
pub struct TabFavicon {
    pub image: Option<FaviconImage>,
    pub icon: Option<String>,
    pub tile: f32,
    pub glyph: f32,
    pub radius: f32,
}

impl TabFavicon {
    pub fn new(image: Option<FaviconImage>, icon: Option<String>) -> Self {
        Self {
            image,
            icon,
            tile: 18.0,
            glyph: 11.5,
            radius: 4.5,
        }
    }

    pub fn tile(mut self, tile: f32, glyph: f32, radius: f32) -> Self {
        self.tile = tile;
        self.glyph = glyph;
        self.radius = radius;
        self
    }
}

impl Component for TabFavicon {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let tile = rect()
            .width(Size::px(self.tile))
            .height(Size::px(self.tile))
            .corner_radius(CornerRadius::new_all(self.radius))
            .center()
            .interactive(Interactive::No);

        // NB: A page's own favicon is drawn as is, a little smaller than the tile, without the badge behind it.
        if let Some(handle) = self.image.as_ref().and_then(favicon_image_handle) {
            let size = (self.tile - 2.0).max(self.glyph);
            return tile
                .child(image(handle).width(Size::px(size)).height(Size::px(size)))
                .into_element();
        }

        let (badge_bg, badge_fg) = favicon_badge_colors(self.icon.as_deref(), &theme);
        let icon_name = self.icon.as_deref().unwrap_or("globe");
        let glyph: Element = if let Some((canonical, bytes)) = prepared_icon_bytes(icon_name) {
            SvgViewer::new((("zendia-icon", canonical), bytes))
                .width(Size::px(self.glyph))
                .height(Size::px(self.glyph))
                .color(badge_fg)
                .show_loader(false)
                .into_element()
        } else {
            Icon::new("globe")
                .size(self.glyph)
                .role(ThemeRole::TextMuted)
                .into_element()
        };
        tile.background(badge_bg).child(glyph).into_element()
    }
}
