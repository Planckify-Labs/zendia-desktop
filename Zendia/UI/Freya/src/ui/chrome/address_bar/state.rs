/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! View-local state for the floating address bar, command palette (Actions mode), and Site Data Panel.
//!
//! Only view state lives here (open/closed flags, typed query text, highlighted row index, and panel anchor).
//! Result computation, palette entries, search engine settings, and site info all belong to `BrowserCore`.

use crate::ui::chrome::menus::AnchorRect;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::address_bar::AddressBarFilter;
use zendia_browser_core::result_highlight::{HighlightFollower, ResultKey};

/// How long an unsubmitted new-tab floating address bar draft is remembered when reopened.
const NEW_TAB_WAIT_TO_CLEAR: Duration = Duration::from_secs(10);

/// Operating mode of the floating address bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddressBarMode {
    /// Standard address bar searching URLs, default search engine, open tabs, bookmarks, history, and inline actions.
    Normal { new_tab: bool },
    /// Command palette / Zen Actions mode (`Actions` chip active).
    Actions,
    /// Direct URL prompt opened from the palette's `"Download URL..."` (`download.prompt_url`).
    DownloadUrl,
}

impl Default for AddressBarMode {
    fn default() -> Self {
        Self::Normal { new_tab: false }
    }
}

/// View-local context holding floating address bar and site data panel state for one window.
#[derive(Clone, Copy, PartialEq)]
pub struct AddressBarViewState {
    pub open: State<bool>,
    pub mode: State<AddressBarMode>,
    pub filter: State<AddressBarFilter>,
    /// Preserves whether the current floating session was opened for a new tab across Actions mode toggles.
    pub new_tab_session: State<bool>,
    pub query: State<String>,
    pub highlighted: State<Option<usize>>,
    pub open_seq: State<u64>,
    pub input_a11y_id: AccessibilityId,
    /// Where the search field of the empty tab in front is, while there is one with room for the bar. It opens there.
    pub home_field: State<Option<AnchorRect>>,
    /// How tall the open floating bar is with its results, for the empty tab to stay in the middle with it.
    pub bar_height: State<f32>,
    /// Last unsubmitted query typed during a new-tab floating bar session, with close timestamp.
    pub last_new_tab_query: State<Option<(String, Instant)>>,
    pub site_panel_open: State<bool>,
    pub site_panel_anchor: State<AnchorRect>,
    /// The lock and the shield, which open and close the site panel too.
    pub site_panel_lock: State<Option<AnchorRect>>,
    pub site_panel_shield: State<Option<AnchorRect>>,
    /// The address bar's key, which the password prompt grows out of.
    pub password_anchor: State<AnchorRect>,
    /// The address bar's passkey button, which the passkey prompt grows out of.
    pub passkey_anchor: State<AnchorRect>,
    /// The address bar's permission prompt icon, which the permission doorhanger grows out of.
    pub permission_anchor: State<AnchorRect>,
    /// The address bar's "in use" device indicator, which the sharing popover grows out of.
    pub sharing_anchor: State<AnchorRect>,
    /// Whether the address bar's device-sharing popover is currently open.
    pub sharing_popover_open: State<bool>,
    /// The bookmark panel under the site button: the bookmark and whether it was just added.
    pub bookmark_panel: State<Option<(zendia_browser_core::model::BookmarkId, bool)>>,
    /// The base domain the "Removing Cookies and Site Data" confirmation is asking about.
    pub clear_data_confirm: State<Option<String>>,
    /// The identity popup's view while it is open.
    pub identity_popup: State<Option<IdentityView>>,
    /// The address bar's translate button anchor for the full-page translation panel.
    pub translation_anchor: State<AnchorRect>,
    /// Currently open full-page translation panel `(tab_id, auto_opened)`, or `None` when closed.
    pub translation_panel: State<Option<(zendia_browser_core::model::TabId, bool)>>,
}

/// The identity popup's two views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityView {
    Main,
    Security,
}

