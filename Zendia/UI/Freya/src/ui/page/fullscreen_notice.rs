/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Top-edge Liquid Glass notices for DOM/page fullscreen, keyboard lock, and pointer lock.
//!
//! Texts and timings follow Firefox 160 (`browser-fullScreenAndPointerLock.js`, `greprefs.js`, `browser.ftl`):
//! - Page fullscreen: appears after `500 ms` (`full-screen-api.warning.delay`), stays `3000 ms` (`warning.timeout`),
//!   or `4000 ms` when keyboard lock is active (`keyboardlock-warning.timeout`). Re-appears after `500 ms` when the
//!   pointer reaches the top edge, and hides once the pointer leaves `bottom + 50 px`.
//! - Pointer lock: appears immediately (`0 ms` delay) for `3000 ms` (`pointer-lock-api.warning.timeout`), superseded
//!   whenever DOM fullscreen is active.

use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, surface_glass, use_interactive_feedback, use_surface_theme};
use crate::ui::liquid_glass::motion::tokens as glass_motion;
use crate::ui::liquid_glass::spring::use_spring_spec;
use crate::ui::liquid_glass::{Corners, use_glass_appearance};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::fullscreen::{FullscreenNoticeKind, NOTICE_HOVER_BOTTOM_SLACK_PX, NOTICE_TOP_EDGE_PX};

const NOTICE_TOP_OFFSET_PX: f32 = 18.0;
const NOTICE_RADIUS_PX: f32 = 16.0;

/// Floating top-center notice for DOM fullscreen, keyboard lock, and pointer lock.
#[derive(Clone, PartialEq)]
pub struct FullscreenNoticeLayer {
    /// Overrides timer-driven visibility for deterministic UI gallery previews.
    pub pinned_visible: Option<bool>,
}

impl Default for FullscreenNoticeLayer {
    fn default() -> Self {
        Self::new()
    }
}

impl FullscreenNoticeLayer {
    pub fn new() -> Self {
        Self { pinned_visible: None }
    }

    pub fn pinned(mut self, visible: bool) -> Self {
        self.pinned_visible = Some(visible);
        self
    }
}

