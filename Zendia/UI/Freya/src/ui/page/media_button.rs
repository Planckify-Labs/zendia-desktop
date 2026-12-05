// Copyright (c) 2026-present, the Zendia developers.
//
// SPDX-License-Identifier: BSD-2-Clause

//! The download button over videos, inside the video's top right corner. It appears whole, then settles faint so it
//! does not distract from the picture, and comes back whole while the pointer is on it. It names the best quality the
//! look-up found ("Download video · 1080p"); a press downloads it at once, its arrow opens a menu of every quality and
//! the full panel, and after a press it says what it did. Over a small player it is only its icon and ✕. It follows
//! the page's look (dark over a dark page).

use crate::ui::core_view::use_core;
use crate::ui::kit::{Icon, IconSize};
use crate::ui::theme::{CHROME_OVERLAY_LEVEL, motion, use_theme};
use freya::animation::*;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::downloads::format_bytes;
use zendia_browser_core::downloads::video::ButtonLookup;

/// Where the video is, in the page area's coordinates, and what the button knows about it.
#[derive(Clone, PartialEq)]
pub struct MediaButton {
    pub video: (f32, f32, f32, f32),
    /// The file's own label, when the video plays a file ("Download video · 720p").
    pub file_label: Option<String>,
    pub is_video: bool,
    pub protected: bool,
    pub page_dark: Option<bool>,
    /// The corner free of the page's own buttons: `top-right`, `top-left`, `bottom-right` or `bottom-left`.
    pub corner: String,
    /// The page area's height (a bottom corner is placed from the bottom).
    pub area_height: f32,
    pub lookup: Option<ButtonLookup>,
    pub feedback: Option<String>,
    /// The pointer is on the button (it then shows whole, and stays while the page has lost the pointer).
    pub hovered: State<bool>,
}

const HEIGHT: f32 = 30.0;
const INSET: f32 = 10.0;
const FAINT: f32 = 0.5;
/// Under this width the button is only its icon and ✕.
const COMPACT_BELOW: f32 = 360.0;

