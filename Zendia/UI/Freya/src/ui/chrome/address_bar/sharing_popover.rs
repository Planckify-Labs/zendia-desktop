/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Anchored Liquid Glass popover opened from the address bar's "in use" indicator, letting the user mute the
//! microphone, turn off the camera, stop sharing, or open site permissions.

use crate::ui::chrome::address_bar::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{AnimatedIcon, Icon, IconSize, PopupContent, surface_glass, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::TabId;
use zendia_browser_core::permissions::TabSharingState;
use zendia_browser_core::settings::SettingsGroupId;
use zendia_browser_core::site_info::origin_for_url;

const POPOVER_WIDTH: f32 = 304.0;

#[derive(Clone, PartialEq)]
pub struct SharingPopoverOverlay;

impl Component for SharingPopoverOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let mut open_seq = use_state(|| 0u64);
        let mut was_open = use_state(|| false);
        let mut ever_opened = use_state(|| false);
        let mut card_height = use_state(|| None::<f32>);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;

        let is_open = *state.sharing_popover_open.read();
        let active_info: Option<(TabId, String, TabSharingState)> = if is_open {
            use crate::ui::core_view::SliceMask;
            let model = core.read_slices(SliceMask::PAGE | SliceMask::TABS);
            model.active_tab.and_then(|tab_id| {
                let sharing = model.tab_sharing.get(&tab_id)?.clone();
                if !sharing.is_any_in_use() {
                    return None;
                }
                let host = model
                    .tab(tab_id)
                    .map(|t| {
                        let o = origin_for_url(&t.url);
                        if o.is_empty() { t.display_title() } else { o }
                    })
                    .unwrap_or_else(|| "This site".to_string());
                Some((tab_id, host, sharing))
            })
        } else {
            None
        };

        let visible = active_info.is_some();
        if *was_open.peek() != visible {
            was_open.set(visible);
            if visible {
                if !*ever_opened.peek() {
                    ever_opened.set(true);
                }
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
            }
        }
        if !visible && !*ever_opened.peek() {
            return rect().into_element();
        }

        let sharing_anchor = *state.sharing_anchor.read();
        let fallback_anchor = *state.site_panel_anchor.read();
        let anchor = if sharing_anchor.width > 0.0 && sharing_anchor.height > 0.0 {
            sharing_anchor
        } else {
            fallback_anchor
        };
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let height = card_height.read().unwrap_or(210.0);
        let origin = compute_site_panel_origin(anchor, (POPOVER_WIDTH, height), window_size);

        let close = move || {
            let mut open = state.sharing_popover_open;
            open.set_if_modified(false);
        };
        let close_escape = close;

        let card = active_info.map(|(tab_id, host, sharing)| SharingPopoverCard {
            tab_id,
            host,
            sharing,
            on_close: EventHandler::new(move |_| close()),
            pops_in: reduce_motion,
            on_height: Some(EventHandler::new(move |h: f32| {
                if *card_height.peek() != Some(h) {
                    card_height.set(Some(h));
                }
            })),
        });

        // It morphs out of the address bar's sharing button and back (LiquidGlassMotion.md §6.5).
        crate::ui::kit::MorphPopup::new(
            visible,
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (POPOVER_WIDTH, height),
        )
        .animate_on_mount(true)
        .on_escape(move |_| close_escape())
        .on_dismiss(move |_| close())
        .content(
            PopupContent::new(*open_seq.read())
                .animate_on_mount(true)
                .maybe_child(card),
        )
        .into_element()
    }
}

/// Liquid Glass card showing active devices on a tab with Mute / Camera Off / Stop buttons.
#[derive(Clone, PartialEq)]
pub struct SharingPopoverCard {
    pub tab_id: TabId,
    pub host: String,
    pub sharing: TabSharingState,
    pub on_close: EventHandler<()>,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pub pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    pub on_height: Option<EventHandler<f32>>,
}