impl Component for FullscreenNoticeLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;

        let active_notice = core
            .read_slices(crate::ui::core_view::SliceMask::LAYOUT)
            .fullscreen
            .active_notice();

        let mut shown = use_state(|| self.pinned_visible.unwrap_or(false));
        let mut shown_from_top_edge = use_state(|| false);
        let mut top_edge_armed = use_state(|| false);
        let mut last_seq = use_state(|| None::<u64>);
        let mut timer_gen = use_state(|| 0u64);
        let mut last_notice = use_state(|| active_notice.clone());
        let mut shell_origin = use_state(|| (0.0f32, 0.0f32));
        let mut notice_rect = use_state(|| (0.0f32, 0.0f32, 0.0f32, 0.0f32));

        if let Some(pinned) = self.pinned_visible {
            let target = pinned && active_notice.is_some();
            shown.set_if_modified(target);
            if active_notice.is_some() && *last_notice.peek() != active_notice {
                last_notice.set(active_notice.clone());
            }
        } else {
            let current_seq = active_notice.as_ref().map(|n| n.seq);
            if *last_seq.peek() != current_seq {
                last_seq.set(current_seq);
                let next_gen = timer_gen.peek().wrapping_add(1);
                timer_gen.set(next_gen);
                top_edge_armed.set_if_modified(false);
                shown_from_top_edge.set_if_modified(false);

                if let Some(notice) = active_notice.clone() {
                    last_notice.set(Some(notice.clone()));
                    let delay = notice.delay;
                    let timeout = notice.timeout;
                    if delay.is_zero() {
                        shown.set_if_modified(true);
                        spawn(async move {
                            timer(timeout).await;
                            if *timer_gen.peek() == next_gen {
                                shown.set_if_modified(false);
                            }
                        });
                    } else {
                        shown.set_if_modified(false);
                        spawn(async move {
                            timer(delay).await;
                            if *timer_gen.peek() != next_gen {
                                return;
                            }
                            shown.set_if_modified(true);
                            timer(timeout).await;
                            if *timer_gen.peek() == next_gen {
                                shown.set_if_modified(false);
                            }
                        });
                    }
                } else {
                    shown.set_if_modified(false);
                }
            } else if active_notice.is_some() && *last_notice.peek() != active_notice {
                last_notice.set(active_notice.clone());
            }
        }

        let is_shown = *shown.read();
        // Glass's popup springs: it grows in on `MORPH_OPEN` (a little past full and back) and goes on `MORPH_CLOSE`.
        let mut presence_spring = use_spring_spec(
            if is_shown { 1.0 } else { 0.0 },
            glass_motion::MORPH_OPEN.motion(reduce_motion),
        );
        let mut spring_target = use_state(|| is_shown);
        if *spring_target.peek() != is_shown {
            spring_target.set(is_shown);
            let spec = if is_shown {
                glass_motion::MORPH_OPEN
            } else {
                glass_motion::MORPH_CLOSE
            };
            presence_spring.spec(spec.motion(reduce_motion));
            presence_spring.set(if is_shown { 1.0 } else { 0.0 }, false, None);
        }
        let spring_value = presence_spring.value();

        let (presence, grow) = if self.pinned_visible.is_some() {
            let p = if is_shown { 1.0 } else { 0.0 };
            (p, p)
        } else {
            (spring_value.clamp(0.0, 1.0), spring_value)
        };

        let notice_for_move = active_notice.clone();
        let pinned_mode = self.pinned_visible.is_some();
        let on_global_pointer_move = move |e: Event<PointerEventData>| {
            if pinned_mode {
                return;
            }
            let Some(notice) = notice_for_move.as_ref() else {
                return;
            };
            if !notice.reveals_at_top_edge() {
                return;
            }
            let (_, oy) = *shell_origin.peek();
            let y = e.global_location().y as f32 - oy;

            if !*shown.peek() {
                if (0.0..=NOTICE_TOP_EDGE_PX).contains(&y) {
                    if !*top_edge_armed.peek() {
                        top_edge_armed.set(true);
                        let next_gen = timer_gen.peek().wrapping_add(1);
                        timer_gen.set(next_gen);
                        let delay = notice.delay;
                        let timeout = notice.timeout;
                        spawn(async move {
                            timer(delay).await;
                            if *timer_gen.peek() != next_gen {
                                return;
                            }
                            top_edge_armed.set_if_modified(false);
                            shown_from_top_edge.set_if_modified(true);
                            shown.set_if_modified(true);
                            timer(timeout).await;
                            if *timer_gen.peek() == next_gen {
                                shown.set_if_modified(false);
                                shown_from_top_edge.set_if_modified(false);
                            }
                        });
                    }
                } else if *top_edge_armed.peek() {
                    let next_gen = timer_gen.peek().wrapping_add(1);
                    timer_gen.set(next_gen);
                    top_edge_armed.set_if_modified(false);
                }
            } else if *shown_from_top_edge.peek() {
                let (_, ny, _, nh) = *notice_rect.peek();
                let bottom = if nh > 1.0 {
                    (ny - oy) + nh
                } else {
                    NOTICE_TOP_OFFSET_PX + 48.0
                };
                if y > bottom + NOTICE_HOVER_BOTTOM_SLACK_PX {
                    let next_gen = timer_gen.peek().wrapping_add(1);
                    timer_gen.set(next_gen);
                    shown.set_if_modified(false);
                    shown_from_top_edge.set_if_modified(false);
                }
            }
        };

        let tracks_top_edge = !pinned_mode && active_notice.as_ref().is_some_and(|n| n.reveals_at_top_edge());
        let display_notice = active_notice.or_else(|| (presence > 0.01).then(|| last_notice.read().clone()).flatten());

        let notice_card = display_notice.as_ref().filter(|_| presence > 0.01).map(|notice| {
            let slide_y = if reduce_motion { 0.0 } else { -10.0 * (1.0 - presence) };
            let scale = if reduce_motion { 1.0 } else { 0.9 + 0.1 * grow };
            let icon_name = match &notice.kind {
                FullscreenNoticeKind::PageFullscreen {
                    keyboard_locked: true, ..
                } => "keyboard",
                FullscreenNoticeKind::PageFullscreen {
                    keyboard_locked: false, ..
                } => "fullscreen",
                FullscreenNoticeKind::PointerLock { .. } => "info",
            };
            let exit_label = notice.exit_button_label();
            let card_interactive = is_shown && exit_label.is_some();
            let domain = notice.domain().map(str::to_string);
            let suffix = notice.message_suffix();
            let text_color = theme.color(ThemeRole::Text);
            let muted_color = theme.color(ThemeRole::TextMuted);
            let icon_role = if notice.is_keyboard_locked() {
                ThemeRole::Warning
            } else {
                ThemeRole::Accent
            };
            let exit_core = core.clone();

            rect()
                .width(Size::percent(100.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::center())
                .padding(Gaps::new(NOTICE_TOP_OFFSET_PX, 16.0, 0.0, 16.0))
                // Only fullscreen notices have an interactive Exit button; pointer-lock notices stay inert so clicks
                // and hover always pass straight through to the game canvas underneath.
                .interactive(if card_interactive {
                    Interactive::Yes
                } else {
                    Interactive::No
                })
                .child(
                    rect()
                        .offset_y(slide_y)
                        .scale(scale)
                        .interactive(if card_interactive {
                            Interactive::Yes
                        } else {
                            Interactive::No
                        })
                        .on_sized(move |e: Event<SizedEventData>| {
                            let next = (e.area.min_x(), e.area.min_y(), e.area.width(), e.area.height());
                            if *notice_rect.peek() != next {
                                notice_rect.set(next);
                            }
                        })
                        .child(
                            surface_glass(NOTICE_RADIUS_PX).pops_in(false).presence(presence).child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(12.0)
                                    .padding(Gaps::new(10.0, 14.0, 10.0, 14.0))
                                    .child(
                                        Icon::new(icon_name)
                                            .size(IconSize::Regular)
                                            .role(icon_role)
                                            .on_glass(true),
                                    )
                                    .child(
                                        rect()
                                            .direction(Direction::Horizontal)
                                            .cross_align(Alignment::center())
                                            .maybe_child(domain.map(|host| {
                                                label()
                                                    .text(host)
                                                    .font_size(13.5)
                                                    .font_weight(FontWeight::SEMI_BOLD)
                                                    .color(text_color)
                                                    .max_lines(1)
                                            }))
                                            .child(
                                                label()
                                                    .text(suffix)
                                                    .font_size(13.5)
                                                    .color(if notice.domain().is_some() {
                                                        muted_color
                                                    } else {
                                                        text_color
                                                    })
                                                    .max_lines(1),
                                            ),
                                    )
                                    .maybe_child(exit_label.map(|btn_label| {
                                        FullscreenExitButton {
                                            label: btn_label,
                                            on_press: EventHandler::new(move |_| {
                                                exit_core.invoke_or_log(Command::FullscreenExitDom);
                                            }),
                                        }
                                        .into_element()
                                    })),
                            ),
                        ),
                )
        });

        // Only fullscreen notices carry an Exit button; pointer-lock notices stay non-interactive so they never
        // intercept clicks or hover over the locked page.
        let notice_has_exit_button = display_notice.as_ref().is_some_and(|n| n.exit_button_label().is_some());
        let notice_interactive = notice_card.is_some() && is_shown && notice_has_exit_button;
        let base = rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_absolute().left(0.0).top(0.0))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .interactive(if notice_interactive {
                Interactive::Yes
            } else {
                Interactive::No
            })
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.min_x(), e.area.min_y());
                if *shell_origin.peek() != next {
                    shell_origin.set(next);
                }
            })
            .maybe_child(notice_card);
        if tracks_top_edge {
            base.on_global_pointer_move(on_global_pointer_move)
        } else {
            base
        }
    }
}

