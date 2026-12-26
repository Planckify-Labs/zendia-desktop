/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use crate::css::computed_value_views::ComputedValuesView;
use crate::css::css_enums;
use crate::css::css_pixels::{CssPixelFraction, CssPixelPoint, CssPixelRect, CssPixels};
use crate::layout::node_data::{NodeKind, NodeSlotId};
use crate::layout::node_facts::{self, NodeShape};
use crate::painting::display_list::commands::VISUAL_VIEWPORT_NODE_INDEX;
use crate::painting::ffi::{FfiChromeMetrics, ScrollDirection};
use crate::painting::host::{FfiHitTestQueryCallbacks, RootBackgroundSource};
use crate::painting::paint_read::{PaintRead, PaintRow};
use crate::painting::paintable_data::PaintableFlag;
use crate::painting::paintable_geometry;
use crate::painting::record::RecordingInputs;
use crate::painting::style_queries;
use libgfx_rust::Color;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollbarData {
    pub(crate) gutter_rect: CssPixelRect,
    pub(crate) thumb_rect: CssPixelRect,
    pub(crate) track_rect: CssPixelRect,
    pub(crate) thumb_travel_to_scroll_ratio: CssPixelFraction,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PhysicalAxes {
    pub(crate) horizontal: bool,
    pub(crate) vertical: bool,
}

impl PhysicalAxes {
    fn along(self, direction: ScrollDirection) -> bool {
        match direction {
            ScrollDirection::Horizontal => self.horizontal,
            ScrollDirection::Vertical => self.vertical,
        }
    }
}

fn primary_size(rect: CssPixelRect, direction: ScrollDirection) -> CssPixels {
    match direction {
        ScrollDirection::Horizontal => rect.width,
        ScrollDirection::Vertical => rect.height,
    }
}

fn primary_offset(point: CssPixelPoint, direction: ScrollDirection) -> CssPixels {
    match direction {
        ScrollDirection::Horizontal => point.x,
        ScrollDirection::Vertical => point.y,
    }
}

struct AxisView<'r> {
    primary_offset: &'r mut CssPixels,
    primary_size: &'r mut CssPixels,
    secondary_offset: &'r mut CssPixels,
    secondary_size: &'r mut CssPixels,
}

fn axis_view(rect: &mut CssPixelRect, direction: ScrollDirection) -> AxisView<'_> {
    match direction {
        ScrollDirection::Horizontal => AxisView {
            primary_offset: &mut rect.x,
            primary_size: &mut rect.width,
            secondary_offset: &mut rect.y,
            secondary_size: &mut rect.height,
        },
        ScrollDirection::Vertical => AxisView {
            primary_offset: &mut rect.y,
            primary_size: &mut rect.height,
            secondary_offset: &mut rect.x,
            secondary_size: &mut rect.width,
        },
    }
}

pub(crate) fn is_chrome_mirrored(arena: &impl PaintRead, slot: NodeSlotId) -> bool {
    arena.node_style_if_live(slot).is_some_and(|style| {
        let writing_mode = style.writing_mode();
        (writing_mode == css_enums::writing_mode::HORIZONTAL_TB && style.direction() == css_enums::direction::RTL)
            || writing_mode == css_enums::writing_mode::VERTICAL_RL
            || writing_mode == css_enums::writing_mode::SIDEWAYS_RL
    })
}

