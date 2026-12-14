/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The shape of a piece of glass and where a point stands against its edge.
//!
//! Ported from glisse's `internal/lens.ts` (`Shape`, `edgeOf`, `distance`, `squarer`, `outline`).

/// A rounded rectangle: its size, corner radius (or per-corner radii `[tl, tr, br, bl]`), and how square its corners are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shape {
    pub width: f32,
    pub height: f32,
    pub radius: f32,
    /// Per-corner radii `[top_left, top_right, bottom_right, bottom_left]`.
    pub radii: [f32; 4],
    /// The exponent `e` of each corner's curve, `x^e + y^e = radius^e`: 2 for a circle's, 4 for a squircle's.
    pub exponent: f32,
}

impl Shape {
    pub fn new(width: f32, height: f32, radius: f32) -> Self {
        let r = radius.clamp(0.0, (width / 2.0).min(height / 2.0));
        Self {
            width,
            height,
            radius: r,
            radii: [r, r, r, r],
            exponent: 2.0,
        }
    }

    /// A shape whose corners follow CSS's `corner-shape: superellipse(k)`: 1 is round, 2 a squircle.
    ///
    /// As glisse's `shapeOf`: from k 10 up the corner is square, and anything less square than round is taken as round.
    pub fn with_corner_shape(width: f32, height: f32, radius: f32, k: f32) -> Self {
        Self::with_corner_radii(width, height, [radius, radius, radius, radius], k)
    }

    /// A shape with per-corner radii `[top_left, top_right, bottom_right, bottom_left]` and superellipse `k`.
    pub fn with_corner_radii(width: f32, height: f32, radii: [f32; 4], k: f32) -> Self {
        let most = (width / 2.0).min(height / 2.0).max(0.0);
        let radii = if k >= SQUARE {
            [0.0; 4]
        } else {
            radii.map(|r| r.clamp(0.0, most))
        };
        let radius = radii.into_iter().fold(0.0f32, f32::max);
        Self {
            width,
            height,
            radius,
            radii,
            exponent: if k > 1.0 && radius > 0.0 { 2f32.powf(k) } else { 2.0 },
        }
    }

    /// A capsule or circle: corners of half the shorter side.
    pub fn capsule(width: f32, height: f32) -> Self {
        Self::new(width, height, width.min(height) / 2.0)
    }

    pub fn shorter(&self) -> f32 {
        self.width.min(self.height)
    }

    /// Whether all four corners share the same radius.
    #[inline]
    pub fn is_uniform(&self) -> bool {
        let [tl, tr, br, bl] = self.radii;
        tl == tr && tr == br && br == bl
    }

    /// Corner radius for the quadrant of `(x, y)` measured from the shape's centre.
    #[inline]
    pub fn radius_at(&self, x: f32, y: f32) -> f32 {
        if x < 0.0 {
            if y < 0.0 { self.radii[0] } else { self.radii[3] }
        } else if y < 0.0 {
            self.radii[1]
        } else {
            self.radii[2]
        }
    }

    /// f64 twin of [`Shape::radius_at`].
    #[inline]
    pub fn radius_at_f64(&self, x: f64, y: f64) -> f64 {
        if x < 0.0 {
            if y < 0.0 {
                self.radii[0] as f64
            } else {
                self.radii[3] as f64
            }
        } else if y < 0.0 {
            self.radii[1] as f64
        } else {
            self.radii[2] as f64
        }
    }

    /// A cache key part, stable across frames.
    pub fn key(&self) -> String {
        if self.is_uniform() {
            format!("{}|{}|{}|{}", self.width, self.height, self.radius, self.exponent)
        } else {
            let [tl, tr, br, bl] = self.radii;
            format!(
                "{}|{}|{},{},{},{}|{}",
                self.width, self.height, tl, tr, br, bl, self.exponent
            )
        }
    }
}

/// From here up a corner is within a thousandth of its radius of square.
pub const SQUARE: f32 = 10.0;

/// Where a point stands against a shape's edge.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edge {
    /// How far outside the edge it is; negative inside.
    pub distance: f32,
    /// The way the nearest of the edge faces, outwards, for a point right of the middle and below it: each 0 to 1.
    pub x: f32,
    pub y: f32,
}