impl Component for SharingPopoverCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let tab_id = self.tab_id;
        let sharing = &self.sharing;
        let is_live = sharing.is_live_capture();

        let badge_role = if is_live {
            ThemeRole::Danger
        } else if sharing.location && !sharing.is_sharing_devices() {
            ThemeRole::Accent
        } else {
            ThemeRole::TextMuted
        };
        let badge_bg = theme.rgba(badge_role).with_alpha(0.15).to_color();
        let icon_name = sharing.primary_icon().unwrap_or("microphone");

        let mut rows: Vec<Element> = Vec::new();
        if sharing.screen {
            rows.push(
                StatusRow {
                    icon: "screen-share",
                    title: "Sharing screen or window".to_string(),
                    role: ThemeRole::Danger,
                    toggle_label: None,
                    on_toggle: None,
                }
                .into_element(),
            );
        }
        if sharing.camera {
            let cam_core = core.clone();
            rows.push(
                StatusRow {
                    icon: if sharing.camera_muted {
                        "camera-blocked"
                    } else {
                        "camera"
                    },
                    title: if sharing.camera_muted {
                        "Camera turned off".to_string()
                    } else {
                        "Using camera".to_string()
                    },
                    role: if sharing.camera_muted {
                        ThemeRole::TextMuted
                    } else {
                        ThemeRole::Danger
                    },
                    toggle_label: Some(if sharing.camera_muted { "Turn on" } else { "Turn off" }),
                    on_toggle: Some(EventHandler::new(move |_| {
                        cam_core.invoke_or_log(Command::SharingToggleCamera { tab_id: Some(tab_id) });
                    })),
                }
                .into_element(),
            );
        }
        if sharing.microphone {
            let mic_core = core.clone();
            rows.push(
                StatusRow {
                    icon: if sharing.microphone_muted {
                        "microphone-blocked"
                    } else {
                        "microphone"
                    },
                    title: if sharing.microphone_muted {
                        "Microphone muted".to_string()
                    } else {
                        "Using microphone".to_string()
                    },
                    role: if sharing.microphone_muted {
                        ThemeRole::TextMuted
                    } else {
                        ThemeRole::Danger
                    },
                    toggle_label: Some(if sharing.microphone_muted { "Unmute" } else { "Mute" }),
                    on_toggle: Some(EventHandler::new(move |_| {
                        mic_core.invoke_or_log(Command::SharingToggleMic { tab_id: Some(tab_id) });
                    })),
                }
                .into_element(),
            );
        }
        if sharing.location {
            rows.push(
                StatusRow {
                    icon: "location",
                    title: "Accessing your location".to_string(),
                    role: ThemeRole::Accent,
                    toggle_label: None,
                    on_toggle: None,
                }
                .into_element(),
            );
        }

        let stop_core = core.clone();
        let stop_close = self.on_close.clone();
        let manage_core = core.clone();
        let manage_close = self.on_close.clone();

        let footer = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .main_align(Alignment::End)
            .spacing(8.0)
            .child(PopoverButton {
                label: "Permissions".to_string(),
                danger: false,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    manage_close.call(());
                    manage_core.invoke_or_log(Command::SettingsOpen {
                        group: Some(SettingsGroupId::Permissions),
                    });
                }),
            })
            .maybe_child(sharing.is_sharing_devices().then(|| PopoverButton {
                label: "Stop sharing".to_string(),
                danger: true,
                on_press: EventHandler::new(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    stop_core.invoke_or_log(Command::SharingStop { tab_id: Some(tab_id) });
                    stop_close.call(());
                }),
            }));

        let on_height = self.on_height.clone();
        surface_glass(16.0).pops_in(self.pops_in).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| {
                    if let Some(cb) = &on_height {
                        cb.call(e.area.height());
                    }
                })
                .width(Size::px(POPOVER_WIDTH))
                .padding(Gaps::new_all(14.0))
                .spacing(10.0)
                .a11y_role(AccessibilityRole::Dialog)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .cross_align(Alignment::Center)
                        .spacing(8.0)
                        .child(
                            rect()
                                .width(Size::px(26.0))
                                .height(Size::px(26.0))
                                .corner_radius(CornerRadius::new_all(999.0))
                                .background(badge_bg)
                                .center()
                                .child(Icon::new(icon_name).size(IconSize::Regular).role(badge_role)),
                        )
                        .child(
                            label()
                                .width(Size::flex(1.0))
                                .text(self.host.clone())
                                .font_size(13.0)
                                .font_weight(FontWeight::SEMI_BOLD)
                                .color(theme.color(ThemeRole::Text))
                                .max_lines(1)
                                .text_overflow(TextOverflow::Ellipsis),
                        ),
                )
                .child(rect().width(Size::fill()).spacing(6.0).children(rows))
                .child(footer),
        )
    }
}

#[derive(Clone, PartialEq)]
struct StatusRow {
    icon: &'static str,
    title: String,
    role: ThemeRole,
    toggle_label: Option<&'static str>,
    on_toggle: Option<EventHandler<()>>,
}

impl Component for StatusRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let hovered_fb = use_interactive_feedback(true);
        let hovered_lp = use_liquid_press(true);
        let toggle_handler = self.on_toggle.clone();

        rect()
            .width(Size::fill())
            .height(Size::px(32.0))
            .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
            .spacing(8.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Center)
            .corner_radius(CornerRadius::new_all(8.0))
            .background(theme.rgba(ThemeRole::Text).with_alpha(0.06).to_color())
            .child(AnimatedIcon::new(self.icon).size(IconSize::Regular).role(self.role))
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(self.title.clone())
                    .font_size(12.0)
                    .color(theme.color(ThemeRole::Text))
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis),
            )
            .maybe_child(self.toggle_label.map(|lbl| {
                hovered_lp.attach(
                    rect()
                        .child(hovered_lp.lift(Corners::Fixed(999.0)))
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::Button)
                        .height(Size::px(22.0))
                        .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                        .corner_radius(CornerRadius::new_all(999.0))
                        .background(
                            theme
                                .rgba(ThemeRole::Text)
                                .with_alpha(if hovered_fb.is_hovered() { 0.16 } else { 0.10 })
                                .to_color(),
                        )
                        .center()
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(hovered_fb.on_pointer_over())
                        .on_pointer_out(hovered_fb.on_pointer_out())
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            if let Some(h) = &toggle_handler {
                                h.call(());
                            }
                        })
                        .child(
                            label()
                                .text(lbl)
                                .font_size(11.0)
                                .font_weight(FontWeight::MEDIUM)
                                .color(theme.color(ThemeRole::Text)),
                        ),
                    Some(hovered_fb),
                )
            }))
    }
}

#[derive(Clone, PartialEq)]
struct PopoverButton {
    label: String,
    danger: bool,
    on_press: EventHandler<Event<PressEventData>>,
}

impl Component for PopoverButton {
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
        } else {
            fb.background(
                theme.rgba(ThemeRole::Text).with_alpha(0.09).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.15).to_color(),
                theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color(),
            )
        };
        let fg = if self.danger {
            theme.color(ThemeRole::Danger)
        } else {
            theme.color(ThemeRole::Text)
        };
        let on_press = self.on_press.clone();

        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(999.0), Gaps::new(0.0, 12.0, 0.0, 12.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .height(Size::px(28.0))
                .padding(Gaps::new(0.0, 12.0, 0.0, 12.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(bg)
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(fb.on_pointer_over())
                .on_pointer_out(fb.on_pointer_out())
                .on_press(move |e| on_press.call(e))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(fg),
                ),
            Some(fb),
        )
    }
}
