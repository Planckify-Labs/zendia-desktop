/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Corners that nest: Apple's three kinds of shape (WWDC25 356) and the desktop's density rules.
//!
//! - **Fixed**: a radius of its own.
//! - **Capsule**: half its height.
//! - **Concentric**: its container's radius less the space between them, so the two curves run side by side. Corners
//!   that look pinched (too round inside) or flared (too square) are corners that don't nest.
//!
//! On a desktop the outermost container is the window: provide its radius with [`use_provide_glass_corners`], and
//! glass inside (and glass inside that glass) can take [`Corners::Concentric`].

use freya::prelude::*;

/// How a piece of glass's corners are set.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Corners {
    /// A radius of its own, px.
    Fixed(f32),
    /// Half its shorter side.
    Capsule,
    /// Its container's radius less `inset`, the space between their edges (its container's padding when `None`),
    /// never below `least`.
    Concentric { inset: Option<f32>, least: f32 },
    /// Asymmetric horizontal split-pill corners: `None` on a side resolves to full capsule (`half shorter side`),
    /// `Some(r)` uses a fixed corner radius on both top and bottom of that side.
    Split { left: Option<f32>, right: Option<f32> },
    /// Asymmetric vertical split-pill corners: `None` on an end resolves to full capsule (`half shorter side`),
    /// `Some(r)` uses a fixed corner radius on both left and right of that end.
    SplitVertical { top: Option<f32>, bottom: Option<f32> },
}

impl Corners {
    /// Concentric with its container, inset by the container's padding.
    pub const CONCENTRIC: Corners = Corners::Concentric {
        inset: None,
        least: MIN_RADIUS,
    };

    /// Concentric with its container, `inset` px in.
    pub fn concentric(inset: f32) -> Self {
        Corners::Concentric {
            inset: Some(inset),
            least: MIN_RADIUS,
        }
    }

    /// Leading segment of a horizontal split-pill: capsule outer-left corners, tight `inner` right corners.
    pub const fn split_left(inner: f32) -> Self {
        Corners::Split {
            left: None,
            right: Some(inner),
        }
    }

    /// Middle segment of a horizontal split-pill: tight `inner` corners on both sides.
    pub const fn split_middle(inner: f32) -> Self {
        Corners::Split {
            left: Some(inner),
            right: Some(inner),
        }
    }

    /// Trailing segment of a horizontal split-pill: tight `inner` left corners, capsule outer-right corners.
    pub const fn split_right(inner: f32) -> Self {
        Corners::Split {
            left: Some(inner),
            right: None,
        }
    }

    /// Top segment of a vertical split-pill: capsule outer-top corners, tight `inner` bottom corners.
    pub const fn split_top(inner: f32) -> Self {
        Corners::SplitVertical {
            top: None,
            bottom: Some(inner),
        }
    }

    /// Middle segment of a vertical split-pill: tight `inner` corners on both ends.
    pub const fn split_vertical_middle(inner: f32) -> Self {
        Corners::SplitVertical {
            top: Some(inner),
            bottom: Some(inner),
        }
    }

    /// Bottom segment of a vertical split-pill: tight `inner` top corners, capsule outer-bottom corners.
    pub const fn split_bottom(inner: f32) -> Self {
        Corners::SplitVertical {
            top: Some(inner),
            bottom: None,
        }
    }

    /// Per-corner radii `[top_left, top_right, bottom_right, bottom_left]` for glass `width` by `height` px inside
    /// `container`.
    pub fn radii(&self, width: f32, height: f32, container: Option<ContainerCorner>) -> [f32; 4] {
        let most = (width.min(height) / 2.0).max(0.0);
        match *self {
            Corners::Split { left, right } => {
                let l = left.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                let r = right.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                [l, r, r, l]
            }
            Corners::SplitVertical { top, bottom } => {
                let t = top.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                let b = bottom.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                [t, t, b, b]
            }
            _ => {
                let r = self.radius(width, height, container);
                [r, r, r, r]
            }
        }
    }

