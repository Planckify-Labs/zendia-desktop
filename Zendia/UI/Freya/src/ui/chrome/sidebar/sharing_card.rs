/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Separate sidebar sharing card for tabs actively using the camera, microphone, or screen sharing.
//!
//! Always visible while a tab is sharing devices (including when that tab is currently active) and hidden when the
//! sidebar is collapsed. Buttons mute/unmute the microphone, turn off/on the camera, stop sharing, and click-to-focus
//! activates the sharing tab and switches to its space. Privacy indicators are steady (never pulsing).

use crate::ui::chrome::sidebar::favicon::TabFavicon;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{
    AnimatedIcon, Icon, IconSize, KitTooltip, surface_glass, use_glass_linger_list, use_interactive_feedback,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{FaviconImage, TabId};
use zendia_browser_core::permissions::TabSharingState;

/// Sidebar stack of sharing cards (one per tab actively using camera, microphone, or screen sharing).
#[derive(Clone, PartialEq)]
pub struct SidebarSharingCard {
    pub collapsed: bool,
}

#[derive(Clone, PartialEq)]
struct SharingEntry {
    tab_id: TabId,
    title: String,
    favicon: Option<String>,
    favicon_image: Option<FaviconImage>,
    sharing: TabSharingState,
}

impl Component for SidebarSharingCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let collapsed = self.collapsed;
        let entries: Vec<SharingEntry> = if collapsed {
            Vec::new()
        } else {
            use crate::ui::core_view::SliceMask;
            let page_model = core.read_slices(SliceMask::PAGE);
            if !page_model.tab_sharing.values().any(|s| s.is_sharing_devices()) {
                Vec::new()
            } else {
                drop(page_model);
                let model = core.read_slices(SliceMask::PAGE | SliceMask::TABS);
                model
                    .tab_sharing
                    .values()
                    .filter(|s| s.is_sharing_devices())
                    .filter_map(|sharing| {
                        let tab = model.tab(sharing.tab_id)?;
                        Some(SharingEntry {
                            tab_id: tab.id,
                            title: tab.display_title(),
                            favicon: tab.favicon.clone(),
                            favicon_image: tab.favicon_image.clone(),
                            sharing: sharing.clone(),
                        })
                    })
                    .collect()
            }
        };

        // A tab that stops sharing keeps its card while the glass dematerializes.
        let entries = use_glass_linger_list(&entries, |e: &SharingEntry| e.tab_id);
        if entries.is_empty() || collapsed {
            return rect().into_element();
        }

        rect()
            .width(Size::fill())
            .padding(Gaps::new(4.0, 6.0, 4.0, 6.0))
            .spacing(6.0)
            .children(entries.into_iter().map(|(entry, shown)| {
                let id = entry.tab_id.0;
                SharingCardItem {
                    entry,
                    shown,
                    key: DiffKey::from(&("sharing-card", id)),
                }
                .into_element()
            }))
            .into_element()
    }
}

#[derive(Clone, PartialEq)]
struct SharingCardItem {
    entry: SharingEntry,
    /// `false` while it leaves: its glass dematerializes.
    shown: bool,
    key: DiffKey,
}

impl KeyExt for SharingCardItem {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SharingCardItem {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let header_fb = use_interactive_feedback(true);
        let header_press = use_liquid_press(true);

        let tab_id = self.entry.tab_id;
        let sharing = &self.entry.sharing;
        let is_live = sharing.is_live_capture();

        let status_color = if is_live {
            theme.color(ThemeRole::Danger)
        } else {
            theme.color(ThemeRole::TextMuted)
        };
        let accent_wash = if is_live {
            theme.rgba(ThemeRole::Danger).with_alpha(0.08).to_color()
        } else {
            Color::TRANSPARENT
        };

        let focus_core = core.clone();
        let header_pad = Gaps::new(2.0, 4.0, 2.0, 4.0);
        let header = header_press.attach(
            rect()
                .child(header_press.lift_in(Corners::Fixed(8.0), header_pad))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Switch to {}", self.entry.title))
                .width(Size::fill())
                .padding(header_pad)
                .spacing(8.0)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .corner_radius(CornerRadius::new_all(8.0))
                .background(header_fb.background(
                    Color::TRANSPARENT,
                    theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color(),
                ))
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(header_fb.on_pointer_over())
                .on_pointer_out(header_fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    focus_core.invoke_or_log(Command::SharingFocusTab { tab_id });
                })
                .child(
                    // Steady privacy indicator dot (never pulsing, IconGuide.md §6).
                    rect()
                        .width(Size::px(7.0))
                        .height(Size::px(7.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(status_color),
                )
                .child(TabFavicon::new(
                    self.entry.favicon_image.clone(),
                    self.entry.favicon.clone(),
                ))
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(1.0)
                        .child(
                            label()
                                .width(Size::fill())
                                .text(self.entry.title.clone())
                                .font_size(12.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        )
                        .child(
                            label()
                                .width(Size::fill())
                                .text(sharing.summary())
                                .font_size(10.5)
                                .color(if is_live {
                                    theme.color(ThemeRole::Danger)
                                } else {
                                    theme.color(ThemeRole::TextMuted)
                                })
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                ),
            Some(header_fb),
        );

        let mic_button = sharing.microphone.then(|| {
            let mic_core = core.clone();
            let muted = sharing.microphone_muted;
            let icon = if muted { "microphone-blocked" } else { "microphone" };
            let tip = if muted { "Unmute microphone" } else { "Mute microphone" };
            SharingActionButton {
                icon,
                tooltip: tip,
                muted,
                danger: false,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    mic_core.invoke_or_log(Command::SharingToggleMic { tab_id: Some(tab_id) });
                }),
            }
            .into_element()
        });

