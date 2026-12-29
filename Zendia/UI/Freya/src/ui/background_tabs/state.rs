/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Window-local Freya view state for the floating Liquid Glass Background Tabs overlay.

use freya::prelude::*;
use std::collections::HashSet;
use zendia_browser_core::background_tabs::BackgroundTabsScope;
use zendia_browser_core::model::TabId;

/// Default expanded width of the separated floating Liquid Glass cards column.
pub const BG_RAIL_DEFAULT_WIDTH: f32 = 282.0;
/// Minimum user-resized width of the floating cards column.
pub const BG_RAIL_MIN_WIDTH: f32 = 240.0;
/// Maximum user-resized width of the floating cards column.
pub const BG_RAIL_MAX_WIDTH: f32 = 384.0;

/// Window-scoped reactive UI state for the floating Background Tabs overlay.
#[derive(Clone, Copy, PartialEq)]
pub struct BackgroundTabsViewState {
    pub open: State<bool>,
    pub selected_tab: State<Option<TabId>>,
    pub collapsed_groups: State<HashSet<u64>>,
    pub rail_collapsed: State<bool>,
    pub rail_width: State<f32>,
    pub url_bar_text: State<String>,
    pub url_bar_editing: State<bool>,
    pub empty_url_input: State<String>,
    pub open_seq: State<u64>,
    pub url_bar_select_seq: State<u64>,
    pub overlay_a11y_id: AccessibilityId,
    pub url_bar_a11y_id: AccessibilityId,
    pub empty_input_a11y_id: AccessibilityId,
}

impl BackgroundTabsViewState {
    pub fn is_open(&self) -> bool {
        *self.open.peek()
    }

    pub fn toggle(&self) {
        if *self.open.peek() {
            self.close();
        } else {
            self.open(None, None, false);
        }
    }

    pub fn open(&self, select_tab: Option<TabId>, _scope: Option<BackgroundTabsScope>, collapse_rail: bool) {
        let mut open = self.open;
        let mut selected = self.selected_tab;
        let mut rail_collapsed = self.rail_collapsed;
        let mut url_editing = self.url_bar_editing;
        let mut seq = self.open_seq;

        if let Some(tid) = select_tab {
            selected.set_if_modified(Some(tid));
        }
        if collapse_rail {
            rail_collapsed.set_if_modified(true);
        }
        url_editing.set_if_modified(false);
        let was_open = *open.peek();
        open.set_if_modified(true);
        if !was_open {
            let next = seq.peek().wrapping_add(1);
            seq.set(next);
            self.overlay_a11y_id.request_focus();
        }
    }

    pub fn close(&self) {
        let mut open = self.open;
        let mut url_editing = self.url_bar_editing;
        open.set_if_modified(false);
        url_editing.set_if_modified(false);
        self.overlay_a11y_id.request_unfocus();
    }

    pub fn select(&self, tab_id: Option<TabId>) {
        let mut selected = self.selected_tab;
        let mut url_editing = self.url_bar_editing;
        selected.set_if_modified(tab_id);
        url_editing.set_if_modified(false);
    }

    pub fn toggle_rail(&self) {
        let mut collapsed = self.rail_collapsed;
        let next = !*collapsed.peek();
        collapsed.set(next);
    }

    pub fn toggle_group(&self, conversation_id: u64) {
        let mut collapsed = self.collapsed_groups;
        let mut next = collapsed.peek().clone();
        if !next.remove(&conversation_id) {
            next.insert(conversation_id);
        }
        collapsed.set(next);
    }

    pub fn focus_url_bar(&self) {
        let mut editing = self.url_bar_editing;
        let mut seq = self.url_bar_select_seq;
        editing.set_if_modified(true);
        let next = seq.peek().wrapping_add(1);
        seq.set(next);
        self.url_bar_a11y_id.request_focus();
    }

    pub fn focus_empty_input(&self) {
        self.empty_input_a11y_id.request_focus();
    }

    pub fn set_rail_width(&self, width: f32) {
        let mut w = self.rail_width;
        w.set_if_modified(width.clamp(BG_RAIL_MIN_WIDTH, BG_RAIL_MAX_WIDTH));
    }
}

/// Installs [`BackgroundTabsViewState`] into Freya context for the current window.
pub fn use_provide_background_tabs_state() -> BackgroundTabsViewState {
    let open = use_state(|| false);
    let selected_tab = use_state(|| None::<TabId>);
    let collapsed_groups = use_state(HashSet::<u64>::new);
    let rail_collapsed = use_state(|| false);
    let rail_width = use_state(|| BG_RAIL_DEFAULT_WIDTH);
    let url_bar_text = use_state(String::new);
    let url_bar_editing = use_state(|| false);
    let empty_url_input = use_state(String::new);
    let open_seq = use_state(|| 0u64);
    let url_bar_select_seq = use_state(|| 0u64);
    let overlay_a11y_id = use_hook(AccessibilityId::new_unique);
    let url_bar_a11y_id = use_hook(AccessibilityId::new_unique);
    let empty_input_a11y_id = use_hook(AccessibilityId::new_unique);

    use_provide_context(|| BackgroundTabsViewState {
        open,
        selected_tab,
        collapsed_groups,
        rail_collapsed,
        rail_width,
        url_bar_text,
        url_bar_editing,
        empty_url_input,
        open_seq,
        url_bar_select_seq,
        overlay_a11y_id,
        url_bar_a11y_id,
        empty_input_a11y_id,
    })
}

/// Consumes [`BackgroundTabsViewState`] from Freya context.
pub fn use_background_tabs_state() -> BackgroundTabsViewState {
    use_consume::<BackgroundTabsViewState>()
}

/// Consumes [`BackgroundTabsViewState`] if installed in this window.
pub fn try_use_background_tabs_state() -> Option<BackgroundTabsViewState> {
    try_consume_context::<BackgroundTabsViewState>()
}