impl AddressBarViewState {
    /// Opens the floating address bar in normal mode, or toggles it closed if already open for a new tab with the same
    /// filter (matching Zen's `Ctrl+T` toggle behavior).
    pub fn open_floating(&self, new_tab: bool, initial_query: Option<String>, filter: AddressBarFilter) {
        let mut open = self.open;
        let mut mode = self.mode;
        let mut filter_state = self.filter;
        let mut new_tab_session = self.new_tab_session;
        let mut query = self.query;
        let mut highlighted = self.highlighted;
        let mut seq = self.open_seq;
        let mut last_new_tab_query = self.last_new_tab_query;

        let already_open = *open.peek();
        if already_open
            && new_tab
            && (*new_tab_session.peek() || matches!(*mode.peek(), AddressBarMode::Normal { new_tab: true }))
            && matches!(*mode.peek(), AddressBarMode::Normal { .. })
            && *filter_state.peek() == filter
            && initial_query.is_none()
        {
            self.close();
            return;
        }

        self.close_site_panel();
        let text = match initial_query {
            Some(q) => q,
            None if new_tab && filter == AddressBarFilter::All => {
                let remembered = last_new_tab_query
                    .peek()
                    .clone()
                    .filter(|(_, saved_at)| saved_at.elapsed() <= NEW_TAB_WAIT_TO_CLEAR)
                    .map(|(saved, _)| saved);
                if remembered.is_none() {
                    last_new_tab_query.set(None);
                }
                remembered.unwrap_or_default()
            }
            None => String::new(),
        };
        let initial_highlight = if text.trim().is_empty() && filter == AddressBarFilter::All {
            None
        } else {
            Some(0)
        };
        new_tab_session.set(new_tab);
        mode.set(AddressBarMode::Normal { new_tab });
        filter_state.set(filter);
        query.set(text);
        highlighted.set(initial_highlight);
        let next_seq = seq.peek().wrapping_add(1);
        seq.set(next_seq);
        open.set(true);
        self.input_a11y_id.request_focus();
    }

    /// Opens the floating address bar directly in Actions mode (command palette).
    pub fn open_actions(&self, initial_query: Option<String>) {
        let mut open = self.open;
        let mut mode = self.mode;
        let mut new_tab_session = self.new_tab_session;
        let mut query = self.query;
        let mut highlighted = self.highlighted;
        let mut seq = self.open_seq;

        let already_open = *open.peek();
        if already_open && *mode.peek() == AddressBarMode::Actions && initial_query.is_none() {
            self.close();
            return;
        }

        self.close_site_panel();
        let text = initial_query.unwrap_or_default();
        new_tab_session.set(false);
        let mut filter_state = self.filter;
        filter_state.set(AddressBarFilter::All);
        mode.set(AddressBarMode::Actions);
        query.set(text);
        highlighted.set(Some(0));
        let next_seq = seq.peek().wrapping_add(1);
        seq.set(next_seq);
        open.set(true);
        self.input_a11y_id.request_focus();
    }

    /// Opens the floating bar in `"Download URL..."` prompt mode.
    pub fn open_download_url(&self, initial_url: Option<String>) {
        let mut open = self.open;
        let mut mode = self.mode;
        let mut new_tab_session = self.new_tab_session;
        let mut query = self.query;
        let mut highlighted = self.highlighted;
        let mut seq = self.open_seq;

        self.close_site_panel();
        new_tab_session.set(false);
        let mut filter_state = self.filter;
        filter_state.set(AddressBarFilter::All);
        mode.set(AddressBarMode::DownloadUrl);
        query.set(initial_url.unwrap_or_default());
        highlighted.set(None);
        let next_seq = seq.peek().wrapping_add(1);
        seq.set(next_seq);
        open.set(true);
        self.input_a11y_id.request_focus();
    }

    /// Switches an already-open floating address bar into Actions mode (triggered by Tab on an empty query).
    pub fn enter_actions_mode(&self) {
        let mut mode = self.mode;
        let mut highlighted = self.highlighted;
        mode.set(AddressBarMode::Actions);
        highlighted.set(Some(0));
    }

    /// Leaves Actions mode back to normal address bar mode, preserving whether the session was opened for a new tab.
    pub fn exit_actions_mode(&self) {
        let mut mode = self.mode;
        let mut highlighted = self.highlighted;
        let new_tab = *self.new_tab_session.peek();
        mode.set(AddressBarMode::Normal { new_tab });
        highlighted.set(None);
    }

