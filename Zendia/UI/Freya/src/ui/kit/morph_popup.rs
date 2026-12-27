/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`MorphPopup`]: a panel that morphs out of the button that opened it and back into it, as the gallery's menu does
//! (LiquidGlassMotion.md §6.5, SwiftUI's `glassEffectID`).

use super::popup_presence::use_closing_press;
use crate::ui::chrome::menus::AnchorRect;
use crate::ui::liquid_glass::spring::{EASE, use_transition};
use crate::ui::liquid_glass::{GlassGroup, GlassLanding, GroupShape, use_glass_appearance, use_provide_glass_landing};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, motion};
use freya::prelude::*;
use std::time::Duration;

/// How long a morph between the button and the panel takes to land (`MORPH_OPEN`, slowed with glass's motion).
const MORPH_SETTLE_SECS: f32 = 0.42;

/// When the panel's content begins to show. The shape is most of its size by then, and it is all there before it lands.
const CONTENT_DELAY_SECS: f32 = 0.12;
/// How long the content takes to show.
const CONTENT_IN_SECS: f32 = 0.2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    Closed,
    /// A glass shape on the button, the frame before it grows.
    Seed,
    /// The panel's shape growing out of the button, its content fading in.
    Growing,
    /// The panel itself.
    Settled,
    /// The panel's shape without its content, the frame before it goes back.
    Unsettled,
    /// The panel's shape going back into the button.
    Shrinking,
}

/// A popup anchored to a button that morphs out of it: a glass shape on the button grows into the panel's shape on
/// glass's morph spring while the panel's content fades in, then the panel's own glass takes over from the shape;
/// closing, the content goes and the shape shrinks back into the button. With Reduce Motion it just appears and goes.
///
/// The content is the panel as it rests, with its own glass not popping in (it lands from the morph): give it
/// `.pops_in(false)` (or `surface_glass(..).pops_in(false)`), and no fade of its own: glass in an element that fades has
/// nothing behind it to frost. Its `size` should be the panel's laid-out size, so the shape lands on it; measure the
/// panel, which is laid out from the first frame on, and pass what it measured. Coordinates are the window's.
#[derive(Clone, PartialEq)]
pub struct MorphPopup {
    open: bool,
    anchor: (f32, f32, f32, f32),
    origin: (f32, f32),
    size: (f32, f32),
    radius: f32,
    animate_on_mount: bool,
    content: Option<Element>,
    content_seq: u64,
    on_content_in: Option<EventHandler<()>>,
    other_buttons: Vec<AnchorRect>,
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
            content_seq: 0,
            on_content_in: None,
            other_buttons: Vec::new(),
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

    /// The panel at rest.
    pub fn content(self, content: impl IntoElement) -> Self {
        self.maybe_content(Some(content))
    }

    /// The panel at rest, if there's anything to show.
    pub fn maybe_content(mut self, content: Option<impl IntoElement>) -> Self {
        self.content = content.map(IntoElement::into_element);
        self
    }

    /// What the panel shows, by number: while it's open, another number fades the new content in.
    pub fn content_seq(mut self, seq: u64) -> Self {
        self.content_seq = seq;
        self
    }

    /// Called when the content begins to show, for what moves in along with it.
    pub fn on_content_in(mut self, handler: impl Into<EventHandler<()>>) -> Self {
        self.on_content_in = Some(handler.into());
        self
    }