// There's no formula for how far a point is from a superellipse, so it's reckoned from the curve's level, eased by
// the length of its gradient (see lens.ts).
fn squarer(x: f32, y: f32, radius: f32, exponent: f32, edge: &mut Edge) {
    let most = x.max(y);
    let across = x / most;
    let down = y / most;
    let level = most * (across.powf(exponent) + down.powf(exponent)).powf(1.0 / exponent);
    let nx = across.powf(exponent - 1.0);
    let ny = down.powf(exponent - 1.0);
    let length = nx.hypot(ny);
    let slope = length / (level / most).powf(exponent - 1.0);
    let depth = radius - level;
    let eased = if depth > 0.0 {
        slope + ((1.0 - slope) * depth) / radius
    } else {
        slope
    };
    edge.distance = -radius.min(depth / eased);
    edge.x = nx / length;
    edge.y = ny / length;
}

/// Where a point stands against the edge of a rounded rectangle centred on the origin.
pub fn edge_of(x: f32, y: f32, half_width: f32, half_height: f32, radius: f32, exponent: f32, edge: &mut Edge) {
    let qx = x.abs() - half_width + radius;
    let qy = y.abs() - half_height + radius;
    if qx > 0.0 && qy > 0.0 {
        if exponent == 2.0 || radius <= 0.0 {
            let length = qx.hypot(qy);
            edge.distance = length - radius;
            edge.x = qx / length;
            edge.y = qy / length;
        } else {
            squarer(qx, qy, radius, exponent, edge);
        }
    } else if qx > qy {
        edge.distance = qx - radius;
        edge.x = 1.0;
        edge.y = 0.0;
    } else {
        edge.distance = qy - radius;
        edge.x = 0.0;
        edge.y = 1.0;
    }
}

/// Signed distance to a rounded rectangle centred on the origin; negative inside.
pub fn distance(x: f32, y: f32, half_width: f32, half_height: f32, radius: f32, exponent: f32) -> f32 {
    if exponent != 2.0 {
        let mut measured = Edge::default();
        edge_of(x, y, half_width, half_height, radius, exponent, &mut measured);
        return measured.distance;
    }
    let qx = x.abs() - half_width + radius;
    let qy = y.abs() - half_height + radius;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius
}

/// The shape's outline as a closed polygon in px from its top left: 32 segments per corner, as glisse's `outline`.
pub fn outline_points(shape: &Shape) -> Vec<(f32, f32)> {
    let Shape {
        width,
        height,
        radii: [tl, tr, br, bl],
        exponent,
        ..
    } = *shape;
    let corners = [
        (width - tr, tr, tr, 1.0, -1.0),
        (width - br, height - br, br, 1.0, 1.0),
        (bl, height - bl, bl, -1.0, 1.0),
        (tl, tl, tl, -1.0, -1.0),
    ];
    let mut points = Vec::with_capacity(4 * 33);
    for (corner, (x, y, radius, across, down)) in corners.into_iter().enumerate() {
        for step in 0..=32 {
            let along = if corner % 2 == 1 { step } else { 32 - step };
            let angle = (along as f32 / 32.0) * std::f32::consts::FRAC_PI_2;
            let u = angle.cos().powf(2.0 / exponent);
            let v = angle.sin().powf(2.0 / exponent);
            points.push((x + across * radius * u, y + down * radius * v));
        }
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_distance_matches_radius() {
        let d = distance(0.0, 0.0, 50.0, 50.0, 50.0, 2.0);
        assert!((d + 50.0).abs() < 1e-4);
        let d = distance(50.0, 0.0, 50.0, 50.0, 50.0, 2.0);
        assert!(d.abs() < 1e-4);
    }

    #[test]
    fn squircle_edge_is_close_on_sides() {
        let mut edge = Edge::default();
        edge_of(0.0, 40.0, 100.0, 50.0, 28.0, 4.0, &mut edge);
        assert!((edge.distance + 10.0).abs() < 1e-3);
    }
}