pub(crate) fn physical_resize_axes(arena: &impl PaintRead, slot: NodeSlotId) -> PhysicalAxes {
    let Some(style) = arena.node_style_if_live(slot) else {
        return PhysicalAxes::default();
    };
    let box_values = style.box_values();
    if box_values.resize == css_enums::resize::NONE {
        return PhysicalAxes::default();
    }
    if style.display().is_inline_outside() && style.display().is_flow_inside() {
        return PhysicalAxes::default();
    }

    let horizontal_writing_mode = style.writing_mode() == css_enums::writing_mode::HORIZONTAL_TB;
    let overflow_allows_resize =
        |overflow| overflow != css_enums::overflow::VISIBLE && overflow != css_enums::overflow::CLIP;
    PhysicalAxes {
        horizontal: overflow_allows_resize(style.overflow_x())
            && (box_values.resize == css_enums::resize::BOTH
                || box_values.resize == css_enums::resize::HORIZONTAL
                || (box_values.resize == css_enums::resize::INLINE && horizontal_writing_mode)
                || (box_values.resize == css_enums::resize::BLOCK && !horizontal_writing_mode)),
        vertical: overflow_allows_resize(style.overflow_y())
            && (box_values.resize == css_enums::resize::BOTH
                || box_values.resize == css_enums::resize::VERTICAL
                || (box_values.resize == css_enums::resize::INLINE && !horizontal_writing_mode)
                || (box_values.resize == css_enums::resize::BLOCK && horizontal_writing_mode)),
    }
}

pub(crate) fn has_resizer(arena: &impl PaintRead, slot: NodeSlotId) -> bool {
    if !arena.paintable_row_is_populated(slot)
        || arena.node_kind_if_live(slot) == Some(NodeKind::Viewport)
        || arena.node_is_generated_for_pseudo_element(slot)
    {
        return false;
    }
    let axes = physical_resize_axes(arena, slot);
    axes.horizontal || axes.vertical
}

/// What a box does with a scroll that reaches the boundary of its scroll range, along each physical axis.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ScrollBoundaryBehavior {
    /// The scroll is passed on to the scrollers around the box.
    pub(crate) chains_to_ancestors: PhysicalAxes,
    pub(crate) shows_overscroll_effect: PhysicalAxes,
}

// https://drafts.csswg.org/css-overscroll-1/#overscroll-behavior-properties
// NB: The viewport's own overscroll behavior is the one the layout pass propagated to it from the root element.
pub(crate) fn scroll_boundary_behavior(arena: &impl PaintRead, slot: NodeSlotId) -> ScrollBoundaryBehavior {
    let unrestricted = ScrollBoundaryBehavior {
        chains_to_ancestors: PhysicalAxes {
            horizontal: true,
            vertical: true,
        },
        shows_overscroll_effect: PhysicalAxes {
            horizontal: true,
            vertical: true,
        },
    };
    // An element that is not scroll container must accept but ignore the values of this property.
    let Some(row) = arena.node(slot) else {
        return unrestricted;
    };
    if !node_facts::kind_is_box(row.kind())
        || !node_facts::kind_and_style_make_scroll_container(row.kind(), row.style())
    {
        return unrestricted;
    }
    let Some(style) = row.style() else {
        return unrestricted;
    };

    use css_enums::overscroll_behavior::{AUTO, CHAIN, CONTAIN};
    let misc_interaction = style.misc_interaction();
    // contain: The element must not perform non-local boundary default actions such as scroll chaining. This value
    //          must not modify the behavior of how local boundary default actions should behave, such as showing any
    //          overscroll affordances.
    // none: This value implies the same behavior as contain and in addition this element must also not perform local
    //       boundary default actions such as showing any overscroll affordances.
    // chain: The element may perform non-local boundary default actions such as scroll chaining. However, the element
    //        must not perform local boundary default actions, such as showing any overscroll affordances.
    let chains = |value: u8| value == AUTO || value == CHAIN;
    let shows_overscroll_effect = |value: u8| value == AUTO || value == CONTAIN;
    ScrollBoundaryBehavior {
        chains_to_ancestors: PhysicalAxes {
            horizontal: chains(misc_interaction.overscroll_behavior_x),
            vertical: chains(misc_interaction.overscroll_behavior_y),
        },
        shows_overscroll_effect: PhysicalAxes {
            horizontal: shows_overscroll_effect(misc_interaction.overscroll_behavior_x),
            vertical: shows_overscroll_effect(misc_interaction.overscroll_behavior_y),
        },
    }
}