    /// Buttons besides `anchor` that open and close it.
    pub fn other_buttons(mut self, buttons: Vec<AnchorRect>) -> Self {
        self.other_buttons = buttons;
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
        let appearance = use_glass_appearance();
        let reduce_motion = appearance.reduce_motion;
        let open = self.open;
        let starts_open = open && !self.animate_on_mount;
        let mut stage = use_state(|| if starts_open { Stage::Settled } else { Stage::Closed });
        let mut was_open = use_state(|| starts_open || !open);
        let mut generation = use_state(|| 0u64);
        let mut content_in = use_state(|| starts_open);
        let mut content = use_transition(if starts_open { 1.0 } else { 0.0 });
        let mut content_seq = use_state(|| self.content_seq);
        let mut seen = use_state(|| None);
        let closing = use_closing_press();
        if !appearance.window_focused && closing.lasts() {
            closing.end();
        }
        if *was_open.peek() != open {
            was_open.set(open);
            let next = generation.peek().wrapping_add(1);
            generation.set(next);
            let scale = crate::ui::liquid_glass::motion::time_scale().max(0.01);
            let seconds = move |seconds: f32| Duration::from_secs_f32(seconds / scale);
            let on_content_in = self.on_content_in.clone();
            let mut show_content = move || {
                content_in.set(true);
                if let Some(handler) = &on_content_in {
                    handler.call(());
                }
            };
            content_in.set(false);
            content.set(0.0, 0.0, EASE);
            if !open {
                seen.set_if_modified(None);
            }
            if open && reduce_motion {
                stage.set(Stage::Settled);
                spawn(async move {
                    if *generation.peek() == next {
                        show_content();
                    }
                });
            } else if open {
                stage.set(Stage::Seed);
                spawn(async move {
                    timer(Duration::from_millis(16)).await;
                    if *generation.peek() != next {
                        return;
                    }
                    stage.set(Stage::Growing);
                    timer(seconds(CONTENT_DELAY_SECS)).await;
                    if *generation.peek() != next {
                        return;
                    }
                    show_content();
                    timer(seconds(MORPH_SETTLE_SECS - CONTENT_DELAY_SECS)).await;
                    if *generation.peek() == next {
                        stage.set(Stage::Settled);
                    }
                });
            } else if reduce_motion {
                stage.set(Stage::Closed);
            } else {
                stage.set(Stage::Unsettled);
                spawn(async move {
                    timer(Duration::from_millis(16)).await;
                    if *generation.peek() != next {
                        return;
                    }
                    stage.set(Stage::Shrinking);
                    timer(seconds(MORPH_SETTLE_SECS)).await;
                    if *generation.peek() == next {
                        stage.set(Stage::Closed);
                    }
                });
            }
        }

        let current = *stage.read();
        let dismissing = closing.lasts();
        if current == Stage::Closed && !dismissing {
            return rect().into_element();
        }
        if *content_seq.peek() != self.content_seq {
            content_seq.set(self.content_seq);
            content.set(0.0, 0.0, EASE);
        }
        if *content_in.read() {
            content.set(1.0, CONTENT_IN_SECS, EASE);
        }
        let shown = content.value();

        let (ox, oy) = self.origin;
        let (pw, ph) = self.size;
        let landed = current == Stage::Settled;
        let panel = matches!(current, Stage::Seed | Stage::Growing | Stage::Settled).then(|| {
            rect()
                .position(Position::new_global().left(ox).top(oy))
                .offset_y(motion::CONTENT_IN_Y * (1.0 - shown))
                // Presses on the panel stay on it; the backdrop closes it.
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .maybe_child(self.content.clone())
        });
        let shape = (!landed && current != Stage::Closed).then(|| {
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
                        .spacing(0.0)
                        .notes(seen)
                        .shape(shape)
                        .key("morph-popup-group"),
                )
        });

        let (x, y, width, height) = self.anchor;
        let button = AnchorRect { x, y, width, height };
        let others = self.other_buttons.clone();
        let on_dismiss = self.on_dismiss.clone();
        let on_escape = self.on_escape.clone();
        let backdrop = closing.held_by(rect());
        backdrop
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            // Only an open panel takes clicks outside it; while it goes, clicks go through.
            .interactive(if open || dismissing {
                Interactive::Yes
            } else {
                Interactive::No
            })
            .on_mouse_down(move |e: Event<MouseEventData>| {
                e.stop_propagation();
                if !open {
                    closing.end();
                    return;
                }
                closing.begin(others.iter().copied().chain([button]), &e);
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
            // Each in a place that stays, so that the panel isn't built anew as it lands.
            .child(rect().key("morph-shape").maybe_child(shape))
            .child(LandingPanel {
                landed,
                content: shown,
                seen,
                panel: panel.map(IntoElement::into_element),
            })
            .into_element()
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The panel, told how far it has landed. Reading `seen` here (only while `!landed`) avoids re-rendering the
/// parent `MorphPopup` and `GlassGroup` on every adaptation ease frame.
#[derive(Clone, PartialEq)]
struct LandingPanel {
    landed: bool,
    content: f32,
    seen: State<Option<crate::ui::liquid_glass::adapt::Underneath>>,
    panel: Option<Element>,
}

impl Component for LandingPanel {
    fn render(&self) -> impl IntoElement {
        let seen = if self.landed { None } else { *self.seen.read() };
        use_provide_glass_landing(GlassLanding {
            landed: self.landed,
            content: self.content,
            seen,
        });
        rect().maybe_child(self.panel.clone())
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&"morph-panel")
    }
}
