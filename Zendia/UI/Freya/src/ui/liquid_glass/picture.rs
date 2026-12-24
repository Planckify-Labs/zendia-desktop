/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! A picture glass stands over, and the backdrop that tells glass where it lies.
//!
//! glisse draws glass over a picture straight from the picture's pixels: it uploads the picture as a texture, has the
//! GPU make its mipmaps, and reads them at a level of detail for the frost (optics.ts). Skia's runtime effects can't
//! pick a level, so the levels are made here, a 2x2 box each as `generateMipmap` makes them, and packed into one
//! atlas the shader reads with its own trilinear blend.

use std::cell::RefCell;
use std::rc::Rc;

use freya::prelude::*;
use skia_safe::{
    AlphaType, ColorType, Data, FilterMode, IPoint, ISize, Image, ImageInfo, MipmapMode, Paint, Rect, SamplingOptions,
};

use skia_safe::image::CachingHint;

use super::skia::image_from_premul;

/// The most mip levels the shader reads.
pub const MAX_LEVELS: usize = 16;

/// A picture, ready to be drawn behind glass and read by it.
pub struct GlassPicture {
    /// The picture as it is, for drawing it behind the glass.
    pub image: Image,
    /// Every mip level, side by side: level 0 at the left, the rest stacked to its right.
    pub atlas: Image,
    /// Each level's place in the atlas: x, y, width, height, in texels.
    pub levels: Vec<[f32; 4]>,
    pub width: u32,
    pub height: u32,
}

impl GlassPicture {
    /// Decodes a picture (PNG, JPEG, WebP) and makes its levels.
    pub fn decode(encoded: &[u8]) -> Option<Self> {
        let image = Image::from_encoded(Data::new_copy(encoded))?;
        let width = image.width() as usize;
        let height = image.height() as usize;
        let info = ImageInfo::new(
            ISize::new(width as i32, height as i32),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        );
        let mut pixels = vec![0u8; width * height * 4];
        if !image.read_pixels(&info, &mut pixels, width * 4, IPoint::new(0, 0), CachingHint::Allow) {
            return None;
        }
        let image = image.make_raster_image(None, CachingHint::Allow).unwrap_or(image);
        Self::from_pixels(image, width, height, pixels)
    }

    /// A picture drawn in code (a page, a pattern), ready to stand glass over.
    pub fn from_image(image: &Image) -> Option<Self> {
        let width = image.width() as usize;
        let height = image.height() as usize;
        let info = ImageInfo::new(
            ISize::new(width as i32, height as i32),
            ColorType::RGBA8888,
            AlphaType::Premul,
            None,
        );
        let mut pixels = vec![0u8; width * height * 4];
        if !image.read_pixels(&info, &mut pixels, width * 4, IPoint::new(0, 0), CachingHint::Allow) {
            return None;
        }
        let image = image
            .make_raster_image(None, CachingHint::Allow)
            .unwrap_or_else(|| image.clone());
        Self::from_pixels(image, width, height, pixels)
    }

    fn from_pixels(image: Image, width: usize, height: usize, pixels: Vec<u8>) -> Option<Self> {
        // Each level a 2x2 box of the last, as `generateMipmap` makes them.
        let mut chain: Vec<(usize, usize, Vec<u8>)> = vec![(width, height, pixels)];
        while chain.len() < MAX_LEVELS {
            let (w, h, last) = chain.last().unwrap();
            if *w == 1 && *h == 1 {
                break;
            }
            let (nw, nh) = ((*w / 2).max(1), (*h / 2).max(1));
            let mut next = vec![0u8; nw * nh * 4];
            for y in 0..nh {
                for x in 0..nw {
                    let x0 = (2 * x).min(w - 1);
                    let x1 = (2 * x + 1).min(w - 1);
                    let y0 = (2 * y).min(h - 1);
                    let y1 = (2 * y + 1).min(h - 1);
                    for channel in 0..4 {
                        let sum = last[(y0 * w + x0) * 4 + channel] as u32
                            + last[(y0 * w + x1) * 4 + channel] as u32
                            + last[(y1 * w + x0) * 4 + channel] as u32
                            + last[(y1 * w + x1) * 4 + channel] as u32;
                        next[(y * nw + x) * 4 + channel] = ((sum + 2) / 4) as u8;
                    }
                }
            }
            chain.push((nw, nh, next));
        }

        let first_width = chain.get(1).map(|level| level.0).unwrap_or(0);
        let atlas_width = width + first_width;
        let atlas_height = height;
        let mut atlas = vec![0u8; atlas_width * atlas_height * 4];
        let mut levels = Vec::with_capacity(chain.len());
        let mut stacked = 0usize;
        for (index, (w, h, data)) in chain.iter().enumerate() {
            let (ox, oy) = if index == 0 { (0, 0) } else { (width, stacked) };
            if index > 0 {
                stacked += h;
            }
            for row in 0..*h {
                let from = row * w * 4;
                let to = ((oy + row) * atlas_width + ox) * 4;
                atlas[to..to + w * 4].copy_from_slice(&data[from..from + w * 4]);
            }
            levels.push([ox as f32, oy as f32, *w as f32, *h as f32]);
        }
        let atlas = image_from_premul(atlas_width, atlas_height, &atlas)?;
        Some(Self {
            image,
            atlas,
            levels,
            width: width as u32,
            height: height as u32,
        })
    }

