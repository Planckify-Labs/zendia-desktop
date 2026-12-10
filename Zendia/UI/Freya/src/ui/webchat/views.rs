/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Persistent per-site Hub view registry for the Web chat panel.
//!
//! Delegates to the process-wide [`WebChatController`] so background Web Chat Ask and Ask Every Site flows share the
//! exact same Hub auxiliary views as [`crate::ui::webchat::WebChatPanel`]. In `zendia-gallery` (where no Hub is
//! connected), the registry carries `None` and the Web chat panel renders its native waiting/emblem state instead.

use crate::webchat_ask::WebChatController;
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::model::{ChatSite, ChatSiteId};

/// Window-local handle to the shared [`WebChatController`] view map.
#[derive(Clone, Copy)]
pub struct WebChatViewRegistry {
    controller: State<Option<Arc<WebChatController>>>,
    revision: State<u64>,
}

impl PartialEq for WebChatViewRegistry {
    fn eq(&self, other: &Self) -> bool {
        self.revision == other.revision
    }
}

impl WebChatViewRegistry {
    /// Bumps the reactive revision counter when a background Ask creates or navigates a view.
    pub fn notify_changed(&mut self) {
        let next = self.revision.peek().wrapping_add(1);
        self.revision.set(next);
    }

    /// Returns the existing Hub `view_id` for `site`, lazily creating and navigating it on first selection when a live
    /// Hub adapter is available.
    pub fn ensure_view_for_site(&mut self, site: &ChatSite) -> Option<u64> {
        let _ = *self.revision.read();
        let ctrl = self.controller.peek().clone()?;
        let before = ctrl.views_generation();
        let view_id = ctrl.ensure_view_for_site(site)?;
        if ctrl.views_generation() != before {
            let next = self.revision.peek().wrapping_add(1);
            self.revision.set(next);
        }
        Some(view_id)
    }

    /// Returns the currently allocated `view_id` for `site_id` without creating one.
    pub fn view_for_site(&self, site_id: &ChatSiteId) -> Option<u64> {
        let _ = *self.revision.read();
        self.controller.read().as_ref()?.view_for_site(site_id)
    }

    /// Returns whether the live Hub view for `site_id` is currently loading.
    pub fn is_loading(&self, site_id: &ChatSiteId) -> bool {
        let _ = *self.revision.read();
        let Some(ctrl) = self.controller.read().clone() else {
            return true;
        };
        ctrl.is_loading(site_id)
    }

    /// Reloads the live Hub view for `site_id`, if created.
    pub fn reload_site(&self, site_id: &ChatSiteId) {
        if let Some(ctrl) = self.controller.peek().clone() {
            ctrl.reload_site(site_id);
        }
    }

    /// Navigates the live Hub view for `site` back to its home URL for a fresh conversation.
    pub fn navigate_home(&self, site: &ChatSite) {
        if let Some(ctrl) = self.controller.peek().clone() {
            ctrl.navigate_home(site);
        }
    }
}

/// Installs [`WebChatViewRegistry`] into Freya context for the current window.
pub fn use_provide_webchat_views(controller: Option<Arc<WebChatController>>) -> WebChatViewRegistry {
    let controller_state = use_state(move || controller);
    let revision_state = use_state(|| 0u64);
    let registry = WebChatViewRegistry {
        controller: controller_state,
        revision: revision_state,
    };
    use_provide_context(move || registry);
    registry
}

/// Retrieves [`WebChatViewRegistry`] if installed in the current Freya tree.
pub fn try_use_webchat_views() -> Option<WebChatViewRegistry> {
    try_consume_context::<WebChatViewRegistry>()
}