        let cam_button = sharing.camera.then(|| {
            let cam_core = core.clone();
            let muted = sharing.camera_muted;
            let icon = if muted { "camera-blocked" } else { "camera" };
            let tip = if muted { "Turn camera on" } else { "Turn camera off" };
            SharingActionButton {
                icon,
                tooltip: tip,
                muted,
                danger: false,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    cam_core.invoke_or_log(Command::SharingToggleCamera { tab_id: Some(tab_id) });
                }),
            }
            .into_element()
        });

        let stop_core = core.clone();
        let stop_button = SharingStopButton {
            on_press: EventHandler::new(move |e: Event<PressEventData>| {
                e.stop_propagation();
                stop_core.invoke_or_log(Command::SharingStop { tab_id: Some(tab_id) });
            }),
        };

        let controls = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .spacing(6.0)
            .maybe_child(mic_button)
            .maybe_child(cam_button)
            .child(rect().width(Size::flex(1.0)))
            .child(stop_button);

        surface_glass(12.0).elevated(false).shown(self.shown).child(
            rect()
                .width(Size::fill())
                .padding(Gaps::new(8.0, 8.0, 8.0, 8.0))
                .spacing(6.0)
                .corner_radius(CornerRadius::new_all(12.0))
                .background(accent_wash)
                .child(header)
                .child(controls),
        )
    }
}

#[derive(Clone, PartialEq)]
struct SharingActionButton {
    icon: &'static str,
    tooltip: &'static str,
    muted: bool,
    danger: bool,
    on_press: EventHandler<Event<PressEventData>>,
}

impl Component for SharingActionButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);

        let bg = if self.danger {
            fb.background(
                theme.rgba(ThemeRole::Danger).with_alpha(0.16).to_color(),
                theme.rgba(ThemeRole::Danger).with_alpha(0.24).to_color(),
                theme.rgba(ThemeRole::Danger).with_alpha(0.32).to_color(),
            )
        } else if self.muted {
            fb.background(
                theme.rgba(ThemeRole::Text).with_alpha(0.12).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.18).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.24).to_color(),
            )
        } else {
            fb.background(
                theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.14).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.20).to_color(),
            )
        };
        let role = if self.danger {
            ThemeRole::Danger
        } else if self.muted {
            ThemeRole::TextMuted
        } else {
            ThemeRole::Text
        };
        let on_press = self.on_press.clone();

        KitTooltip::new(self.tooltip).child(
            press.attach(
                rect()
                    .child(press.lift_in(Corners::Fixed(999.0), Gaps::new_all(0.0)))
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(self.tooltip)
                    .width(Size::px(28.0))
                    .height(Size::px(26.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e| on_press.call(e))
                    .child(AnimatedIcon::new(self.icon).size(IconSize::Regular).role(role)),
                Some(fb),
            ),
        )
    }
}

#[derive(Clone, PartialEq)]
struct SharingStopButton {
    on_press: EventHandler<Event<PressEventData>>,
}

impl Component for SharingStopButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);

        let bg = fb.background(
            theme.rgba(ThemeRole::Danger).with_alpha(0.15).to_color(),
            theme.rgba(ThemeRole::Danger).with_alpha(0.24).to_color(),
            theme.rgba(ThemeRole::Danger).with_alpha(0.32).to_color(),
        );
        let on_press = self.on_press.clone();

        KitTooltip::new("Stop sharing").child(
            press.attach(
                rect()
                    .child(press.lift_in(Corners::Fixed(999.0), Gaps::new(0.0, 9.0, 0.0, 7.0)))
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Stop sharing")
                    .height(Size::px(26.0))
                    .padding(Gaps::new(0.0, 9.0, 0.0, 7.0))
                    .spacing(4.0)
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::Center)
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(bg)
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(fb.on_pointer_over())
                    .on_pointer_out(fb.on_pointer_out())
                    .on_press(move |e| on_press.call(e))
                    .child(Icon::new("close").size(IconSize::Regular).role(ThemeRole::Danger))
                    .child(
                        label()
                            .text("Stop")
                            .font_size(11.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Danger)),
                    ),
                Some(fb),
            ),
        )
    }
}
