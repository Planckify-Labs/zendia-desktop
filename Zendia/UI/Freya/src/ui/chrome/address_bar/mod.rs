/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Phase 3 address bar and command palette surfaces: floating address bar, Actions mode palette,
//! Site Data Panel, and the window-root [`AddressBarLayer`].

pub mod autofill_prompt;
pub mod bookmark_panel;
pub mod clear_data_dialog;
pub mod floating_bar;
pub mod identity_popup;
pub mod passkey_prompt;
pub mod password_prompt;
pub mod permission_prompt;
pub mod sharing_popover;
pub mod site_panel;
pub mod state;
pub mod translation_panel;

#[allow(unused_imports)]
pub use floating_bar::{FloatingAddressBarCard, FloatingAddressBarOverlay};
#[allow(unused_imports)]
pub use site_panel::{SiteDataPanelCard, SiteDataPanelOverlay, compute_site_panel_origin};
#[allow(unused_imports)]
pub use state::{
    AddressBarMode, AddressBarViewState, compute_floating_bar_geometry, step_highlight, try_use_address_bar_state,
    use_address_bar_state, use_provide_address_bar_state,
};

use freya::prelude::*;

/// Single overlay host placed once at the window root above chrome and page surfaces for the floating address bar
/// and the anchored Site Data Panel.
#[derive(Clone, PartialEq)]
pub struct AddressBarLayer;

impl Component for AddressBarLayer {
    fn render(&self) -> impl IntoElement {
        rect()
            .child(FloatingAddressBarOverlay)
            .child(SiteDataPanelOverlay)
            .child(bookmark_panel::BookmarkPanelOverlay)
            .child(password_prompt::PasswordPromptOverlay)
            .child(passkey_prompt::PasskeyPromptOverlay)
            .child(permission_prompt::PermissionPromptOverlay)
            .child(sharing_popover::SharingPopoverOverlay)
            .child(autofill_prompt::AutofillPromptOverlay)
            .child(identity_popup::IdentityPopupOverlay)
            .child(translation_panel::TranslationPanelOverlay)
            .child(clear_data_dialog::ClearSiteDataDialog)
    }
}