// A scroll container that keeps the scrolls along some axis to itself gets a scroll node even when it has nothing to
// scroll, so that the compositor stops passing a scroll on at it.
pub(crate) fn keeps_scrolls_along_some_axis(arena: &impl PaintRead, slot: NodeSlotId) -> bool {
    let chains_to_ancestors = scroll_boundary_behavior(arena, slot).chains_to_ancestors;
    !chains_to_ancestors.horizontal || !chains_to_ancestors.vertical
}

// NB: The viewport's own overflow is the one the layout pass propagated to it, as applied to the viewport.
pub(crate) fn wheel_scrollable_axes(arena: &impl PaintRead, slot: NodeSlotId) -> PhysicalAxes {
    let Some(style) = arena.node_style_if_live(slot) else {
        return PhysicalAxes::default();
    };
    let allows_wheel_scrolling =
        |overflow| overflow == css_enums::overflow::AUTO || overflow == css_enums::overflow::SCROLL;
    let mut axes = PhysicalAxes {
        horizontal: allows_wheel_scrolling(style.overflow_x()),
        vertical: allows_wheel_scrolling(style.overflow_y()),
    };
    if !axes.horizontal && !axes.vertical {
        return axes;
    }

    let Some(scrollable_overflow) = paintable_geometry::scrollable_overflow_rect(arena, slot) else {
        return PhysicalAxes::default();
    };
    let scrollport = paintable_geometry::absolute_padding_box_rect(arena, slot);
    axes.horizontal &= scrollable_overflow.width > scrollport.width;
    axes.vertical &= scrollable_overflow.height > scrollport.height;
    axes
}

pub(crate) fn scroll_offset_bounds(arena: &impl PaintRead, slot: NodeSlotId) -> Option<(CssPixelPoint, CssPixelPoint)> {
    let overflow = paintable_geometry::scrollable_overflow_rect(arena, slot)?;
    let scrollport = paintable_geometry::absolute_padding_box_rect(arena, slot);
    let zero = CssPixels::from_raw(0);
    let minimum = CssPixelPoint::new(
        (overflow.left() - scrollport.left()).min(zero),
        (overflow.top() - scrollport.top()).min(zero),
    );
    let maximum = CssPixelPoint::new(
        (overflow.right() - scrollport.right()).max(zero),
        (overflow.bottom() - scrollport.bottom()).max(zero),
    );
    Some((minimum, maximum))
}

pub(crate) fn minimum_scroll_offset(arena: &impl PaintRead, slot: NodeSlotId) -> CssPixelPoint {
    scroll_offset_bounds(arena, slot).map_or(CssPixelPoint::default(), |(minimum, _)| minimum)
}

pub(crate) fn maximum_scroll_offset(arena: &impl PaintRead, slot: NodeSlotId) -> CssPixelPoint {
    scroll_offset_bounds(arena, slot).map_or(CssPixelPoint::default(), |(_, maximum)| maximum)
}

pub(crate) fn scrollbar_is_hidden(arena: &impl PaintRead, slot: NodeSlotId, direction: ScrollDirection) -> bool {
    let flag = match direction {
        ScrollDirection::Horizontal => PaintableFlag::HorizontalScrollbarHidden,
        ScrollDirection::Vertical => PaintableFlag::VerticalScrollbarHidden,
    };
    arena.paintable_data(slot).has_flag(flag)
}