    /// Closes the floating address bar without submitting (preserving any unsubmitted new-tab draft briefly).
    pub fn close(&self) {
        let mut open = self.open;
        let mut highlighted = self.highlighted;
        let mut last_new_tab_query = self.last_new_tab_query;
        if *open.peek() && *self.new_tab_session.peek() && matches!(*self.mode.peek(), AddressBarMode::Normal { .. }) {
            let draft = self.query.peek().clone();
            if !draft.trim().is_empty() {
                last_new_tab_query.set(Some((draft, Instant::now())));
            } else {
                last_new_tab_query.set(None);
            }
        }
        open.set_if_modified(false);
        let mut filter_state = self.filter;
        filter_state.set_if_modified(AddressBarFilter::All);
        highlighted.set(None);
        let mut bar_height = self.bar_height;
        bar_height.set_if_modified(FLOATING_BAR_ROW);
        self.input_a11y_id.request_unfocus();
    }

    /// Closes the floating address bar after submitting a URL, search, or action (clears remembered draft).
    pub fn close_after_submit(&self) {
        let mut last_new_tab_query = self.last_new_tab_query;
        last_new_tab_query.set(None);
        let mut open = self.open;
        let mut filter_state = self.filter;
        filter_state.set_if_modified(AddressBarFilter::All);
        let mut highlighted = self.highlighted;
        open.set_if_modified(false);
        highlighted.set(None);
        let mut bar_height = self.bar_height;
        bar_height.set_if_modified(FLOATING_BAR_ROW);
        self.input_a11y_id.request_unfocus();
    }

    /// Returns whether the floating address bar is currently open.
    pub fn is_open(&self) -> bool {
        *self.open.peek()
    }

    /// Reactively returns whether the floating address bar is currently open for a new-tab session.
    pub fn is_new_tab_open(&self) -> bool {
        *self.open.read() && *self.new_tab_session.read()
    }

    /// Toggles the anchored Site Data Panel popover, updating its anchor when provided.
    pub fn toggle_site_panel(&self, anchor: Option<AnchorRect>) {
        let mut open = self.site_panel_open;
        let next = !*open.peek();
        if next {
            self.close();
            if let Some(rect) = anchor {
                let mut anchor_state = self.site_panel_anchor;
                anchor_state.set(rect);
            }
        }
        open.set(next);
    }

    /// Closes the Site Data Panel popover.
    pub fn close_site_panel(&self) {
        let mut open = self.site_panel_open;
        open.set_if_modified(false);
        let mut sharing = self.sharing_popover_open;
        sharing.set_if_modified(false);
        let mut translation = self.translation_panel;
        translation.set_if_modified(None);
    }

    /// Opens the full-page translation panel for `tab_id` (closing other address-bar popups).
    pub fn open_translation_panel(&self, tab_id: zendia_browser_core::model::TabId, auto_opened: bool) {
        self.close();
        self.close_site_panel();
        self.close_identity_popup();
        self.close_bookmark_panel();
        let mut panel = self.translation_panel;
        panel.set(Some((tab_id, auto_opened)));
    }

    /// Toggles the full-page translation panel for `tab_id`, updating its anchor when provided.
    pub fn toggle_translation_panel(&self, tab_id: zendia_browser_core::model::TabId, anchor: Option<AnchorRect>) {
        if let Some(rect) = anchor {
            let mut anchor_state = self.translation_anchor;
            anchor_state.set(rect);
        }
        let currently_open = self.translation_panel.peek().is_some();
        if currently_open {
            self.close_translation_panel();
        } else {
            self.open_translation_panel(tab_id, false);
        }
    }

    /// Closes the full-page translation panel if open.
    pub fn close_translation_panel(&self) {
        let mut panel = self.translation_panel;
        panel.set_if_modified(None);
    }

    /// Opens the identity popup on its main view, closing the site panel (the fork's security pill).
    pub fn open_identity_popup(&self) {
        self.close_site_panel();
        let mut popup = self.identity_popup;
        popup.set(Some(IdentityView::Main));
    }

