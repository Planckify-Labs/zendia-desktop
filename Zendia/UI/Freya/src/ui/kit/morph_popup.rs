/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`MorphPopup`]: a panel that morphs out of the button that opened it and back into it, as the gallery's menu does
//! (LiquidGlassMotion.md §6.5, SwiftUI's `glassEffectID`).

use crate::ui::liquid_glass::{GlassGroup, GroupShape, use_glass_appearance};
use crate::ui::theme::POPUP_OVERLAY_LEVEL;
use freya::prelude::*;

/// How long a morph between the button and the panel takes to land (`MORPH_OPEN`, slowed with glass's motion).
const MORPH_SETTLE_SECS: f32 = 0.42;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Closed,
    /// A glass shape on the button, the frame before it grows.
    Seed,
    /// The panel's shape growing out of the button.
    Growing,
    /// The panel itself, with its content.
    Settled,
    /// The panel's shape without its content, the frame before it goes back.
    Unsettled,
    /// The panel's shape going back into the button.
    Shrinking,
}

/// A popup anchored to a button that morphs out of it: a glass shape on the button grows into the panel's shape on
/// glass's morph spring, then the panel lands on it with its content; closing, the content goes and the shape shrinks
/// back into the button. With Reduce Motion it just appears and goes.
///
/// The content is the panel as it rests, with its own glass not popping in (it lands from the morph): give it
/// `.pops_in(false)` (or `surface_glass(..).pops_in(false)`). Its `size` should be the panel's laid-out size, so the
/// shape lands on it; measure the panel and pass what it measured. Coordinates are the window's.
#[derive(Clone, PartialEq)]
pub struct MorphPopup {
    open: bool,
    anchor: (f32, f32, f32, f32),
    origin: (f32, f32),
    size: (f32, f32),
    radius: f32,
    animate_on_mount: bool,
    content: Option<Element>,
    on_dismiss: Option<EventHandler<()>>,
    on_escape: Option<EventHandler<()>>,
    key: DiffKey,
}

impl KeyExt for MorphPopup {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl MorphPopup {
    /// `anchor` is the button (x, y, width, height); `origin` and `size` the panel's box.
    pub fn new(open: bool, anchor: (f32, f32, f32, f32), origin: (f32, f32), size: (f32, f32)) -> Self {
        Self {
            open,
            anchor,
            origin,
            size,
            radius: 16.0,
            animate_on_mount: false,
            content: None,
            on_dismiss: None,
            on_escape: None,
            key: DiffKey::None,
        }
    }

    /// The panel's corner radius, as its glass has it.
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// Plays the growing morph immediately when first mounted open (used by lazily mounted overlays).
    pub fn animate_on_mount(mut self, enabled: bool) -> Self {
        self.animate_on_mount = enabled;
        self
    }

    /// The panel at rest (shown once the morph lands).
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_element());
        self
    }

    /// A press outside the open panel.
    pub fn on_dismiss(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_dismiss = Some(handler.into());
        self
    }

    /// Escape while it's open.
    pub fn on_escape(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_escape = Some(handler.into());
        self
    }
}

impl Component for MorphPopup {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let open = self.open;
        let starts_open = open && !self.animate_on_mount;
        let mut stage = use_state(|| if starts_open { Stage::Settled } else { Stage::Closed });
        let mut was_open = use_state(|| starts_open || !open);
        let mut generation = use_state(|| 0u64);
        if *was_open.peek() != open {
            was_open.set(open);
            let next = generation.peek().wrapping_add(1);
            generation.set(next);
            let scale = crate::ui::liquid_glass::motion::time_scale().max(0.01);
            let settle = std::time::Duration::from_secs_f32(MORPH_SETTLE_SECS / scale);
            if reduce_motion {
                stage.set(if open { Stage::Settled } else { Stage::Closed });
            } else if open {
                stage.set(Stage::Seed);
                spawn(async move {
                    timer(std::time::Duration::from_millis(16)).await;
                    if *generation.peek() != next {
                        return;
                    }
                    stage.set(Stage::Growing);
                    timer(settle).await;
                    if *generation.peek() == next {
                        stage.set(Stage::Settled);
                    }
                });
            } else {
                stage.set(Stage::Unsettled);
                spawn(async move {
                    timer(std::time::Duration::from_millis(16)).await;
                    if *generation.peek() != next {
                        return;
                    }
                    stage.set(Stage::Shrinking);
                    timer(settle).await;
                    if *generation.peek() == next {
                        stage.set(Stage::Closed);
                    }
                });
            }
        }

        let current = *stage.read();
        if current == Stage::Closed {
            return rect().into_element();
        }

        let (ox, oy) = self.origin;
        let (pw, ph) = self.size;
        let body: Element = if current == Stage::Settled {
            rect()
                .position(Position::new_global().left(ox).top(oy))
                // Presses on the panel stay on it; the backdrop closes it.
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .maybe_child(self.content.clone())
                .into_element()
        } else {
            let (ax, ay, aw, ah) = self.anchor;
            let (aw, ah) = (aw.max(1.0), ah.max(1.0));
            let left = ax.min(ox);
            let top = ay.min(oy);
            let right = (ax + aw).max(ox + pw);
            let bottom = (ay + ah).max(oy + ph);
            let button = GroupShape::new("morph-button", ax - left, ay - top, aw, ah);
            let panel = GroupShape::new("morph-panel", ox - left, oy - top, pw, ph).radius(self.radius);
            let shape = match current {
                Stage::Seed => button,
                Stage::Growing => panel.out_of("morph-button"),
                Stage::Unsettled => panel,
                _ => button.out_of("morph-panel"),
            };
            rect()
                .position(Position::new_global().left(left).top(top))
                .interactive(Interactive::No)
                .child(
                    GlassGroup::new(right - left, bottom - top)
                        .surface(true)
                        .shape(shape)
                        .key("morph-popup-group"),
                )
                .into_element()
        };

        let on_dismiss = self.on_dismiss.clone();
        let on_escape = self.on_escape.clone();
        rect()
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            // Only an open panel takes clicks outside it; while it goes, clicks go through.
            .interactive(if open { Interactive::Yes } else { Interactive::No })
            .on_mouse_down(move |e: Event<MouseEventData>| {
                e.stop_propagation();
                if let Some(cb) = &on_dismiss {
                    cb.call(());
                }
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if open
                    && e.key == Key::Named(NamedKey::Escape)
                    && let Some(cb) = &on_escape
                {
                    cb.call(());
                }
            })
            .child(body)
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
