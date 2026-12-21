/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Pure windowing helpers for virtualized scrollable lists and grids.
//!
//! Only rows intersecting `[scroll_top - overscan, scroll_top + viewport + overscan]` are mounted, while top and
//! bottom spacer elements preserve the full scrollable content height for scrollbars and `scroll_item_into_view`.
//!
//! **Layout rule**: Never place `top_spacer` and `bottom_spacer` as direct siblings inside a container whose
//! `.spacing(gap)` is non-zero, because Freya adds extra gap pixels above and below the rendered slice. Instead,
//! put `top_spacer`, the inner `rect().width(Size::fill()).spacing(gap).children(...)`, and `bottom_spacer` inside
//! a zero-spacing outer `rect()`.

use std::ops::Range;

/// Default vertical overscan in logical pixels (large enough to cover smooth-damp wheel scroll glides without blank
/// flashes).
pub const DEFAULT_OVERSCAN_PX: f32 = 320.0;

/// Visible index range and spacer heights for a virtualized list.
#[derive(Clone, Debug, PartialEq)]
pub struct VirtualWindow {
    pub range: Range<usize>,
    pub top_spacer: f32,
    pub bottom_spacer: f32,
    pub total_height: f32,
}

impl VirtualWindow {
    fn empty() -> Self {
        Self {
            range: 0..0,
            top_spacer: 0.0,
            bottom_spacer: 0.0,
            total_height: 0.0,
        }
    }
}

/// Computes the visible slice and spacer heights for a uniform-height list with `gap` between adjacent items.
///
/// Invariant for `len > 0`:
/// `top_spacer + ((range.len() - 1) * (item_height + gap) + item_height) + bottom_spacer == total_height`.
pub fn compute_fixed_window(
    len: usize,
    item_height: f32,
    gap: f32,
    scroll_y: i32,
    viewport_height: f32,
    overscan_px: f32,
) -> VirtualWindow {
    if len == 0 {
        return VirtualWindow::empty();
    }
    let item_height = item_height.max(0.0);
    let gap = gap.max(0.0);
    let pitch = (item_height + gap).max(1.0);
    let total_height = len.saturating_sub(1) as f32 * pitch + item_height;
    let scroll_top = (-scroll_y).max(0) as f32;
    let overscan = overscan_px.max(0.0);
    let win_top = (scroll_top - overscan).max(0.0);
    let win_bottom = scroll_top + viewport_height.max(item_height) + overscan;

    let start = ((win_top / pitch).floor().max(0.0) as usize).min(len.saturating_sub(1));
    let raw_end = ((win_bottom + gap) / pitch).ceil().max(0.0) as usize;
    let end = raw_end.clamp(start + 1, len);

    let top_spacer = start as f32 * pitch;
    let rendered_bottom = (end - 1) as f32 * pitch + item_height;
    let bottom_spacer = (total_height - rendered_bottom).max(0.0);

    VirtualWindow {
        range: start..end,
        top_spacer,
        bottom_spacer,
        total_height,
    }
}

/// Builds prefix sums of item heights (`len + 1` elements, with `prefix[0] == 0.0` and `prefix[len] == total_height`).
pub fn build_prefix_tops(heights: impl IntoIterator<Item = f32>) -> Vec<f32> {
    let mut prefix = Vec::new();
    prefix.push(0.0);
    let mut acc = 0.0f32;
    for h in heights {
        acc += h.max(0.0);
        prefix.push(acc);
    }
    prefix
}