    pub fn show_identity_view(&self, view: IdentityView) {
        let mut popup = self.identity_popup;
        if popup.peek().is_some() {
            popup.set(Some(view));
        }
    }

    pub fn close_identity_popup(&self) {
        let mut popup = self.identity_popup;
        popup.set_if_modified(None);
    }

    /// Opens the bookmark panel on `bookmark_id` (closing the site panel, as the fork's star does).
    pub fn open_bookmark_panel(&self, bookmark_id: zendia_browser_core::model::BookmarkId, is_new: bool) {
        self.close_site_panel();
        let mut panel = self.bookmark_panel;
        panel.set(Some((bookmark_id, is_new)));
    }

    pub fn close_bookmark_panel(&self) {
        let mut panel = self.bookmark_panel;
        panel.set_if_modified(None);
    }

    /// Returns whether either the floating address bar, site panel, or translation panel is open.
    #[allow(dead_code)]
    pub fn has_open_overlay(&self) -> bool {
        *self.open.peek() || *self.site_panel_open.peek() || self.translation_panel.peek().is_some()
    }
}

/// Installs [`AddressBarViewState`] into Freya context for the current window.
pub fn use_provide_address_bar_state() -> AddressBarViewState {
    let open = use_state(|| false);
    let mode = use_state(AddressBarMode::default);
    let filter = use_state(AddressBarFilter::default);
    let new_tab_session = use_state(|| false);
    let query = use_state(String::new);
    let highlighted = use_state(|| None::<usize>);
    let open_seq = use_state(|| 0u64);
    let input_a11y_id = use_hook(AccessibilityId::new_unique);
    let home_field = use_state(|| None::<AnchorRect>);
    let bar_height = use_state(|| FLOATING_BAR_ROW);
    let last_new_tab_query = use_state(|| None::<(String, Instant)>);
    let site_panel_open = use_state(|| false);
    let bookmark_panel = use_state(|| None);
    let clear_data_confirm = use_state(|| None);
    let identity_popup = use_state(|| None);
    let site_panel_lock = use_state(|| None);
    let site_panel_shield = use_state(|| None);
    let site_panel_anchor = use_state(|| AnchorRect {
        x: 152.0,
        y: 44.0,
        width: 24.0,
        height: 24.0,
    });

    let password_anchor = use_state(|| AnchorRect {
        x: 152.0,
        y: 44.0,
        width: 24.0,
        height: 24.0,
    });

    let passkey_anchor = use_state(|| AnchorRect {
        x: 152.0,
        y: 44.0,
        width: 24.0,
        height: 24.0,
    });

    let permission_anchor = use_state(|| AnchorRect {
        x: 152.0,
        y: 44.0,
        width: 24.0,
        height: 24.0,
    });

    let sharing_anchor = use_state(|| AnchorRect {
        x: 152.0,
        y: 44.0,
        width: 24.0,
        height: 24.0,
    });

    let sharing_popover_open = use_state(|| false);
    let translation_anchor = use_state(|| AnchorRect {
        x: 320.0,
        y: 44.0,
        width: 28.0,
        height: 24.0,
    });
    let translation_panel = use_state(|| None::<(zendia_browser_core::model::TabId, bool)>);

    use_provide_context(|| AddressBarViewState {
        open,
        mode,
        filter,
        new_tab_session,
        query,
        highlighted,
        open_seq,
        input_a11y_id,
        home_field,
        bar_height,
        last_new_tab_query,
        site_panel_open,
        site_panel_anchor,
        site_panel_lock,
        site_panel_shield,
        password_anchor,
        passkey_anchor,
        permission_anchor,
        sharing_anchor,
        sharing_popover_open,
        bookmark_panel,
        clear_data_confirm,
        identity_popup,
        translation_anchor,
        translation_panel,
    })
}

/// Consumes the window's [`AddressBarViewState`] from Freya context.
pub fn use_address_bar_state() -> AddressBarViewState {
    use_consume::<AddressBarViewState>()
}

/// Consumes [`AddressBarViewState`] if a provider is installed in this window.
pub fn try_use_address_bar_state() -> Option<AddressBarViewState> {
    try_consume_context::<AddressBarViewState>()
}

