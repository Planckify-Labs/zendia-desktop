/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Zendia Liquid Glass notification toasts shown when no desktop notification service is available (or fails).
//!
//! Displays site icon, site name (`attribution`), title, body, and a dismiss button. Clicking activates the
//! notification's tab and switches to its space. Notifications with `require_interaction = true` stay up until
//! clicked or dismissed; regular notifications auto-dismiss after 8 seconds, pausing while hovered.

use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, KitChip, surface_glass, use_glass_linger_list, use_surface_theme};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::ThemeRole;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::notifications::{NotificationDelivery, WebNotification};

const TOAST_WIDTH: f32 = 340.0;
const AUTO_DISMISS_DURATION: Duration = Duration::from_secs(8);

/// Stacks active fallback web notifications at the top corner of the page card, away from the sidebar.
#[derive(Clone, PartialEq)]
pub struct WebNotificationHost {
    pub align_left: bool,
}

impl Component for WebNotificationHost {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let fallback_items: Vec<WebNotification> = {
            let model = core.read_slices(crate::ui::core_view::SliceMask::OVERLAYS);
            model
                .web_notifications
                .iter()
                .filter(|n| n.delivery == NotificationDelivery::FallbackToast)
                .cloned()
                .collect()
        };

        // A dismissed toast stays while its glass dematerializes.
        let shown_items = use_glass_linger_list(&fallback_items, |n: &WebNotification| n.id);
        if shown_items.is_empty() {
            return rect().into_element();
        }

        rect()
            .spacing(8.0)
            .cross_align(if self.align_left {
                Alignment::Start
            } else {
                Alignment::End
            })
            .a11y_role(AccessibilityRole::Alert)
            .children(shown_items.into_iter().map(|(notification, open)| {
                let id = notification.id;
                WebNotificationCard {
                    notification,
                    auto_dismiss: open,
                    shown: open,
                    key: DiffKey::from(&("web-notif", id)),
                }
                .into_element()
            }))
            .into_element()
    }
}

fn schedule_auto_dismiss(mut timer_gen: State<u64>, hovered: State<bool>, core: CoreView, id: u64) {
    let next_gen = timer_gen.peek().wrapping_add(1);
    timer_gen.set(next_gen);
    spawn(async move {
        timer(AUTO_DISMISS_DURATION).await;
        if *timer_gen.peek() == next_gen && !*hovered.peek() {
            core.invoke_or_log(Command::WebNotificationDismiss { id, by_user: false });
        }
    });
}

/// One Liquid Glass web notification toast card (also reused by the UI gallery).
#[derive(Clone, PartialEq)]
pub struct WebNotificationCard {
    pub notification: WebNotification,
    /// When `false` (e.g. static gallery fixtures), skip the 8 s auto-dismiss timer.
    pub auto_dismiss: bool,
    /// `false` while it leaves: its glass dematerializes and it takes no input.
    pub shown: bool,
    pub key: DiffKey,
}

