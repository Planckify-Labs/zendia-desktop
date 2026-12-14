/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Page surfaces, multi-view split layouts, overlay layers, Glance previews, compact mode, and media controls.

pub mod crash_overlay;
pub mod download_arc;
pub mod drm_bar;
pub mod find_bar;
pub mod fullscreen_notice;
pub mod gestures;
pub mod glance;
pub mod glance_motion;
pub mod keymap_context;
pub mod load_bar;
pub mod login_dropdown;
pub mod media_button;
pub mod overlay;
pub mod page_area;
pub mod page_dialog;
pub mod page_tips;
pub mod pip_toggle;
pub mod print_dialog;
pub mod reader_view;
pub mod screenshot;
pub mod surface;
pub mod surface_store;
pub mod x11_pinch;

pub use drm_bar::DrmNotificationBar;
pub use fullscreen_notice::FullscreenNoticeLayer;
pub use gestures::{PageGestureState, SwipeNavigationOverlay};
#[allow(unused_imports)]
pub use keymap_context::{KeymapController, use_keymap, use_provide_keymap};
pub use load_bar::{LoadBarGap, PageLoadBar};
#[allow(unused_imports)]
pub use overlay::{PageOverlayLayer, PageStage, VimOverlayLayer};
#[allow(unused_imports)]
pub use page_area::{PageArea, PaneMode, PlaceholderPage};
#[allow(unused_imports)]
pub use reader_view::{ReaderPopover, ReaderView};
#[allow(unused_imports)]
pub use surface::{PageSurface, SurfaceTarget};
#[allow(unused_imports)]
pub use surface_store::{
    PageHubSink, PageSurfaceContext, PageSurfaceData, PageSurfaceTracker, SurfaceRect, set_page_interaction_hook,
    use_page_surfaces, use_provide_page_surfaces,
};
