/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Download Details Popover (`DownloadDetailsLayer`): which download it is open on and where it stands. What it shows
//! is `details_card` (`torrent_details` for a torrent).

use crate::ui::chrome::menus::AnchorRect;
use crate::ui::core_view::use_core;
use crate::ui::downloads::details_card::DownloadDetailsCard;
use crate::ui::downloads::sheet::use_takes_keys;
use crate::ui::kit::{PopupPresence, clamp_popup_origin, max_popup_height, use_last_some};
use crate::ui::theme::POPUP_OVERLAY_LEVEL;
use freya::prelude::*;
use std::collections::HashMap;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::current_unix_seconds;
use zendia_browser_core::events::ViewRequest;
use zendia_browser_core::model::DownloadId;

/// Width of the floating Download Details Popover.
pub const DETAILS_POPOVER_WIDTH: f32 = 432.0;

/// Window-scoped reactive state for the Download Details Popover.
#[derive(Clone, Copy, PartialEq)]
pub struct DownloadDetailsViewState {
    pub open_id: State<Option<DownloadId>>,
    pub open_seq: State<u64>,
    pub row_anchors: State<HashMap<DownloadId, AnchorRect>>,
}

impl DownloadDetailsViewState {
    /// Opens (or retargets) the popover on `download_id`.
    pub fn open(&self, download_id: DownloadId) {
        let mut open_id = self.open_id;
        let mut seq = self.open_seq;
        let next_seq = seq.peek().wrapping_add(1);
        seq.set(next_seq);
        open_id.set_if_modified(Some(download_id));
    }

    /// Toggles the popover for `download_id`.
    pub fn toggle(&self, download_id: DownloadId) {
        if *self.open_id.peek() == Some(download_id) {
            self.close();
        } else {
            self.open(download_id);
        }
    }

    /// Closes the popover if open.
    pub fn close(&self) {
        let mut open_id = self.open_id;
        open_id.set_if_modified(None);
    }

    /// Returns whether the popover is currently open.
    pub fn is_open(&self) -> bool {
        self.open_id.peek().is_some()
    }

    /// Records the screen-space [`AnchorRect`] of a `DownloadRow` so the popover anchors cleanly beside it.
    pub fn record_row_anchor(&self, download_id: DownloadId, anchor: AnchorRect) {
        let mut map = self.row_anchors;
        let needs_update = match map.peek().get(&download_id) {
            Some(prev) => {
                (prev.x - anchor.x).abs() > 1.0
                    || (prev.y - anchor.y).abs() > 1.0
                    || (prev.width - anchor.width).abs() > 1.0
                    || (prev.height - anchor.height).abs() > 1.0
            }
            None => true,
        };
        if needs_update {
            map.write().insert(download_id, anchor);
        }
    }

    /// Applies `ViewRequest::OpenDownloadDetails` and `ViewRequest::CloseDownloadDetails`.
    pub fn handle_view_request(&self, request: &ViewRequest) {
        match request {
            ViewRequest::OpenDownloadDetails { download_id } => self.open(*download_id),
            ViewRequest::CloseDownloadDetails => self.close(),
            _ => {}
        }
    }
}

/// Installs [`DownloadDetailsViewState`] in Freya context for the current window.
pub fn use_provide_download_details_state() -> DownloadDetailsViewState {
    let open_id = use_state(|| None::<DownloadId>);
    let open_seq = use_state(|| 0u64);
    let row_anchors = use_state(HashMap::<DownloadId, AnchorRect>::new);
    use_provide_context(|| DownloadDetailsViewState {
        open_id,
        open_seq,
        row_anchors,
    })
}

/// Reads [`DownloadDetailsViewState`] if installed in this window.
pub fn try_use_download_details_state() -> Option<DownloadDetailsViewState> {
    try_consume_context::<DownloadDetailsViewState>()
}

/// Computes the top-left origin for the Download Details Popover beside `anchor` (preferring the open space to the
/// right of the Library panel, flipping left when anchored on the right edge, and clamping inside `window_size`).
pub fn compute_details_popover_origin(
    anchor: Option<AnchorRect>,
    popup_size: (f32, f32),
    window_size: (f32, f32),
) -> (f32, f32) {
    let margin = 14.0;
    let gap = 14.0;
    if let Some(a) = anchor.filter(|r| r.width > 1.0 && r.height > 1.0) {
        let right_x = a.x + a.width + gap;
        let left_x = a.x - popup_size.0 - gap;
        let desired_x = if right_x + popup_size.0 + margin <= window_size.0 {
            right_x
        } else if left_x >= margin {
            left_x
        } else {
            right_x
        };
        let desired_y = (a.y - 16.0).max(margin);
        clamp_popup_origin((desired_x, desired_y), popup_size, window_size, margin)
    } else {
        // Fallback before first layout measurement: sit immediately to the right of the Library Downloads panel.
        let fallback_x = (window_size.0 * 0.56).clamp(380.0, (window_size.0 - popup_size.0 - margin).max(margin));
        clamp_popup_origin((fallback_x, 128.0), popup_size, window_size, margin)
    }
}