impl KeyExt for WebNotificationCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for WebNotificationCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let mut hovered = use_state(|| false);
        let close_hovered_fb = use_interactive_feedback(true);
        let close_hovered_lp = use_liquid_press(true);
        let timer_gen = use_state(|| 0u64);

        let id = self.notification.id;
        let sticky = self.notification.require_interaction;
        let should_auto_dismiss = self.auto_dismiss && !sticky;

        let init_core = core.clone();
        use_hook(move || {
            if should_auto_dismiss {
                schedule_auto_dismiss(timer_gen, hovered, init_core, id);
            }
        });

        let site_name = if self.notification.attribution.trim().is_empty() {
            "Website notification".to_string()
        } else {
            self.notification.attribution.clone()
        };
        let title = if self.notification.title.trim().is_empty() {
            site_name.clone()
        } else {
            self.notification.title.clone()
        };
        let body = self.notification.body.trim().to_string();

        let click_core = core.clone();
        let close_core = core.clone();
        let resume_core = core.clone();

        let icon_tile: Element = if self.notification.icon.is_some() {
            TabFavicon::new(self.notification.icon.clone(), Some("notifications".to_string()))
                .tile(32.0, 18.0, 9.0)
                .into_element()
        } else {
            rect()
                .width(Size::px(32.0))
                .height(Size::px(32.0))
                .corner_radius(CornerRadius::new_all(9.0))
                .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
                .center()
                .child(
                    Icon::new("notifications")
                        .size(IconSize::Regular)
                        .role(ThemeRole::Accent),
                )
                .into_element()
        };

        let sticky_badge = sticky.then(|| {
            rect()
                .height(Size::px(16.0))
                .padding(Gaps::new(0.0, 6.0, 0.0, 6.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(theme.rgba(ThemeRole::Accent).with_alpha(0.16).to_color())
                .center()
                .child(
                    label()
                        .text("Pinned")
                        .font_size(9.5)
                        .font_weight(FontWeight::SEMI_BOLD)
                        .color(theme.color(ThemeRole::Accent)),
                )
        });

        // An extension's notification may have buttons.
        let buttons = (!self.notification.buttons.is_empty()).then(|| {
            rect()
                .direction(Direction::Horizontal)
                .spacing(6.0)
                .margin(Gaps::new(5.0, 0.0, 0.0, 0.0))
                .children(self.notification.buttons.iter().enumerate().map(|(index, text)| {
                    let button_core = core.clone();
                    KitChip::new(text.clone())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let button = index as u32;
                            button_core.invoke_or_log(Command::NotificationButtonClick { id, button });
                        })
                        .into_element()
                }))
        });

        let close_button = close_hovered_lp.attach(
            rect()
                .child(close_hovered_lp.lift(Corners::Fixed(999.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Dismiss notification")
                .width(Size::px(22.0))
                .height(Size::px(22.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(if close_hovered_fb.is_hovered() {
                    theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color()
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(close_hovered_fb.on_pointer_over())
                .on_pointer_out(close_hovered_fb.on_pointer_out())
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    close_core.invoke_or_log(Command::WebNotificationDismiss { id, by_user: true });
                })
                .child(Icon::new("close").size(IconSize::Regular).role(ThemeRole::TextMuted)),
            Some(close_hovered_fb),
        );

        surface_glass(16.0).shown(self.shown).child(
            rect()
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("{site_name}: {title}"))
                .width(Size::px(TOAST_WIDTH))
                .padding(Gaps::new(12.0, 14.0, 12.0, 12.0))
                .spacing(10.0)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Start)
                .cursor(CursorIcon::Pointer)
                .background(if hovered() {
                    theme.rgba(ThemeRole::Text).with_alpha(0.05).to_color()
                } else {
                    Color::TRANSPARENT
                })
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .on_pointer_over(move |_| hovered.set_if_modified(true))
                .on_pointer_out(move |_| {
                    hovered.set_if_modified(false);
                    if should_auto_dismiss {
                        schedule_auto_dismiss(timer_gen, hovered, resume_core.clone(), id);
                    }
                })
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    click_core.invoke_or_log(Command::NotificationClick { id });
                })
                .child(icon_tile)
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(3.0)
                        .child(
                            rect()
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .cross_align(Alignment::Center)
                                .spacing(6.0)
                                .child(
                                    label()
                                        .width(Size::flex(1.0))
                                        .text(site_name)
                                        .font_size(11.0)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(theme.color(ThemeRole::TextMuted))
                                        .max_lines(1)
                                        .text_overflow(TextOverflow::Ellipsis),
                                )
                                .maybe_child(sticky_badge),
                        )
                        .child(
                            label()
                                .width(Size::fill())
                                .text(title)
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(2)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .maybe_child((!body.is_empty()).then(|| {
                            label()
                                .width(Size::fill())
                                .text(body)
                                .font_size(12.0)
                                .color(theme.color(ThemeRole::TextMuted))
                                .max_lines(3)
                                .text_overflow(TextOverflow::Ellipsis)
                        }))
                        .maybe_child(buttons),
                )
                .child(close_button),
        )
    }
}