    /// Where the picture's pixels lie in a box `width` by `height`, as `object-fit: cover` (centred) places them.
    pub fn cover(&self, width: f32, height: f32) -> Rect {
        let across = width / self.width as f32;
        let down = height / self.height as f32;
        let scale = across.max(down);
        let w = self.width as f32 * scale;
        let h = self.height as f32 * scale;
        Rect::from_xywh((width - w) * 0.5, (height - h) * 0.5, w, h)
    }
}

const PICTURES_KEPT: usize = 8;

thread_local! {
    static PICTURES: RefCell<Vec<(&'static str, Rc<GlassPicture>)>> = const { RefCell::new(Vec::new()) };
}

/// Drops cached decoded backdrop pictures and their mipmap atlases when the window goes idle or loses focus.
pub fn purge_caches() {
    PICTURES.with(|pictures| {
        let mut list = pictures.borrow_mut();
        list.clear();
        list.shrink_to_fit();
    });
}

/// The picture for `key`, decoded from `encoded` the first time it's asked for and kept in a small LRU cache.
pub fn picture(key: &'static str, encoded: &'static [u8]) -> Option<Rc<GlassPicture>> {
    if let Some(found) = PICTURES.with(|pictures| {
        let mut list = pictures.borrow_mut();
        let at = list.iter().position(|(k, _)| *k == key)?;
        let item = list.remove(at);
        let pic = item.1.clone();
        list.push(item);
        Some(pic)
    }) {
        return Some(found);
    }
    let made = Rc::new(GlassPicture::decode(encoded)?);
    PICTURES.with(|pictures| {
        let mut list = pictures.borrow_mut();
        list.push((key, made.clone()));
        if list.len() > PICTURES_KEPT {
            list.remove(0);
        }
    });
    Some(made)
}

#[derive(Default)]
struct BackdropState {
    picture: Option<Rc<GlassPicture>>,
    /// Where the picture's pixels were drawn last, in device pixels from the window's top left.
    placed: Option<Rect>,
}

/// What glass stands over. Glass over a backdrop with a picture draws its whole face from the picture's pixels;
/// over one without, it bends and frosts whatever was drawn behind it.
///
/// Draw the backdrop with [`backdrop_picture`] behind the glass: as it's drawn it notes where the picture lies, and the
/// glass reads that as it's drawn after it.
#[derive(Clone, Default)]
pub struct GlassBackdrop(Rc<RefCell<BackdropState>>);

impl PartialEq for GlassBackdrop {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl GlassBackdrop {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the picture, or none for a backdrop of whatever is drawn.
    pub fn set_picture(&self, picture: Option<Rc<GlassPicture>>) {
        let mut state = self.0.borrow_mut();
        let same = match (&state.picture, &picture) {
            (Some(a), Some(b)) => Rc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same {
            state.picture = picture;
            state.placed = None;
        }
    }

    pub fn picture(&self) -> Option<Rc<GlassPicture>> {
        self.0.borrow().picture.clone()
    }

    /// The picture and where it was drawn, in device pixels from the window's top left.
    pub fn placed(&self) -> Option<(Rc<GlassPicture>, Rect)> {
        let state = self.0.borrow();
        Some((state.picture.clone()?, state.placed?))
    }

    fn note(&self, placed: Rect) {
        self.0.borrow_mut().placed = Some(placed);
    }
}

/// Provides `backdrop` to the glass inside, which reads it unless it's given one of its own.
pub fn use_provide_glass_backdrop(backdrop: GlassBackdrop) -> GlassBackdrop {
    use_provide_context(move || backdrop.clone())
}

/// The backdrop glass inside stands over, if any.
pub fn try_use_glass_backdrop() -> Option<GlassBackdrop> {
    try_consume_context::<GlassBackdrop>()
}

/// How many paint layers above its backdrop glass should stand.
///
/// Freya paints by depth, not by order: glass at the same depth as the backdrop's picture may be painted before it,
/// and read where the picture was a frame ago, or be covered by it. Lift what stands over a backdrop by this much
/// (`.layer(Layer::Relative(GLASS_OVER_BACKDROP))`).
pub const GLASS_OVER_BACKDROP: i16 = 4;

/// A rect drawing the backdrop's picture over its whole box, as `object-fit: cover`, and noting where it lies.
pub fn backdrop_picture(backdrop: &GlassBackdrop) -> Rect_ {
    let backdrop = backdrop.clone();
    let callback = RenderCallback::new(move |ctx| {
        let RenderTarget::Background { canvas, .. } = &mut ctx.target else {
            return;
        };
        let Some(picture) = backdrop.picture() else {
            return;
        };
        let size = ctx.size;
        let placed = picture.cover(size.width, size.height);
        let mut paint = Paint::default();
        paint.set_anti_alias(true);
        // A browser draws a picture scaled down from its mipmaps.
        let sampling = SamplingOptions::new(FilterMode::Linear, MipmapMode::Linear);
        canvas.draw_image_rect_with_sampling_options(&picture.image, None, placed, sampling, &paint);
        // Where it lies on screen, in device pixels, past any scale on the way.
        let (device, _) = canvas.local_to_device_as_3x3().map_rect(placed);
        backdrop.note(device);
    });
    // Percent, not fill: it's usually laid absolute over a stage, where fill comes to nothing.
    rect()
        .width(Size::percent(100.0))
        .height(Size::percent(100.0))
        .background(Fill::Callback(callback))
}

/// Freya's rect element type, named so the builder above can return it.
pub type Rect_ = freya::prelude::Rect;