/// Computes the visible slice and spacer heights for a variable-height list described by [`build_prefix_tops`].
///
/// Each item's height in `prefix_tops` should already include any spacing/gap owned by that item; the outer container
/// must use zero spacing.
pub fn compute_variable_window(
    prefix_tops: &[f32],
    scroll_y: i32,
    viewport_height: f32,
    overscan_px: f32,
) -> VirtualWindow {
    let len = prefix_tops.len().saturating_sub(1);
    if len == 0 {
        return VirtualWindow::empty();
    }
    let total_height = *prefix_tops.last().unwrap_or(&0.0);
    let scroll_top = (-scroll_y).max(0) as f32;
    let overscan = overscan_px.max(0.0);
    let win_top = (scroll_top - overscan).max(0.0);
    let win_bottom = scroll_top + viewport_height.max(1.0) + overscan;

    let start = prefix_tops[1..]
        .partition_point(|&bottom| bottom <= win_top)
        .min(len.saturating_sub(1));
    let end = prefix_tops[..len]
        .partition_point(|&top| top < win_bottom)
        .clamp(start + 1, len);

    let top_spacer = prefix_tops[start];
    let bottom_spacer = (total_height - prefix_tops[end]).max(0.0);

    VirtualWindow {
        range: start..end,
        top_spacer,
        bottom_spacer,
        total_height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-2, "expected {a} ≈ {b}");
    }

    #[test]
    fn fixed_window_handles_empty_and_single_item() {
        let empty = compute_fixed_window(0, 44.0, 2.0, 0, 300.0, 100.0);
        assert_eq!(empty.range, 0..0);
        assert_eq!(empty.top_spacer, 0.0);
        assert_eq!(empty.bottom_spacer, 0.0);
        assert_eq!(empty.total_height, 0.0);

        let single = compute_fixed_window(1, 44.0, 2.0, 0, 300.0, 100.0);
        assert_eq!(single.range, 0..1);
        assert_eq!(single.top_spacer, 0.0);
        assert_eq!(single.bottom_spacer, 0.0);
        assert_close(single.total_height, 44.0);
    }

    #[test]
    fn fixed_window_preserves_total_height_at_top_middle_and_bottom() {
        let len = 500;
        let item_h = 52.0;
        let gap = 2.0;
        let pitch = item_h + gap;
        let expected_total = (len - 1) as f32 * pitch + item_h;

        for scroll_y in [0, -1200, -13_500, -((expected_total - 480.0) as i32), -999_999] {
            let win = compute_fixed_window(len, item_h, gap, scroll_y, 480.0, 200.0);
            assert!(!win.range.is_empty());
            assert!(win.range.end <= len);
            let slice_len = win.range.len();
            let slice_h = (slice_len - 1) as f32 * pitch + item_h;
            assert_close(win.total_height, expected_total);
            assert_close(win.top_spacer + slice_h + win.bottom_spacer, expected_total);
        }

        let top = compute_fixed_window(len, item_h, gap, 0, 480.0, 200.0);
        assert_eq!(top.range.start, 0);
        assert_eq!(top.top_spacer, 0.0);
        assert!(top.range.len() < 20);

        let bottom = compute_fixed_window(len, item_h, gap, -((expected_total - 480.0) as i32), 480.0, 200.0);
        assert_eq!(bottom.range.end, len);
        assert_eq!(bottom.bottom_spacer, 0.0);
        assert!(bottom.range.len() < 20);
    }

    #[test]
    fn variable_window_handles_empty_single_and_preserves_total_height() {
        let empty = compute_variable_window(&build_prefix_tops([]), 0, 300.0, 100.0);
        assert_eq!(empty.range, 0..0);
        assert_eq!(empty.total_height, 0.0);

        let single = compute_variable_window(&build_prefix_tops([44.0]), 0, 300.0, 100.0);
        assert_eq!(single.range, 0..1);
        assert_close(single.total_height, 44.0);
        assert_eq!(single.top_spacer, 0.0);
        assert_eq!(single.bottom_spacer, 0.0);

        let heights: Vec<f32> = (0..300)
            .map(|i| if i % 10 == 0 { 31.0 } else { 56.0 })
            .collect();
        let prefix = build_prefix_tops(heights.iter().copied());
        let expected_total = heights.iter().sum::<f32>();

        for scroll_y in [0, -800, -7_500, -((expected_total - 400.0) as i32), -999_999] {
            let win = compute_variable_window(&prefix, scroll_y, 400.0, 150.0);
            assert!(!win.range.is_empty());
            assert!(win.range.end <= heights.len());
            let slice_h: f32 = heights[win.range.clone()].iter().sum();
            assert_close(win.total_height, expected_total);
            assert_close(win.top_spacer + slice_h + win.bottom_spacer, expected_total);
        }

        let top = compute_variable_window(&prefix, 0, 400.0, 150.0);
        assert_eq!(top.range.start, 0);
        assert!(top.range.end < 20);

        let mid = compute_variable_window(&prefix, -7_500, 400.0, 150.0);
        assert!(mid.range.start > 50);
        assert!(mid.range.end < 250);

        let bottom = compute_variable_window(&prefix, -((expected_total - 400.0) as i32), 400.0, 150.0);
        assert_eq!(bottom.range.end, heights.len());
        assert_eq!(bottom.bottom_spacer, 0.0);
    }
}