    /// The radius for glass `width` by `height` px inside `container` (for split corners, the larger outer radius).
    pub fn radius(&self, width: f32, height: f32, container: Option<ContainerCorner>) -> f32 {
        // A box not laid out yet (or a halo around one) can come out negative.
        let most = (width.min(height) / 2.0).max(0.0);
        match *self {
            Corners::Fixed(radius) => radius.clamp(0.0, most),
            Corners::Capsule => most,
            Corners::Concentric { inset, least } => match container {
                Some(container) => concentric(container.radius, inset.unwrap_or(container.inset), least).min(most),
                None => least.min(most),
            },
            Corners::Split { left, right } => {
                let l = left.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                let r = right.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                l.max(r)
            }
            Corners::SplitVertical { top, bottom } => {
                let t = top.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                let b = bottom.map(|r| r.clamp(0.0, most)).unwrap_or(most);
                t.max(b)
            }
        }
    }
}

/// The smallest radius a concentric corner is given: below it, a small control would come out square.
pub const MIN_RADIUS: f32 = 4.0;

/// The radius inside a container of `outer` radius, `inset` px in: concentric, but at least `least`.
pub fn concentric(outer: f32, inset: f32, least: f32) -> f32 {
    (outer - inset).max(least).max(0.0)
}

/// A desktop control's radius for its height (macOS 26): small and medium controls stay rounded rectangles; large
/// ones, and any control that should stand out, are capsules.
pub fn control_radius(height: f32, stands_out: bool) -> f32 {
    if stands_out || height >= LARGE_CONTROL {
        height / 2.0
    } else {
        (height * 0.28).round().clamp(MIN_RADIUS, 8.0)
    }
}

/// From this height a control is large, px.
pub const LARGE_CONTROL: f32 = 36.0;

/// What a container tells the glass inside it about its corners: its radius, and how far in its content starts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContainerCorner {
    pub radius: f32,
    pub inset: f32,
}

/// Provides a container's corners to the glass inside (the window's, near the root; [`super::Glass`] provides its
/// own to its children).
pub fn use_provide_glass_corners(corner: ContainerCorner) {
    let mut state = use_provide_context(|| State::create(corner));
    if *state.peek() != corner {
        state.set(corner);
    }
}

/// The corners of the nearest container, if one said.
pub fn use_container_corner() -> Option<ContainerCorner> {
    try_consume_context::<State<ContainerCorner>>().map(|state| *state.read())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concentric_nests() {
        let window = ContainerCorner {
            radius: 14.0,
            inset: 6.0,
        };
        assert_eq!(Corners::CONCENTRIC.radius(200.0, 40.0, Some(window)), 8.0);
        assert_eq!(Corners::concentric(12.0).radius(200.0, 40.0, Some(window)), MIN_RADIUS);
        assert_eq!(Corners::Capsule.radius(120.0, 32.0, None), 16.0);
        assert_eq!(Corners::Fixed(40.0).radius(60.0, 30.0, None), 15.0);
        assert_eq!(
            Corners::split_left(6.0).radii(100.0, 36.0, None),
            [18.0, 6.0, 6.0, 18.0]
        );
        assert_eq!(Corners::split_middle(6.0).radii(80.0, 36.0, None), [6.0, 6.0, 6.0, 6.0]);
        assert_eq!(
            Corners::split_right(6.0).radii(100.0, 36.0, None),
            [6.0, 18.0, 18.0, 6.0]
        );
        assert_eq!(
            Corners::split_top(6.0).radii(52.0, 120.0, None),
            [26.0, 26.0, 6.0, 6.0]
        );
        assert_eq!(
            Corners::split_vertical_middle(6.0).radii(52.0, 80.0, None),
            [6.0, 6.0, 6.0, 6.0]
        );
        assert_eq!(
            Corners::split_bottom(6.0).radii(52.0, 120.0, None),
            [6.0, 6.0, 26.0, 26.0]
        );
    }

    #[test]
    fn desktop_density() {
        assert_eq!(control_radius(24.0, false), 7.0);
        assert_eq!(control_radius(20.0, false), 6.0);
        assert_eq!(control_radius(40.0, false), 20.0);
        assert_eq!(control_radius(28.0, true), 14.0);
    }
}
