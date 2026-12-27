/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What a page says about the spot under the pointer: an element's `title` as a tooltip, and a form field's
//! "Please fill out this field." bubble.
//!
//! The old Zendia's timings: a tooltip waits until the pointer has rested 500 ms (`ui.tooltip.delay_ms`) and goes
//! when it moves more than 7 px (`kTooltipMouseMoveTolerance`) or leaves the element. A validation bubble stays at
//! its field until the user acts on the page again.

use crate::ui::kit::{PopupPresence, surface_glass, use_surface_theme};
use crate::ui::page::surface_store::{ValidationBubble, use_page_surfaces};
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const TOOLTIP_DELAY: Duration = Duration::from_millis(500);
const TOOLTIP_MOVE_TOLERANCE: f32 = 7.0;
/// How often a waiting tooltip checks whether the pointer rests.
const TOOLTIP_POLL: Duration = Duration::from_millis(60);

/// Where the pointer is over a page and when it last moved, written on every move without a render.
#[derive(Clone)]
pub struct PointerTrack(Rc<Cell<(f32, f32, Instant)>>);

impl PartialEq for PointerTrack {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Default for PointerTrack {
    fn default() -> Self {
        Self(Rc::new(Cell::new((0.0, 0.0, Instant::now()))))
    }
}

impl PointerTrack {
    pub fn moved(&self, x: f32, y: f32) {
        let (px, py, at) = self.0.get();
        // NB: A move event without movement (a page repaint under the pointer) doesn't restart the wait.
        if (px - x).abs() < 0.5 && (py - y).abs() < 0.5 {
            self.0.set((px, py, at));
        } else {
            self.0.set((x, y, Instant::now()));
        }
    }

    fn get(&self) -> (f32, f32, Instant) {
        self.0.get()
    }
}

/// The tooltip and validation bubble of the page in `view_id`.
#[derive(Clone, PartialEq)]
pub struct PageTips {
    view_id: Option<u64>,
    pointer: PointerTrack,
    /// The page's viewport in logical pixels.
    viewport: (f32, f32),
    /// The frame's device pixel ratio, to place what the engine measured in device pixels.
    device_pixel_ratio: f64,
    key: DiffKey,
}

impl PageTips {
    pub fn new(view_id: Option<u64>, pointer: PointerTrack, viewport: (f32, f32), device_pixel_ratio: f64) -> Self {
        Self {
            view_id,
            pointer,
            viewport,
            device_pixel_ratio,
            key: DiffKey::None,
        }
    }
}

impl KeyExt for PageTips {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PageTips {
    fn render(&self) -> impl IntoElement {
        let theme = use_surface_theme();
        let page_ctx = use_page_surfaces();
        let (tooltip, validation) = {
            let surfaces = page_ctx.surfaces();
            let surfaces = surfaces.read();
            match self.view_id.and_then(|id| surfaces.get(&id)) {
                Some(surface) => (surface.tooltip.clone(), surface.validation.clone()),
                None => (None, None),
            }
        };

        // Where the tooltip shows, once the pointer rested; `None` while it waits.
        let mut shown_at = use_state(|| None::<(f32, f32)>);
        let mut watching = use_state(|| None::<String>);
        if *watching.peek() != tooltip {
            watching.set(tooltip.clone());
            if shown_at.peek().is_some() {
                shown_at.set(None);
            }
            if tooltip.is_some() {
                let pointer = self.pointer.clone();
                let expected = tooltip.clone();
                spawn(async move {
                    loop {
                        timer(TOOLTIP_POLL).await;
                        if *watching.peek() != expected {
                            break;
                        }
                        let (x, y, moved_at) = pointer.get();
                        let current = *shown_at.peek();
                        match current {
                            None if moved_at.elapsed() >= TOOLTIP_DELAY => shown_at.set(Some((x, y))),
                            Some((sx, sy)) if (x - sx).powi(2) + (y - sy).powi(2) > TOOLTIP_MOVE_TOLERANCE.powi(2) => {
                                shown_at.set(None)
                            }
                            _ => {}
                        }
                    }
                });
            }
        }
        let tip = tooltip.zip(*shown_at.read());

        let tooltip_el = tip.map(|(text, (x, y))| {
            // Below and right of the pointer, as a desktop tooltip sits, kept inside the page.
            let (vw, vh) = self.viewport;
            let width_guess = (text.chars().count() as f32 * 6.6 + 20.0).min(360.0);
            let left = (x + 10.0).min(vw - width_guess - 6.0).max(6.0);
            let top = if y + 22.0 + 40.0 > vh { y - 34.0 } else { y + 22.0 };
            rect()
                .position(Position::new_absolute().left(left).top(top.max(4.0)))
                .layer(Layer::Relative(10))
                .interactive(Interactive::No)
                .child(
                    PopupPresence::inline(true).animate_on_mount(true).child(
                        surface_glass(8.0).child(
                            rect()
                                .max_width(Size::px(360.0))
                                .padding(Gaps::new(5.0, 9.0, 5.0, 9.0))
                                .child(label().text(text).font_size(12.0).color(theme.color(ThemeRole::Text))),
                        ),
                    ),
                )
        });

        let validation_el = validation.map(|ValidationBubble { position, message, seq }| {
            let dpr = if self.device_pixel_ratio > 0.0 {
                self.device_pixel_ratio
            } else {
                1.0
            };
            let (vw, _) = self.viewport;
            let x = (position.0 as f64 / dpr) as f32;
            let y = (position.1 as f64 / dpr) as f32;
            rect()
                .position(Position::new_absolute().left(x.min(vw - 300.0).max(6.0)).top(y + 6.0))
                .layer(Layer::Relative(10))
                .interactive(Interactive::No)
                .child(
                    PopupPresence::inline(true).animate_on_mount(true).key(seq).child(
                        surface_glass(10.0).child(
                            rect()
                                .max_width(Size::px(300.0))
                                .padding(Gaps::new(8.0, 11.0, 8.0, 11.0))
                                .direction(Direction::Horizontal)
                                .cross_align(Alignment::Center)
                                .spacing(8.0)
                                .child(
                                    crate::ui::kit::Icon::new("warning")
                                        .size(crate::ui::kit::IconSize::Small)
                                        .role(ThemeRole::Warning),
                                )
                                .child(
                                    label()
                                        .text(message)
                                        .font_size(12.5)
                                        .color(theme.color(ThemeRole::Text)),
                                ),
                        ),
                    ),
                )
        });

        rect()
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .layer(Layer::Relative(9))
            .interactive(Interactive::No)
            .maybe_child(validation_el)
            .maybe_child(tooltip_el)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