/// The highlight of a list whose results can change on their own: it stays on the result the user chose. `S` is what the
/// list is for, as in [`HighlightFollower`].
pub struct FollowedHighlight<S: 'static> {
    follower: State<HighlightFollower<S>>,
    row: State<Option<usize>>,
}

impl<S> Clone for FollowedHighlight<S> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<S> Copy for FollowedHighlight<S> {}

/// Keeps the highlighted row in `row`.
pub fn use_followed_highlight<S: PartialEq + 'static>(row: State<Option<usize>>) -> FollowedHighlight<S> {
    let follower = use_state(HighlightFollower::default);
    FollowedHighlight { follower, row }
}

impl<S: PartialEq + 'static> FollowedHighlight<S> {
    /// Returns the row to highlight in the list about to be shown. `default` is the row while the user chose none.
    pub fn show(mut self, scope: S, rows: Vec<ResultKey>, default: Option<usize>) -> Option<usize> {
        let current = *self.row.peek();
        let next = self.follower.write().show(scope, rows, default, current);
        self.row.set_if_modified(next);
        *self.row.read()
    }

    pub fn choose(mut self, row: Option<usize>) {
        self.follower.write().choose(row);
        self.row.set_if_modified(row);
    }

    pub fn row(self) -> Option<usize> {
        *self.row.peek()
    }
}

/// Steps a highlight cursor across `count` rows by `delta` (`+1` or `-1`), wrapping around.
pub fn step_highlight(current: Option<usize>, count: usize, delta: isize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match current {
        Some(idx) => Some(((idx as isize + delta).rem_euclid(count as isize)) as usize),
        None => {
            if delta >= 0 {
                Some(0)
            } else {
                Some(count - 1)
            }
        }
    }
}

/// Computes the horizontal width and vertical top offset of the floating address bar matching Zen's formulas.
pub fn compute_floating_bar_geometry(window_width: f32, window_height: f32) -> (f32, f32) {
    const FLOATING_URLBAR_MIN_HEIGHT: f32 = 333.0;
    const FLOATING_URLBAR_MAX_WIDTH: f32 = 750.0;
    let width = (window_width / 1.5)
        .min(FLOATING_URLBAR_MAX_WIDTH)
        .min((window_width - 32.0).max(280.0))
        .max(280.0);
    let top = ((window_height - FLOATING_URLBAR_MIN_HEIGHT) * 0.5).clamp(48.0, (window_height - 120.0).max(48.0));
    (width, top)
}

/// The height of the floating bar's first row.
pub const FLOATING_BAR_ROW: f32 = 62.0;
/// The most the floating bar's results take under that row, with the line over them.
pub const FLOATING_BAR_RESULTS: f32 = 341.0;

/// How wide the floating bar is and where it starts when it opens in the place of the empty tab's search `field`.
pub fn floating_bar_over_field(field: AnchorRect) -> (f32, f32, f32) {
    (field.width, field.x, field.y + (field.height - FLOATING_BAR_ROW) / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_opens_over_the_empty_tabs_field() {
        let field = AnchorRect {
            x: 300.0,
            y: 420.0,
            width: 580.0,
            height: 56.0,
        };
        assert_eq!(floating_bar_over_field(field), (580.0, 300.0, 417.0));
    }

    #[test]
    fn steps_highlight_with_wrap_around() {
        assert_eq!(step_highlight(None, 0, 1), None);
        assert_eq!(step_highlight(None, 4, 1), Some(0));
        assert_eq!(step_highlight(None, 4, -1), Some(3));
        assert_eq!(step_highlight(Some(0), 4, -1), Some(3));
        assert_eq!(step_highlight(Some(3), 4, 1), Some(0));
        assert_eq!(step_highlight(Some(1), 4, 1), Some(2));
    }

    #[test]
    fn computes_zen_floating_bar_geometry() {
        let (w, top) = compute_floating_bar_geometry(1600.0, 1000.0);
        assert_eq!(w, 750.0);
        assert!((top - 333.5).abs() < 1.0);

        let (narrow_w, _) = compute_floating_bar_geometry(600.0, 800.0);
        assert_eq!(narrow_w, 400.0);
    }
}
