/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Where the tab list's rows were last laid out. Row heights differ between the list's looks, so the list scrolls to
//! where a row is drawn and not to a sum of expected heights.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use freya::prelude::*;
use zendia_browser_core::focus::FocusTarget;

#[derive(Default)]
struct Places {
    /// Top and height of the scrolled content, in the window's coordinates.
    content: Option<(f32, f32)>,
    /// Top and height of each row, in the same coordinates.
    rows: HashMap<FocusTarget, (f32, f32)>,
}

/// Shared by the list and its rows. Nothing redraws when it changes: it is read when the list is about to scroll.
#[derive(Clone, Default)]
pub struct RowPlaces(Rc<RefCell<Places>>);

impl RowPlaces {
    pub fn set_content(&self, area: Area) {
        self.0.borrow_mut().content = Some((area.min_y(), area.height()));
    }

    pub fn set_row(&self, target: FocusTarget, area: Area) {
        self.0.borrow_mut().rows.insert(target, (area.min_y(), area.height()));
    }

    /// The row's top, counted from the top of the content, and its height.
    pub fn row(&self, target: &FocusTarget) -> Option<(f32, f32)> {
        let places = self.0.borrow();
        let (content_top, _) = places.content?;
        let (top, height) = *places.rows.get(target)?;
        Some(((top - content_top).max(0.0), height))
    }

    pub fn content_height(&self) -> Option<f32> {
        self.0.borrow().content.map(|(_, height)| height)
    }
}

/// The rows of the list this element is in; rows drawn outside a sidebar have none.
pub fn try_use_row_places() -> Option<RowPlaces> {
    try_consume_context::<RowPlaces>()
}
