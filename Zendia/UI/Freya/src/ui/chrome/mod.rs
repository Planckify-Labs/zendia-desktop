/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Window shell chrome: window layout, toolbar layouts, vertical sidebar frame, menus and the about dialog.

pub mod about;
pub mod address_bar;
pub mod close_warning;
pub mod fade_text;
pub mod layout;
pub mod menus;
pub mod notification_toasts;
pub mod popup_window;
pub mod private_window;
pub mod sidebar;
pub mod toasts;
pub mod toolbar;
pub mod toolbar_customizer;
pub mod update_prompt;
pub mod window;

#[allow(unused_imports)]
pub use address_bar::{AddressBarLayer, AddressBarMode, AddressBarViewState, use_provide_address_bar_state};
#[allow(unused_imports)]
pub use close_warning::{CloseWarningCard, CloseWarningOverlay};
#[allow(unused_imports)]
pub use layout::{ChromePalette, ToolbarSlots};
#[allow(unused_imports)]
pub use private_window::{PrivateWindowBadge, PrivateWindowEmptySurface};
#[allow(unused_imports)]
pub use sidebar::{FloatingSidebar, SidebarFrame, SidebarResizeHandle};
#[allow(unused_imports)]
pub use toolbar::{FloatingTopBar, LocationBar, ToolbarItemView, TopToolbar, WindowControls};
#[allow(unused_imports)]
pub use update_prompt::{UpdatePromptCard, UpdatePromptOverlay};
#[allow(unused_imports)]
pub use window::{WindowShell, is_empty_page, page_shows_window_glass, window_glass_enabled};
