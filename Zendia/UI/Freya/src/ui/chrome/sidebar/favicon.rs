/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The favicon square of a tab: the page's own favicon when the engine sent one, otherwise a tinted badge with a
//! built-in icon.

use crate::ui::chrome::sidebar::state::favicon_badge_colors;
use crate::ui::kit::{IconSize, favicon_glyph};
use crate::ui::onboarding::logos::brand_logo_element;
use crate::ui::theme::use_theme;
use freya::elements::image::{ImageHandle, image};
use freya::engine::prelude::{AlphaType, ColorType, ISize, ImageInfo, SkData, raster_from_data};
use freya::prelude::*;
use zendia_browser_core::model::FaviconImage;
use zendia_browser_core::onboarding::SITE_MARK;

use std::cell::RefCell;
use std::sync::{Arc, Weak};

const FAVICON_CACHE_CAP: usize = 96;

struct CachedFavicon {
    key: Weak<[u8]>,
    width: u32,
    height: u32,
    handle: ImageHandle,
}

thread_local! {
    static FAVICON_HANDLES: RefCell<Vec<CachedFavicon>> = const { RefCell::new(Vec::new()) };
}

/// Turns a favicon into an image Freya can draw, caching the decoded `ImageHandle` per interned
/// compressed payload `Arc<[u8]>` so identical site favicons share one decoded `SkImage` / GPU
/// texture and offscreen or collapsed-folder tabs never inflate RGBA pixels until drawn.
pub fn favicon_image_handle(favicon: &FaviconImage) -> Option<ImageHandle> {
    let key_arc = favicon.compressed_arc();
    if let Some(hit) = FAVICON_HANDLES.with(|cache| {
        let mut cache = cache.borrow_mut();
        let pos = cache.iter().position(|entry| {
            entry.width == favicon.width
                && entry.height == favicon.height
                && entry.key.upgrade().is_some_and(|arc| Arc::ptr_eq(&arc, key_arc))
        })?;
        let entry = cache.remove(pos);
        let handle = entry.handle.clone();
        cache.push(entry);
        Some(handle)
    }) {
        return Some(hit);
    }

    let rgba = favicon.decode_rgba()?;
    let bytes = Bytes::from(rgba);
    let info = ImageInfo::new(
        ISize::new(favicon.width as i32, favicon.height as i32),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    // SAFETY: The image handle owns `bytes`, which outlives the image made from them.
    let data = unsafe { SkData::new_bytes(&bytes) };
    let sk_image = raster_from_data(&info, data, favicon.width as usize * 4)?;
    let handle = ImageHandle::new(sk_image, bytes);

    FAVICON_HANDLES.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.retain(|entry| entry.key.strong_count() > 0);
        if cache.len() >= FAVICON_CACHE_CAP {
            cache.remove(0);
        }
        cache.push(CachedFavicon {
            key: Arc::downgrade(key_arc),
            width: favicon.width,
            height: favicon.height,
            handle: handle.clone(),
        });
    });
    Some(handle)
}

/// Drops cached favicon GPU/raster handles whose owning tab favicons have been closed or replaced,
/// and trims excess cold entries during idle memory reclamation.
pub fn purge_dead_entries() {
    FAVICON_HANDLES.with(|cache| {
        let mut cache = cache.borrow_mut();
        cache.retain(|entry| entry.key.strong_count() > 0);
        if cache.len() > 64 {
            let excess = cache.len() - 64;
            cache.drain(..excess);
        }
        if cache.capacity() > cache.len().saturating_mul(2).max(16) {
            cache.shrink_to_fit();
        }
    });
}

/// The favicon of a tab the user unloaded, as Firefox's `.tab-icon-image[pending][discarded]`.
pub const UNLOADED_FAVICON_OPACITY: f32 = 0.5;

/// A tab's favicon name as an icon in the interface's ink, for a place that shows no page favicons. A site pinned during
/// onboarding shows its mark.
pub fn tab_glyph(icon: Option<&str>, color: Color) -> Element {
    let name = icon.unwrap_or("globe");
    if name.starts_with(SITE_MARK) {
        TabFavicon::new(None, Some(name.to_string()))
            .tile(16.0, 11.5, 4.0)
            .into_element()
    } else {
        favicon_glyph(name, IconSize::Regular, color)
    }
}

/// A `tile`-sized square showing a tab's favicon.
#[derive(Clone, PartialEq)]
pub struct TabFavicon {
    pub image: Option<FaviconImage>,
    pub icon: Option<String>,
    pub tile: f32,
    pub glyph: f32,
    pub radius: f32,
    /// Drawn at half opacity: the user unloaded the tab (Firefox's `fadeOutExplicitlyUnloadedTabs` fades the icon only).
    pub faded: bool,
}

impl TabFavicon {
    pub fn new(image: Option<FaviconImage>, icon: Option<String>) -> Self {
        Self {
            image,
            icon,
            tile: 18.0,
            glyph: 11.5,
            radius: 4.5,
            faded: false,
        }
    }

    pub fn faded(mut self, faded: bool) -> Self {
        self.faded = faded;
        self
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
            .opacity(if self.faded { UNLOADED_FAVICON_OPACITY } else { 1.0 })
            .interactive(Interactive::No);

        // NB: A page's own favicon is drawn as is, a little smaller than the tile, without the badge behind it.
        if let Some(handle) = self.image.as_ref().and_then(favicon_image_handle) {
            let size = (self.tile - 2.0).max(self.glyph);
            return tile
                .child(image(handle).width(Size::px(size)).height(Size::px(size)))
                .into_element();
        }

        // A site pinned during onboarding, before its page has been opened.
        if let Some(site) = self.icon.as_deref().and_then(|icon| icon.strip_prefix(SITE_MARK)) {
            // On white, for some of the marks are black.
            return tile
                .background(Color::WHITE)
                .child(brand_logo_element(site, (self.tile * 0.7).round()))
                .into_element();
        }

        let (badge_bg, badge_fg) = favicon_badge_colors(self.icon.as_deref(), &theme);
        let icon_name = self.icon.as_deref().unwrap_or("globe");
        // A badge on an 18px tile takes the Small size; larger tiles the Regular one.
        let size = if self.glyph <= 12.5 {
            IconSize::Small
        } else {
            IconSize::Regular
        };
        let glyph = favicon_glyph(icon_name, size, badge_fg);
        tile.background(badge_bg).child(glyph).into_element()
    }
}
