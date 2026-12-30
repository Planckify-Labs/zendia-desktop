/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Floating Background Tabs regular-view overlay, collapsible Agent/User rail, live page stage, and sidebar ambient chip.

pub mod autocomplete;
pub mod overlay;
pub mod rail;
pub mod stage;
pub mod state;

pub use overlay::{BackgroundTabsAmbientChip, BackgroundTabsOverlay, BackgroundTabsShell};
pub use state::{
    BG_RAIL_DEFAULT_WIDTH, BackgroundTabsViewState, try_use_background_tabs_state, use_background_tabs_state,
    use_provide_background_tabs_state,
};