/// Interactive pill button inside the fullscreen notice (`Exit Full Screen (Esc)`).
#[derive(Clone, PartialEq)]
struct FullscreenExitButton {
    label: &'static str,
    on_press: EventHandler<()>,
}

impl Component for FullscreenExitButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let on_press = self.on_press.clone();

        let (bg, border) = match theme.scheme {
            ResolvedScheme::Dark => {
                if feedback.is_hovered() {
                    (Color::from_argb(56, 255, 255, 255), Color::from_argb(72, 255, 255, 255))
                } else {
                    (Color::from_argb(34, 255, 255, 255), Color::from_argb(50, 255, 255, 255))
                }
            }
            ResolvedScheme::Light => {
                if feedback.is_hovered() {
                    (Color::from_argb(36, 15, 20, 32), Color::from_argb(55, 15, 20, 32))
                } else {
                    (Color::from_argb(20, 15, 20, 32), Color::from_argb(38, 15, 20, 32))
                }
            }
        };

        let base = rect()
            .direction(Direction::Horizontal)
            .cross_align(Alignment::center())
            .spacing(6.0)
            .padding(Gaps::new(5.0, 10.0, 5.0, 10.0))
            .corner_radius(CornerRadius::new_all(9.0))
            .background(bg)
            .border(Border::new().width(1.0).alignment(BorderAlignment::Inner).fill(border))
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(feedback.on_pointer_over())
            .on_pointer_out(feedback.on_pointer_out())
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(press.lift(Corners::Fixed(9.0)))
            .child(
                Icon::new("fullscreen-exit")
                    .size(IconSize::Small)
                    .role(ThemeRole::Text)
                    .on_glass(true),
            )
            .child(
                label()
                    .text(self.label)
                    .font_size(12.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::Text))
                    .max_lines(1),
            );

        press.attach(base, Some(feedback))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;
    use zendia_browser_core::fullscreen::{
        FULLSCREEN_WARNING_DELAY_MS, FULLSCREEN_WARNING_TIMEOUT_MS, FullscreenState, KEYBOARD_LOCK_WARNING_TIMEOUT_MS,
        POINTER_LOCK_WARNING_TIMEOUT_MS,
    };
    use zendia_browser_core::model::TabId;

    #[test]
    fn notice_timings_match_firefox_prefs() {
        let mut fs = FullscreenState::default();
        fs.enter_dom_fullscreen(TabId(1), Some(1), "https://example.com", false);
        let n = fs.active_notice().unwrap();
        assert_eq!(n.delay, Duration::from_millis(FULLSCREEN_WARNING_DELAY_MS));
        assert_eq!(n.timeout, Duration::from_millis(FULLSCREEN_WARNING_TIMEOUT_MS));

        fs.set_keyboard_locked(true);
        let kl = fs.active_notice().unwrap();
        assert_eq!(kl.delay, Duration::from_millis(FULLSCREEN_WARNING_DELAY_MS));
        assert_eq!(kl.timeout, Duration::from_millis(KEYBOARD_LOCK_WARNING_TIMEOUT_MS));

        fs.exit_dom_fullscreen();
        fs.enter_pointer_lock(TabId(1), "https://example.com");
        let pl = fs.active_notice().unwrap();
        assert_eq!(pl.delay, Duration::ZERO);
        assert_eq!(pl.timeout, Duration::from_millis(POINTER_LOCK_WARNING_TIMEOUT_MS));
    }
}