/// Root overlay mounting the Download Details Popover at [`POPUP_OVERLAY_LEVEL`].
#[derive(Clone, PartialEq)]
pub struct DownloadDetailsLayer;

impl Component for DownloadDetailsLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let details_state = try_use_download_details_state();
        let mut measured_height = use_state(|| 500.0f32);
        let mut now_tick = use_state(current_unix_seconds);
        let mut tick_gen = use_state(|| 0u64);
        let mut opened_at = use_state(|| (0u64, None::<AnchorRect>));

        let open_id = details_state.and_then(|s| *s.open_id.read());
        let open_seq = details_state.map(|s| *s.open_seq.read()).unwrap_or(0);
        let current_download = open_id.and_then(|id| {
            core.read_slices(crate::ui::core_view::SliceMask::DOWNLOADS)
                .downloads
                .iter()
                .find(|d| d.id == id)
                .cloned()
        });
        let is_open = current_download.is_some();
        use_takes_keys(is_open);

        // Run the 1-second countdown clock ONLY while the popover is actually open (0 idle wakeups while closed).
        use_side_effect_with_deps(&is_open, move |&open| {
            let next_gen = tick_gen.peek().wrapping_add(1);
            tick_gen.set(next_gen);
            if !open {
                return;
            }
            now_tick.set(current_unix_seconds());
            spawn(async move {
                loop {
                    timer(Duration::from_secs(1)).await;
                    if *tick_gen.peek() != next_gen || !details_state.is_some_and(|ds| ds.is_open()) {
                        break;
                    }
                    now_tick.set(current_unix_seconds());
                }
            });
        });

        let cached_download = use_last_some(&current_download);

        let Some(download) = cached_download else {
            return rect().into_element();
        };

        // It stays where it opened: what is done in it can move its row to the top of the list.
        let row_now = details_state.and_then(|s| s.row_anchors.read().get(&download.id).copied());
        if opened_at.peek().0 != open_seq || opened_at.peek().1.is_none() {
            opened_at.set_if_modified((open_seq, row_now));
        }
        let anchor = opened_at.read().1;
        let win_size = *Platform::get().current_window().root_size.read();
        let win_tuple = (win_size.width.max(640.0), win_size.height.max(480.0));
        let max_h = max_popup_height(win_tuple.1, 18.0, 720.0);
        let effective_h = measured_height.read().min(max_h);
        let origin = compute_details_popover_origin(anchor, (DETAILS_POPOVER_WIDTH, effective_h), win_tuple);

        let backdrop_core = core.clone();
        let esc_core = core.clone();
        let now_unix = *now_tick.read();

        PopupPresence::anchored(is_open, origin)
            .open_seq(open_seq)
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .on_backdrop_mouse_down(move |_| {
                if let Some(ds) = details_state {
                    ds.close();
                }
                backdrop_core.invoke_or_log(Command::DownloadCloseDetails);
            })
            .on_escape(move |_| {
                if let Some(ds) = details_state {
                    ds.close();
                }
                esc_core.invoke_or_log(Command::DownloadCloseDetails);
            })
            .child(
                rect()
                    .on_sized(move |e: Event<SizedEventData>| {
                        let h = e.area.height();
                        if h > 40.0 && (*measured_height.peek() - h).abs() > 2.0 {
                            measured_height.set(h);
                        }
                    })
                    .child(if download.kind == zendia_browser_core::model::DownloadKind::Torrent {
                        let close_core = core.clone();
                        super::torrent_details::TorrentDetailsCard {
                            download,
                            max_height: max_h,
                            on_close: EventHandler::new(move |_| {
                                if let Some(ds) = details_state {
                                    ds.close();
                                }
                                close_core.invoke_or_log(Command::DownloadCloseDetails);
                            }),
                        }
                        .into_element()
                    } else {
                        DownloadDetailsCard {
                            download,
                            now_unix,
                            max_height: max_h,
                        }
                        .into_element()
                    }),
            )
            .into_element()
    }
}
