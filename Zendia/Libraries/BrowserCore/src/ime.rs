/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Input Method Editor (IME) state for CJK and dead-key composition inside web pages.
//!
//! Mirrors Ladybird's `WebView::ViewImplementation::InputMethodState` and tracks active
//! preedit composition per focused tab so keymaps (such as Vim mode) do not steal keys
//! while an IME is composing, and candidate windows are placed at the page's caret rect.

use crate::model::TabId;

/// Caret rectangle reported by the engine in view-local device pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImeCaretRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Snapshot of a view's editable-field IME state from `Hub::ViewState::input_method_state`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageImeState {
    /// Whether an editable element (input, textarea, contenteditable) is currently focused in the page.
    pub is_enabled: bool,
    pub cursor_position: i32,
    pub anchor_position: i32,
    pub text_before_cursor: String,
    pub text_after_cursor: String,
    /// Caret bounding box in view-local device pixels, if the engine knows it.
    pub caret_rect: Option<ImeCaretRect>,
}

/// Logical window rectangle `(x, y, width, height)` handed to winit's `set_ime_cursor_area`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImeCandidateRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Computes the IME candidate-window anchor rectangle in logical window coordinates from a
/// `PageSurface`'s logical origin `(surface_x, surface_y)`, its `device_pixel_ratio`, and the
/// engine's view-local device-pixel `caret_rect`.
///
/// Matches Ladybird Qt's `input_method_rect_for_caret` (`UI/Qt/InputMethodUtils.cpp`): divides
/// device pixels by `device_pixel_ratio`, offsets by the surface origin, and clamps width and
/// height to at least `1.0` logical pixel so XIM/IBus/Wayland input methods never reject a
/// zero-width caret box.
pub fn compute_candidate_rect(
    surface_origin_logical: (f64, f64),
    surface_size_logical: (f64, f64),
    caret_rect_device: Option<ImeCaretRect>,
    device_pixel_ratio: f64,
) -> ImeCandidateRect {
    let dpr = if device_pixel_ratio.is_finite() && device_pixel_ratio > 0.05 {
        device_pixel_ratio
    } else {
        1.0
    };
    let (ox, oy) = surface_origin_logical;
    match caret_rect_device {
        Some(rect) => {
            let local_x = (rect.x as f64) / dpr;
            let local_y = (rect.y as f64) / dpr;
            let width = ((rect.width as f64) / dpr).max(1.0);
            let height = ((rect.height as f64) / dpr).max(1.0);
            // Clamp inside the visible surface bounds so scrolled-off carets keep the candidate window on screen.
            let max_x = surface_size_logical.0.max(0.0);
            let max_y = surface_size_logical.1.max(0.0);
            let clamped_x = local_x.clamp(0.0, max_x);
            let clamped_y = local_y.clamp(0.0, max_y);
            ImeCandidateRect {
                x: ox + clamped_x,
                y: oy + clamped_y,
                width,
                height,
            }
        }
        None => ImeCandidateRect {
            x: ox,
            y: oy,
            width: 1.0,
            height: 20.0,
        },
    }
}

/// Core-owned composition tracking for the active page IME session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeCompositionState {
    /// Tab whose web page is actively composing marked text, if any.
    pub tab_id: Option<TabId>,
    /// True while a non-empty preedit string is active in the page.
    pub is_composing: bool,
    /// Current unmarked/preedit text shown in the page.
    pub preedit_text: String,
    /// Optional UTF-8 byte selection range `(start, end)` within `preedit_text`.
    pub preedit_cursor: Option<(usize, usize)>,
}

impl ImeCompositionState {
    pub fn set_preedit(&mut self, tab_id: TabId, text: String, cursor: Option<(usize, usize)>) {
        if text.is_empty() {
            self.clear();
        } else {
            self.tab_id = Some(tab_id);
            self.is_composing = true;
            self.preedit_text = text;
            self.preedit_cursor = cursor;
        }
    }

    pub fn clear(&mut self) {
        self.tab_id = None;
        self.is_composing = false;
        self.preedit_text.clear();
        self.preedit_cursor = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_rect_scales_by_dpr_and_adds_surface_origin() {
        let rect = compute_candidate_rect(
            (260.0, 48.0),
            (1140.0, 852.0),
            Some(ImeCaretRect {
                x: 200,
                y: 300,
                width: 0,
                height: 36,
            }),
            2.0,
        );
        assert!((rect.x - 360.0).abs() < 1e-6);
        assert!((rect.y - 198.0).abs() < 1e-6);
        assert!((rect.width - 1.0).abs() < 1e-6);
        assert!((rect.height - 18.0).abs() < 1e-6);
    }

    #[test]
    fn candidate_rect_clamps_to_surface_and_handles_missing_caret() {
        let clamped = compute_candidate_rect(
            (100.0, 40.0),
            (800.0, 600.0),
            Some(ImeCaretRect {
                x: -50,
                y: 2000,
                width: 2,
                height: 20,
            }),
            1.0,
        );
        assert!((clamped.x - 100.0).abs() < 1e-6);
        assert!((clamped.y - 640.0).abs() < 1e-6);

        let fallback = compute_candidate_rect((100.0, 40.0), (800.0, 600.0), None, 1.0);
        assert!((fallback.x - 100.0).abs() < 1e-6);
        assert!((fallback.y - 40.0).abs() < 1e-6);
        assert!((fallback.width - 1.0).abs() < 1e-6);
        assert!((fallback.height - 20.0).abs() < 1e-6);
    }

    #[test]
    fn composition_state_tracks_preedit_and_clears_on_empty() {
        let mut state = ImeCompositionState::default();
        assert!(!state.is_composing);

        state.set_preedit(TabId(7), "にほん".to_string(), Some((0, 9)));
        assert!(state.is_composing);
        assert_eq!(state.tab_id, Some(TabId(7)));
        assert_eq!(state.preedit_text, "にほん");

        state.set_preedit(TabId(7), String::new(), None);
        assert!(!state.is_composing);
        assert_eq!(state.tab_id, None);
        assert!(state.preedit_text.is_empty());
    }
}