impl Component for MediaButton {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut menu_open = use_state(|| false);
        let whole = *self.hovered.read() || *menu_open.read();
        // Appears whole, settles faint; whole again while pointed at.
        let opacity = use_animation_with_dependencies(&whole, |conf, w| {
            conf.on_creation(OnCreation::Run);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *w { (FAINT, 1.0) } else { (1.0, FAINT) };
            AnimNum::new(from, to)
                .duration(motion::FLOAT_IN)
                .function(Function::Cubic)
                .ease(Ease::Out)
        });
        let (vx, vy, vw, vh) = self.video;
        let at_bottom = self.corner.starts_with("bottom");
        let at_left = self.corner.ends_with("left");
        let compact = vw < COMPACT_BELOW;
        let mut hovered = self.hovered;
        let dark = self.page_dark.unwrap_or(theme.scheme.is_dark());
        let (bg, fg, accent) = if self.protected {
            (
                Color::from_argb(235, 60, 60, 64),
                Color::from_rgb(220, 220, 224),
                Color::from_rgb(150, 150, 156),
            )
        } else if dark {
            (
                Color::from_argb(235, 28, 28, 32),
                Color::from_rgb(240, 240, 244),
                Color::from_rgb(64, 196, 120),
            )
        } else {
            (
                Color::from_argb(240, 250, 250, 252),
                Color::from_rgb(24, 24, 28),
                Color::from_rgb(28, 150, 84),
            )
        };
        let what = if self.is_video {
            "Download video"
        } else {
            "Download sound"
        };
        let text = if self.protected {
            "Protected video · can't be saved".to_string()
        } else if let Some(f) = &self.feedback {
            f.clone()
        } else if let Some(l) = &self.file_label {
            l.clone()
        } else {
            match self
                .lookup
                .as_ref()
                .and_then(ButtonLookup::best_label)
                .filter(|_| self.is_video)
            {
                Some(best) => format!("{what} · {best}"),
                None => what.to_string(),
            }
        };
        let picks = match &self.lookup {
            Some(ButtonLookup::Ready { picks, .. }) if self.file_label.is_none() && !self.protected => picks.clone(),
            _ => Vec::new(),
        };
        let (press_core, hide_core) = (core.clone(), core.clone());
        let protected = self.protected;
        let main = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .height(Size::fill())
            .cursor(if protected {
                CursorIcon::Default
            } else {
                CursorIcon::Pointer
            })
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(text.clone())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if !protected {
                    press_core.invoke_or_log(Command::DownloadVideoButton);
                }
            })
            .child(
                Icon::new(if protected { "lock" } else { "downloads" })
                    .size(IconSize::Regular)
                    .color(accent),
            )
            .maybe_child((!compact).then(|| {
                label()
                    .font_size(12.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(fg)
                    .text(text.clone())
                    .into_element()
            }));
        let divider = || {
            rect()
                .width(Size::px(1.0))
                .height(Size::px(16.0))
                .background(fg.with_a(40))
                .into_element()
        };
        let arrow = (!picks.is_empty()).then(|| {
            rect()
                .width(Size::px(24.0))
                .height(Size::fill())
                .main_align(Alignment::center())
                .cross_align(Alignment::center())
                .cursor(CursorIcon::Pointer)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Every quality")
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    let open = *menu_open.peek();
                    menu_open.set(!open);
                })
                .child(label().font_size(11.0).color(fg.with_a(190)).text("▾"))
                .into_element()
        });
        let close = rect()
            .width(Size::px(24.0))
            .height(Size::fill())
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .cursor(CursorIcon::Pointer)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Hide on this video")
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                hovered.set(false);
                menu_open.set(false);
                hide_core.invoke_or_log(Command::DownloadVideoButtonHide);
            })
            .child(label().font_size(12.0).color(fg.with_a(150)).text("✕"));
        let mut pill = rect()
            .height(Size::px(HEIGHT))
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .corner_radius(CornerRadius::new_all(HEIGHT / 2.0))
            .background(bg)
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(fg.with_a(50)),
            )
            .shadow(Shadow::new().y(2.0).blur(12.0).color(Color::from_argb(90, 0, 0, 0)))
            .child(main);
        if let Some(a) = arrow {
            pill = pill.child(divider()).child(a);
        }
        let pill = pill.child(divider()).child(close);
        // The menu: each quality with its size (the best first), then the full panel.
        let menu = (*menu_open.read() && !picks.is_empty()).then(|| {
            let mut rows: Vec<Element> = Vec::new();
            for p in &picks {
                let (c, id) = (core.clone(), p.id.clone());
                let size = p.estimate.map(format_bytes).unwrap_or_default();
                rows.push(menu_row(&p.label, &size, fg, menu_open, move || {
                    c.invoke_or_log(Command::DownloadVideoButtonPick { pick: id.clone() });
                }));
            }
            rows.push(
                rect()
                    .width(Size::fill())
                    .height(Size::px(1.0))
                    .background(fg.with_a(30))
                    .into_element(),
            );
            let c = core.clone();
            rows.push(menu_row(
                "All qualities and subtitles…",
                "",
                fg,
                menu_open,
                move || {
                    c.invoke_or_log(Command::DownloadVideoButtonPick { pick: "all".into() });
                },
            ));
            rect()
                .width(Size::px(230.0))
                .padding(Gaps::new_all(5.0))
                .spacing(1.0)
                .corner_radius(CornerRadius::new_all(10.0))
                .background(bg)
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(fg.with_a(50)),
                )
                .shadow(Shadow::new().y(4.0).blur(16.0).color(Color::from_argb(100, 0, 0, 0)))
                .children(rows)
                .into_element()
        });
        // Inside the video, in the corner free of the page's own buttons (the top right as a rule). From a bottom
        // corner the menu opens upwards.
        let position = if at_bottom {
            Position::new_absolute()
                .left(vx + INSET)
                .bottom((self.area_height - (vy + vh) + INSET).max(0.0))
        } else {
            Position::new_absolute().left(vx + INSET).top(vy + INSET)
        };
        let align = if at_left { Alignment::Start } else { Alignment::End };
        let mut stack = rect()
            .on_pointer_over(move |_| hovered.set(true))
            .on_pointer_out(move |_| hovered.set(false))
            .spacing(6.0)
            .cross_align(align.clone());
        stack = if at_bottom {
            stack.maybe_child(menu).child(pill)
        } else {
            stack.child(pill).maybe_child(menu)
        };
        rect()
            .layer(Layer::OverlayLevel(CHROME_OVERLAY_LEVEL))
            .position(position)
            .width(Size::px((vw - 2.0 * INSET).max(0.0)))
            .cross_align(align)
            .opacity(opacity.get().value())
            .child(stack)
    }
}

fn menu_row(title: &str, size: &str, fg: Color, mut menu_open: State<bool>, on: impl Fn() + 'static) -> Element {
    rect()
        .width(Size::fill())
        .height(Size::px(28.0))
        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
        .corner_radius(CornerRadius::new_all(6.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .cursor(CursorIcon::Pointer)
        .a11y_role(AccessibilityRole::Button)
        .a11y_alt(title.to_string())
        .on_press(move |e: Event<PressEventData>| {
            e.stop_propagation();
            menu_open.set(false);
            on();
        })
        .child(
            label()
                .width(Size::flex(1.0))
                .font_size(12.0)
                .color(fg)
                .text(title.to_string()),
        )
        .child(label().font_size(11.5).color(fg.with_a(150)).text(size.to_string()))
        .into_element()
}