/// Whether the box of `style` has its scrollbar along `direction` styled away.
///
/// NB: As in other browsers, a `scrollbar-width` other than `auto` is what the site means, and what it writes for
///     `::-webkit-scrollbar` does nothing beside it.
fn hides_scrollbar(style: ComputedValuesView<'_>, direction: ScrollDirection) -> bool {
    use crate::css::computed_value_types::webkit_scrollbar::{HIDES_HORIZONTAL, HIDES_VERTICAL};
    let values = style.misc_interaction();
    match values.scrollbar_width {
        css_enums::scrollbar_width::NONE => true,
        css_enums::scrollbar_width::AUTO => {
            let hides = match direction {
                ScrollDirection::Horizontal => HIDES_HORIZONTAL,
                ScrollDirection::Vertical => HIDES_VERTICAL,
            };
            values.webkit_scrollbar & hides != 0
        }
        _ => false,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EffectiveScrollbarMetrics {
    thin_thumb: CssPixels,
    thin_padding: CssPixels,
    expanded_thumb: CssPixels,
    expanded_gutter: CssPixels,
}

fn compute_effective_scrollbar_metrics(
    metrics: FfiChromeMetrics,
    cross_size: CssPixels,
    scrollbar_width: u8,
) -> EffectiveScrollbarMetrics {
    let px1 = metrics.scroll_thumb_padding_thin / 2;
    let mut thin_thumb = metrics.scroll_thumb_thickness_thin;
    let mut thin_padding = metrics.scroll_thumb_padding_thin;
    let mut expanded_thumb = metrics.scroll_thumb_thickness;
    let mut expanded_gutter = metrics.scroll_gutter_thickness;

    if scrollbar_width == css_enums::scrollbar_width::THIN {
        thin_thumb = metrics.scroll_thumb_thickness_thin.scaled(4.0 / 7.0);
        thin_padding = px1;
        expanded_thumb = metrics.scroll_thumb_thickness.scaled(6.0 / 11.0);
        expanded_gutter = metrics.scroll_gutter_thickness.scaled(9.0 / 15.0);
    }

    // Overlay scrollbars do not reserve layout gutters. In short or narrow containers (such as single-line
    // horizontally scrollable code blocks), a full 9-15px overlay bar covers half the content and intercepts
    // pointer selection; scale it proportionally so it tucks cleanly along the edge instead.
    let min_readable_cross = metrics.scroll_gutter_thickness.scaled(12.0 / 15.0);
    let compact_threshold = metrics.scroll_gutter_thickness * 3;
    if cross_size >= min_readable_cross && cross_size < compact_threshold {
        let max_thin_track = (cross_size / 5).max(px1 * 4);
        let max_expanded_gutter = (cross_size / 3).max(px1 * 7);
        if thin_thumb + thin_padding > max_thin_track {
            if cross_size < metrics.scroll_gutter_thickness * 2 {
                // On very short boxes (< 30px, e.g. single-line code blocks), tuck the thin pill flush to the
                // edge so it sits as far below the text baseline as possible.
                thin_padding = CssPixels::from_raw(0);
                thin_thumb = (cross_size / 6).max(px1 * 3).min(max_thin_track);
            } else {
                thin_padding = thin_padding.min(px1);
                thin_thumb = (max_thin_track - thin_padding).max(px1 * 3);
            }
        }
        if expanded_gutter > max_expanded_gutter {
            expanded_gutter = max_expanded_gutter;
            expanded_thumb = (expanded_gutter - px1 * 2)
                .max(thin_thumb + px1 * 2)
                .min(expanded_gutter);
        }
    }

    EffectiveScrollbarMetrics {
        thin_thumb,
        thin_padding,
        expanded_thumb,
        expanded_gutter,
    }
}

pub(crate) struct ChromeGeometry<'a, Arena: PaintRead> {
    pub(crate) arena: &'a Arena,
    pub(crate) metrics: FfiChromeMetrics,
}

impl<'a, Arena: PaintRead> ChromeGeometry<'a, Arena> {
    pub(crate) fn for_recording(arena: &'a Arena, inputs: &RecordingInputs) -> Self {
        Self {
            arena,
            metrics: inputs.uncaptured.chrome_metrics,
        }
    }

    pub(crate) fn for_hit_test_query(arena: &'a Arena, callbacks: &FfiHitTestQueryCallbacks) -> Self {
        Self {
            arena,
            metrics: callbacks.chrome_metrics,
        }
    }

    fn wheel_scrollable_axes(&self, slot: NodeSlotId) -> PhysicalAxes {
        wheel_scrollable_axes(self.arena, slot)
    }

    pub(crate) fn absolute_resizer_rect(&self, slot: NodeSlotId) -> Option<CssPixelRect> {
        if !has_resizer(self.arena, slot) {
            return None;
        }
        let padding_rect = paintable_geometry::absolute_padding_box_rect(self.arena, slot);
        let gripper_size = self.metrics.resize_gripper_size;
        let x = if is_chrome_mirrored(self.arena, slot) {
            padding_rect.x
        } else {
            padding_rect.right() - gripper_size
        };
        Some(CssPixelRect::new(
            x,
            padding_rect.bottom() - gripper_size,
            gripper_size,
            gripper_size,
        ))
    }

    pub(crate) fn resizer_contains(&self, slot: NodeSlotId, point: CssPixelPoint) -> bool {
        if !self.arena.paintable_row_is_populated(slot) {
            return false;
        }
        let Some(mut rect) = self.absolute_resizer_rect(slot) else {
            return false;
        };
        let border = paintable_geometry::committed_border(self.arena, slot);
        if is_chrome_mirrored(self.arena, slot) {
            rect.x -= border.left;
            rect.width += border.left;
        } else {
            rect.width += border.right;
        }
        rect.height += border.bottom;
        rect.contains_point(point)
    }

    fn effective_scrollbar_metrics(
        &self,
        slot: NodeSlotId,
        direction: ScrollDirection,
        scrollbar_width: u8,
    ) -> EffectiveScrollbarMetrics {
        let padding_box = paintable_geometry::absolute_padding_box_rect(self.arena, slot);
        let cross_size = match direction {
            ScrollDirection::Horizontal => padding_box.height,
            ScrollDirection::Vertical => padding_box.width,
        };
        compute_effective_scrollbar_metrics(self.metrics, cross_size, scrollbar_width)
    }

    fn available_scrollbar_length(&self, slot: NodeSlotId, direction: ScrollDirection) -> CssPixels {
        if !self.arena.paintable_row_is_populated(slot) {
            return CssPixels::from_raw(0);
        }
        let mut length = primary_size(
            paintable_geometry::absolute_padding_box_rect(self.arena, slot),
            direction,
        );
        let axes = self.wheel_scrollable_axes(slot);
        let other_axis_scrolls = match direction {
            ScrollDirection::Horizontal => axes.vertical,
            ScrollDirection::Vertical => axes.horizontal,
        };
        if has_resizer(self.arena, slot) {
            length -= self.metrics.resize_gripper_size;
        } else if other_axis_scrolls {
            let other_direction = match direction {
                ScrollDirection::Horizontal => ScrollDirection::Vertical,
                ScrollDirection::Vertical => ScrollDirection::Horizontal,
            };
            let style = self.arena.node_style_if_live(slot);
            if style.is_some_and(|style| hides_scrollbar(style, other_direction)) {
                return length;
            }
            let scrollbar_width = style.map_or(css_enums::scrollbar_width::AUTO, |style| {
                style.misc_interaction().scrollbar_width
            });
            length -= self
                .effective_scrollbar_metrics(slot, other_direction, scrollbar_width)
                .expanded_gutter;
        }
        length
    }

    pub(crate) fn absolute_scrollbar_rect(
        &self,
        slot: NodeSlotId,
        direction: ScrollDirection,
        with_gutter: bool,
    ) -> Option<CssPixelRect> {
        if !self.arena.paintable_row_is_populated(slot) {
            return None;
        }
        let axes = self.wheel_scrollable_axes(slot);
        if !axes.along(direction) {
            return None;
        }
        let style = self.arena.node_style_if_live(slot)?;
        if hides_scrollbar(style, direction) {
            return None;
        }
        let scrollbar_width = style.misc_interaction().scrollbar_width;

        let metrics = self.metrics;
        let effective = self.effective_scrollbar_metrics(slot, direction, scrollbar_width);
        let adjusting_for_resizer = has_resizer(self.arena, slot);
        let mirrored = is_chrome_mirrored(self.arena, slot);
        let rect_thickness = if with_gutter {
            effective.expanded_gutter
        } else {
            effective.thin_thumb + effective.thin_padding
        };
        let zero = CssPixels::from_raw(0);
        let mut rect = paintable_geometry::absolute_padding_box_rect(self.arena, slot);
        match direction {
            ScrollDirection::Horizontal => {
                if !adjusting_for_resizer && axes.vertical && !hides_scrollbar(style, ScrollDirection::Vertical) {
                    let other_gutter = self
                        .effective_scrollbar_metrics(slot, ScrollDirection::Vertical, scrollbar_width)
                        .expanded_gutter;
                    rect.width = (rect.width - other_gutter).max(zero);
                    if mirrored {
                        rect.x += other_gutter;
                    }
                } else if adjusting_for_resizer {
                    rect.width = self.available_scrollbar_length(slot, direction);
                    if mirrored {
                        rect.x += metrics.resize_gripper_size;
                    }
                }
                rect.y = (rect.bottom() - rect_thickness).max(rect.y);
                rect.height = rect_thickness;
            }
            ScrollDirection::Vertical => {
                if adjusting_for_resizer {
                    rect.height = self.available_scrollbar_length(slot, direction);
                }
                if !mirrored {
                    rect.x = (rect.right() - rect_thickness).max(rect.x);
                }
                rect.width = rect_thickness;
            }
        }
        Some(rect)
    }

    pub(crate) fn compute_scrollbar_data(
        &self,
        slot: NodeSlotId,
        direction: ScrollDirection,
        enlarged: bool,
    ) -> Option<ScrollbarData> {
        let arena = self.arena;
        let metrics = self.metrics;
        if !arena.paintable_row_is_populated(slot) {
            return None;
        }
        let style = arena.node_style_if_live(slot)?;
        let overflow = match direction {
            ScrollDirection::Horizontal => style.overflow_x(),
            ScrollDirection::Vertical => style.overflow_y(),
        };
        if overflow != css_enums::overflow::SCROLL && !self.wheel_scrollable_axes(slot).along(direction) {
            return None;
        }
        if arena.paintable_data(slot).own_scroll_node_index == VISUAL_VIEWPORT_NODE_INDEX {
            return None;
        }
        // NB: A box that keeps its scrolls has a scroll node even when it has nothing to scroll.
        if arena.node_kind_if_live(slot) != Some(NodeKind::Viewport)
            && !paintable_geometry::has_scrollable_overflow(arena, slot)
        {
            return None;
        }
        let overflow_length = primary_size(paintable_geometry::scrollable_overflow_rect(arena, slot)?, direction);
        if overflow_length == CssPixels::from_raw(0) {
            return None;
        }
        let scrollbar_rect = self.absolute_scrollbar_rect(slot, direction, enlarged)?;
        let effective = self.effective_scrollbar_metrics(slot, direction, style.misc_interaction().scrollbar_width);
        let px1 = metrics.scroll_thumb_padding_thin / 2;
        let (thumb_thickness, primary_margin, secondary_margin) = if enlarged {
            let margin = (effective.expanded_gutter - effective.expanded_thumb) / 2;
            (effective.expanded_thumb, margin, margin)
        } else {
            (
                effective.thin_thumb,
                effective.thin_padding.max(px1),
                effective.thin_padding,
            )
        };
        let usable_length = (primary_size(scrollbar_rect, direction) - primary_margin * 2).max(CssPixels::from_raw(0));
        let scrollport_size = primary_size(paintable_geometry::absolute_padding_box_rect(arena, slot), direction);
        let min_thumb_length = usable_length.min(metrics.scroll_thumb_min_length);
        let thumb_length = usable_length
            .mul_by_fraction(CssPixelFraction::ratio_of(scrollport_size, overflow_length))
            .max(min_thumb_length);
        let ratio = if overflow_length > scrollport_size {
            CssPixelFraction::ratio_of(usable_length - thumb_length, overflow_length - scrollport_size)
        } else {
            CssPixelFraction::zero()
        };
        let mut thumb_rect = scrollbar_rect;
        let thumb = axis_view(&mut thumb_rect, direction);
        *thumb.primary_size = thumb_length;
        *thumb.secondary_size = thumb_thickness;
        let minimum_offset = primary_offset(minimum_scroll_offset(arena, slot), direction);
        *thumb.primary_offset += primary_margin - minimum_offset.mul_by_fraction(ratio);
        if enlarged || (direction == ScrollDirection::Vertical && is_chrome_mirrored(arena, slot)) {
            *thumb.secondary_offset += secondary_margin;
        }
        Some(ScrollbarData {
            gutter_rect: if enlarged {
                scrollbar_rect
            } else {
                CssPixelRect::default()
            },
            thumb_rect,
            track_rect: scrollbar_rect,
            thumb_travel_to_scroll_ratio: ratio,
        })
    }
}

fn is_canvas_background_source(
    arena: &impl PaintRead,
    slot: NodeSlotId,
    root_background_source: RootBackgroundSource,
) -> bool {
    style_queries::node_is_root_element(arena, slot)
        || (root_background_source.use_body_background_properties && root_background_source.body_layout_node == slot)
}

#[derive(Clone, Copy)]
pub(crate) struct ScrollbarColors {
    pub thumb: Color,
    // The thumb is stroked with this, so that it stays visible over whatever the scrollbar is drawn on.
    pub thumb_outline: Color,
    pub track: Color,
}

/// The color behind what `slot` paints, as far as background colors tell: the canvas's, with the backgrounds of `slot`
/// and its ancestors composited over it. Background images, and content of other boxes painted underneath, don't count.
fn estimated_backdrop_color(
    arena: &impl PaintRead,
    slot: NodeSlotId,
    root_background_source: RootBackgroundSource,
    canvas_background_color: Color,
) -> Color {
    let mut ancestors = Vec::new();
    let mut current = Some(slot);
    while let Some(ancestor) = current {
        ancestors.push(ancestor);
        current = arena.node_parent_if_live(ancestor);
    }
    let mut background_color = canvas_background_color;
    for ancestor in ancestors.into_iter().rev() {
        if is_canvas_background_source(arena, ancestor, root_background_source) {
            continue;
        }
        let Some(style) = arena.node_style_if_live(ancestor) else {
            continue;
        };
        let color = Color(style.background_color());
        if color.alpha() != 0 {
            background_color = background_color.blend(color);
        }
    }
    background_color
}

pub(crate) fn scrollbar_colors_for_paint(
    arena: &impl PaintRead,
    slot: NodeSlotId,
    root_background_source: RootBackgroundSource,
    canvas_background_color: Color,
) -> ScrollbarColors {
    let Some(style) = arena.node_style_if_live(slot) else {
        return ScrollbarColors {
            thumb: Color::TRANSPARENT,
            thumb_outline: Color::TRANSPARENT,
            track: Color::TRANSPARENT,
        };
    };
    // https://drafts.csswg.org/css-scrollbars/#scrollbar-color
    // UAs must apply the scrollbar-color value set on the root element to the viewport.
    let color_style = if arena.node_kind_if_live(slot) == Some(NodeKind::Viewport) {
        style_queries::document_element_box_under(arena, slot)
            .and_then(|root| arena.node_style_if_live(root))
            .unwrap_or(style)
    } else {
        style
    };
    let colors = color_style.inherited_ui().scrollbar_color;
    if !colors.is_auto {
        let thumb = Color(colors.thumb_color);
        return ScrollbarColors {
            thumb,
            thumb_outline: thumb.lightened(1.2).with_alpha(thumb.alpha() / 2),
            track: Color(colors.track_color),
        };
    }

    let background_color = estimated_backdrop_color(arena, slot, root_background_source, canvas_background_color);
    let black_thumb = Color::from_rgb(0, 0, 0).with_alpha(128);
    let white_thumb = Color::from_rgb(255, 255, 255).with_alpha(128);
    let black_contrast = background_color.contrast_ratio(background_color.blend(black_thumb));
    let white_contrast = background_color.contrast_ratio(background_color.blend(white_thumb));
    let (thumb, thumb_outline) = if black_contrast >= white_contrast {
        (black_thumb, white_thumb)
    } else {
        (white_thumb, black_thumb)
    };
    // The background guessed above is what's behind the scroll container, which isn't always what's under the
    // scrollbar: Content of the opposite lightness can cover it. An outline in the opposite color to the thumb's keeps
    // the thumb visible over that content too.
    ScrollbarColors {
        thumb,
        thumb_outline: thumb_outline.with_alpha(64),
        track: thumb.with_alpha(25),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_metrics() -> FfiChromeMetrics {
        FfiChromeMetrics {
            scroll_thumb_min_length: CssPixels::from_integer(24),
            scroll_thumb_padding_thin: CssPixels::from_integer(2),
            scroll_thumb_thickness_thin: CssPixels::from_integer(7),
            scroll_thumb_thickness: CssPixels::from_integer(11),
            scroll_gutter_thickness: CssPixels::from_integer(15),
            resize_gripper_size: CssPixels::from_integer(12),
            resize_gripper_padding: CssPixels::from_integer(2),
        }
    }

    #[test]
    fn normal_containers_keep_standard_scrollbar_metrics() {
        let m = default_metrics();
        let eff = compute_effective_scrollbar_metrics(m, CssPixels::from_integer(80), css_enums::scrollbar_width::AUTO);
        assert_eq!(eff.thin_thumb, CssPixels::from_integer(7));
        assert_eq!(eff.thin_padding, CssPixels::from_integer(2));
        assert_eq!(eff.expanded_thumb, CssPixels::from_integer(11));
        assert_eq!(eff.expanded_gutter, CssPixels::from_integer(15));
    }

    #[test]
    fn thin_scrollbar_width_reduces_metrics() {
        let m = default_metrics();
        let eff =
            compute_effective_scrollbar_metrics(m, CssPixels::from_integer(100), css_enums::scrollbar_width::THIN);
        assert_eq!(eff.thin_thumb, CssPixels::from_integer(4));
        assert_eq!(eff.thin_padding, CssPixels::from_integer(1));
        assert_eq!(eff.expanded_thumb, CssPixels::from_integer(6));
        assert_eq!(eff.expanded_gutter, CssPixels::from_integer(9));
    }

    #[test]
    fn short_single_line_container_scales_scrollbar_below_text() {
        let m = default_metrics();
        let eff = compute_effective_scrollbar_metrics(m, CssPixels::from_integer(22), css_enums::scrollbar_width::AUTO);
        // Thin pill stays compact (~3-4px) flush to the bottom edge, while hovering clearly expands it (~5px in 7px
        // rounded track) without swallowing the whole line.
        assert!(eff.thin_thumb + eff.thin_padding <= CssPixels::nearest_value_for(4.5));
        assert!(eff.expanded_gutter <= CssPixels::nearest_value_for(7.5));
        assert!(eff.thin_thumb >= CssPixels::from_integer(3));
        assert!(eff.expanded_thumb >= eff.thin_thumb + CssPixels::from_integer(1));
        assert!(eff.expanded_thumb <= eff.expanded_gutter);
    }

    #[test]
    fn degenerate_sub_12px_container_preserves_clamping_behavior() {
        let m = default_metrics();
        let eff = compute_effective_scrollbar_metrics(m, CssPixels::from_integer(3), css_enums::scrollbar_width::AUTO);
        assert_eq!(eff.thin_thumb + eff.thin_padding, CssPixels::from_integer(9));
        assert_eq!(eff.expanded_gutter, CssPixels::from_integer(15));
    }
}
