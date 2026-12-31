/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Share link confirmation modal dialog (`zen-share-confirm.inc.xhtml`).

use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::kit::use_interactive_feedback;
use crate::ui::kit::use_liquid_press;
use crate::ui::kit::{
    Icon, IconSize, PopupPresence, TextField, focus_ring_border, handle_modal_tab_key, use_last_some, use_surface_theme,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::share::state::try_use_share_state;
use crate::ui::theme::{ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::share::SharePayload;

const DIALOG_WIDTH: f32 = 452.0;

/// Window-root overlay rendering [`ShareConfirmDialog`] centered over a dimmed backdrop when open.
#[derive(Clone, PartialEq)]
pub struct ShareConfirmOverlay;

impl Component for ShareConfirmOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let share_state = try_use_share_state();
        let payload = share_state.and_then(|s| s.payload.read().clone());
        let is_open = payload.is_some();
        let cached_payload = use_last_some(&payload);

        let scrim_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(0, 0, 0, 0.34).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.14).to_color(),
        };

        let esc_core = core.clone();
        let scrim_core = core.clone();

        PopupPresence::centered(is_open)
            .backdrop_color(scrim_bg)
            .on_escape(move |_| {
                esc_core.invoke_or_log(Command::ShareCancel);
            })
            .on_backdrop_mouse_down(move |_| {
                scrim_core.invoke_or_log(Command::ShareCancel);
            })
            .maybe_child(
                share_state
                    .zip(cached_payload)
                    .map(|(share_state, payload)| ShareConfirmDialog {
                        payload,
                        name_draft: share_state.name_draft,
                        dont_ask: share_state.dont_ask,
                        auto_focus: is_open,
                        trap_focus: is_open,
                        key: DiffKey::from(&"share-confirm-modal"),
                    }),
            )
    }
}

/// Share link confirmation modal card, reusable in both [`ShareConfirmOverlay`] and the UI gallery.
#[derive(Clone, PartialEq)]
pub struct ShareConfirmDialog {
    pub payload: SharePayload,
    pub name_draft: State<String>,
    pub dont_ask: State<bool>,
    pub auto_focus: bool,
    pub trap_focus: bool,
    pub key: DiffKey,
}

impl KeyExt for ShareConfirmDialog {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ShareConfirmDialog {
    pub fn new(payload: SharePayload, name_draft: State<String>, dont_ask: State<bool>) -> Self {
        Self {
            payload,
            name_draft,
            dont_ask,
            auto_focus: false,
            trap_focus: true,
            key: DiffKey::None,
        }
    }
}

impl Component for ShareConfirmDialog {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_surface_theme();
        let input_a11y_id = use_a11y();
        let checkbox_a11y_id = use_a11y();
        let cancel_a11y_id = use_a11y();
        let share_a11y_id = use_a11y();
        let input_focus = use_focus(input_a11y_id);
        let check_focus = use_focus(checkbox_a11y_id);
        let cancel_focus = use_focus(cancel_a11y_id);
        let share_focus = use_focus(share_a11y_id);
        let mut cancel_hovered = use_state(|| false);
        let share_feedback = use_interactive_feedback(true);
        let share_press = use_liquid_press(true);
        let mut check_hovered = use_state(|| false);

        let focus_ring = [input_a11y_id, checkbox_a11y_id, cancel_a11y_id, share_a11y_id];
        let trap_focus = self.trap_focus;

        let is_dark = theme.scheme == ResolvedScheme::Dark;
        let (
            _card_bg,
            _card_border,
            title_color,
            body_color,
            muted_color,
            input_bg,
            input_border,
            checkbox_bg,
            checkbox_border,
            cancel_bg,
            cancel_hover_bg,
            cancel_fg,
            share_bg,
            share_fg,
        ) = if is_dark {
            (
                Color::from_rgb(28, 28, 31),
                Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color(),
                Color::from_rgb(245, 245, 247),
                Color::from_argb(230, 238, 238, 242),
                Color::from_argb(145, 210, 210, 220),
                Color::from_rgb(38, 38, 43),
                Color::from_rgb(142, 134, 168),
                Color::from_rgb(48, 48, 54),
                Rgba::from_rgb_alpha(255, 255, 255, 0.18).to_color(),
                Color::from_rgb(56, 56, 61),
                Color::from_rgb(68, 68, 74),
                Color::from_rgb(238, 238, 242),
                Color::from_rgb(228, 228, 232),
                Color::from_rgb(24, 24, 28),
            )
        } else {
            (
                Color::from_rgb(255, 255, 255),
                Rgba::from_rgb_alpha(0, 0, 0, 0.14).to_color(),
                Color::from_rgb(20, 20, 24),
                Color::from_rgb(32, 34, 40),
                Color::from_rgb(108, 110, 120),
                Color::from_rgb(255, 255, 255),
                Color::from_rgb(42, 46, 58),
                Color::from_rgb(245, 245, 247),
                Rgba::from_rgb_alpha(0, 0, 0, 0.24).to_color(),
                Color::from_rgb(228, 228, 232),
                Color::from_rgb(214, 214, 220),
                Color::from_rgb(24, 24, 28),
                Color::from_rgb(28, 28, 32),
                Color::from_rgb(255, 255, 255),
            )
        };

        let name_draft = self.name_draft;
        let mut dont_ask = self.dont_ask;
        let checked = *dont_ask.read();
        let share_url = self.payload.url.clone();
        let share_title = self.payload.title.clone();
        let (sync_signed_in, sync_send_devices) = {
            let model = core.model().read();
            let signed_in = model.sync.status == zendia_browser_core::sync::SyncAccountStatus::SignedIn;
            let devices: Vec<(String, String, &'static str)> = model
                .sync
                .send_tab_targets()
                .into_iter()
                .map(|d| (d.id.clone(), d.name.clone(), d.device_type.icon_name()))
                .collect();
            (signed_in, devices)
        };
        let sendable_url = share_url.starts_with("http://") || share_url.starts_with("https://");
        let send_to_device_section = (sync_signed_in && sendable_url && !sync_send_devices.is_empty()).then(|| {
            let mut pills: Vec<Element> = sync_send_devices
                .iter()
                .map(|(dev_id, dev_name, dev_icon)| {
                    let core_dev = core.clone();
                    let u = share_url.clone();
                    let t = share_title.clone();
                    let id = dev_id.clone();
                    ShareSendDevicePill {
                        icon: dev_icon,
                        label: dev_name.clone(),
                        bg: cancel_bg,
                        hover_bg: cancel_hover_bg,
                        fg: cancel_fg,
                        on_press: EventHandler::new(move |_| {
                            core_dev.invoke_or_log(Command::TabSendToDevice {
                                tab_id: None,
                                url: Some(u.clone()),
                                title: Some(t.clone()),
                                device_id: Some(id.clone()),
                            });
                            core_dev.invoke_or_log(Command::ShareCancel);
                        }),
                        key: DiffKey::from(&format!("share-send-dev-{dev_id}")),
                    }
                    .into_element()
                })
                .collect();
            if sync_send_devices.len() > 1 {
                let core_all = core.clone();
                let u = share_url.clone();
                let t = share_title.clone();
                pills.push(
                    ShareSendDevicePill {
                        icon: "send-to-device",
                        label: "Send to All Devices".to_string(),
                        bg: cancel_bg,
                        hover_bg: cancel_hover_bg,
                        fg: cancel_fg,
                        on_press: EventHandler::new(move |_| {
                            core_all.invoke_or_log(Command::TabSendToDevice {
                                tab_id: None,
                                url: Some(u.clone()),
                                title: Some(t.clone()),
                                device_id: None,
                            });
                            core_all.invoke_or_log(Command::ShareCancel);
                        }),
                        key: DiffKey::from(&"share-send-all"),
                    }
                    .into_element(),
                );
            }
            rect()
                .width(Size::fill())
                .spacing(6.0)
                .child(
                    label()
                        .text("Send to device")
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(muted_color),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::wrap())
                        .spacing(6.0)
                        .children(pills),
                )
        });

        let confirm_core = core.clone();
        let confirm_url = share_url.clone();
        let confirm_title = share_title.clone();
        let do_confirm = move || {
            let display_name = name_draft.peek().clone();
            let skip = *dont_ask.peek();
            confirm_core.invoke_or_log(Command::ShareConfirm {
                display_name,
                dont_ask_again: skip,
                url: Some(confirm_url.clone()),
                title: Some(confirm_title.clone()),
            });
        };

        let cancel_core = core.clone();
        let do_cancel = move || {
            cancel_core.invoke_or_log(Command::ShareCancel);
        };

        let key_confirm = do_confirm.clone();
        let key_cancel = do_cancel.clone();
        let on_input_key = move |e: Event<KeyboardEventData>| {
            if trap_focus && handle_modal_tab_key(&e, &focus_ring) {
                return false;
            }
            match e.key {
                Key::Named(NamedKey::Enter) => {
                    e.stop_propagation();
                    e.prevent_default();
                    key_confirm();
                    false
                }
                Key::Named(NamedKey::Escape) => {
                    e.stop_propagation();
                    e.prevent_default();
                    key_cancel();
                    false
                }
                _ => true,
            }
        };

        let btn_cancel = do_cancel.clone();
        let key_btn_cancel = do_cancel;
        let btn_confirm = do_confirm.clone();
        let key_btn_confirm = do_confirm;

        let input_box_border = focus_ring_border(
            input_focus().is_focused(),
            &theme,
            Border::new()
                .width(1.5)
                .alignment(BorderAlignment::Inner)
                .fill(input_border),
        );
        let check_ring = focus_ring_border(check_focus().is_focused(), &theme, Border::new());
        let cancel_ring = focus_ring_border(cancel_focus().is_focused(), &theme, Border::new());
        let share_ring = focus_ring_border(share_focus().is_focused(), &theme, Border::new());

        surface_glass(18.0)
            .child(
                rect()
                .a11y_role(AccessibilityRole::Dialog)
                .a11y_alt("Share link confirmation")
                .width(Size::px(DIALOG_WIDTH))
                .padding(Gaps::new(24.0, 24.0, 20.0, 24.0))
                .spacing(14.0)
                .corner_radius(CornerRadius::new_all(16.0))
                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                    if trap_focus && !input_a11y_id.is_focused() {
                        let _ = handle_modal_tab_key(&e, &focus_ring);
                    }
                })
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(
                    label()
                        .text("Share link")
                        .font_size(19.0)
                        .font_weight(FontWeight::BOLD)
                        .color(title_color),
                )
                .child(
                    label()
                        .text("Zendia uploads a copy of these tabs to the share server and copies a link anyone can open. The link expires after 30 days.")
                        .font_size(13.0)
                        .color(body_color),
                )
                .child(
                    label()
                        .text("Sharing is anonymous unless you add a name.")
                        .font_size(13.0)
                        .color(body_color),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(38.0))
                        .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .corner_radius(CornerRadius::new_all(8.0))
                        .background(input_bg)
                        .border(input_box_border)
                        .child(
                            TextField::new(name_draft)
                                .a11y_id(input_a11y_id)
                                .auto_focus(self.auto_focus)
                                .placeholder("Your name (optional)")
                                .max_chars(200)
                                .width(Size::fill())
                                .color(title_color)
                                .placeholder_color(muted_color)
                                .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
                                .on_pre_key_down(on_input_key),
                        ),
                )
                .child(
                    rect()
                        .a11y_id(checkbox_a11y_id)
                        .a11y_focusable(true)
                        .a11y_role(AccessibilityRole::CheckBox)
                        .a11y_alt("Don't ask me again")
                        .padding(Gaps::new(3.0, 6.0, 3.0, 4.0))
                        .corner_radius(CornerRadius::new_all(6.0))
                        .border(check_ring)
                        .direction(Direction::Horizontal)
                        .cross_align(Alignment::center())
                        .spacing(8.0)
                        .cursor(CursorIcon::Pointer)
                        .on_pointer_over(move |_| check_hovered.set_if_modified(true))
                        .on_pointer_out(move |_| check_hovered.set_if_modified(false))
                        .on_key_down(move |e: Event<KeyboardEventData>| {
                            if matches!(&e.key, Key::Named(NamedKey::Enter))
                                || matches!(&e.key, Key::Character(c) if c == " ")
                            {
                                e.stop_propagation();
                                e.prevent_default();
                                let next = !*dont_ask.peek();
                                dont_ask.set(next);
                            }
                        })
                        .on_press(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            checkbox_a11y_id.request_focus();
                            let next = !*dont_ask.peek();
                            dont_ask.set(next);
                        })
                        .child(
                            rect()
                                .width(Size::px(16.0))
                                .height(Size::px(16.0))
                                .corner_radius(CornerRadius::new_all(4.0))
                                .background(if checked {
                                    theme.color(ThemeRole::Accent)
                                } else if check_hovered() {
                                    cancel_hover_bg
                                } else {
                                    checkbox_bg
                                })
                                .border(
                                    Border::new()
                                        .width(1.0)
                                        .alignment(BorderAlignment::Inner)
                                        .fill(if checked {
                                            theme.color(ThemeRole::Accent)
                                        } else {
                                            checkbox_border
                                        }),
                                )
                                .center()
                                .maybe_child(checked.then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::TextOnAccent))),
                        )
                        .child(
                            label()
                                .text("Don't ask me again")
                                .font_size(13.0)
                                .color(body_color),
                        ),
                )
                .maybe_child(send_to_device_section)
                .child(
                    rect()
                        .width(Size::fill())
                        .padding(Gaps::new(4.0, 0.0, 0.0, 0.0))
                        .direction(Direction::Horizontal)
                        .main_align(Alignment::End)
                        .cross_align(Alignment::center())
                        .spacing(10.0)
                        .child(
                            rect()
                                .a11y_id(cancel_a11y_id)
                                .a11y_focusable(true)
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Cancel sharing")
                                .height(Size::px(36.0))
                                .padding(Gaps::new(0.0, 20.0, 0.0, 20.0))
                                .corner_radius(CornerRadius::new_all(9.0))
                                .background(if cancel_hovered() { cancel_hover_bg } else { cancel_bg })
                                .border(cancel_ring)
                                .center()
                                .cursor(CursorIcon::Pointer)
                                .on_pointer_over(move |_| cancel_hovered.set_if_modified(true))
                                .on_pointer_out(move |_| cancel_hovered.set_if_modified(false))
                                .on_key_down(move |e: Event<KeyboardEventData>| {
                                    if matches!(&e.key, Key::Named(NamedKey::Enter))
                                        || matches!(&e.key, Key::Character(c) if c == " ")
                                    {
                                        e.stop_propagation();
                                        e.prevent_default();
                                        key_btn_cancel();
                                    }
                                })
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    btn_cancel();
                                })
                                .child(
                                    label()
                                        .text("Cancel")
                                        .font_size(13.5)
                                        .font_weight(FontWeight::MEDIUM)
                                        .color(cancel_fg)
                                        .max_lines(1),
                                ),
                        )
                        .child(share_press.attach(
                            rect()
                                .child(share_press.lift_in(Corners::Fixed(9.0), Gaps::new(0.0, 22.0, 0.0, 22.0)))
                                .a11y_id(share_a11y_id)
                                .a11y_focusable(true)
                                .a11y_role(AccessibilityRole::Button)
                                .a11y_alt("Confirm and share link")
                                .height(Size::px(36.0))
                                .padding(Gaps::new(0.0, 22.0, 0.0, 22.0))
                                .corner_radius(CornerRadius::new_all(9.0))
                                .background(share_feedback.solid_background(share_bg, share_fg))
                                .border(share_ring)
                                .center()
                                .cursor(CursorIcon::Pointer)
                                .on_pointer_over(share_feedback.on_pointer_over())
                                .on_pointer_out(share_feedback.on_pointer_out())
                                .on_key_down(move |e: Event<KeyboardEventData>| {
                                    if matches!(&e.key, Key::Named(NamedKey::Enter))
                                        || matches!(&e.key, Key::Character(c) if c == " ")
                                    {
                                        e.stop_propagation();
                                        e.prevent_default();
                                        key_btn_confirm();
                                    }
                                })
                                .on_press(move |e: Event<PressEventData>| {
                                    e.stop_propagation();
                                    btn_confirm();
                                })
                                .child(
                                    label()
                                        .text("Share")
                                        .font_size(13.5)
                                        .font_weight(FontWeight::SEMI_BOLD)
                                        .color(share_fg)
                                        .max_lines(1),
                                ),
                            Some(share_feedback),
                        )),
                ),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct ShareSendDevicePill {
    icon: &'static str,
    label: String,
    bg: Color,
    hover_bg: Color,
    fg: Color,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for ShareSendDevicePill {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ShareSendDevicePill {
    fn render(&self) -> impl IntoElement {
        let hovered_fb = use_interactive_feedback(true);
        let hovered_lp = use_liquid_press(true);
        let on_press = self.on_press.clone();
        let pad = Gaps::new(5.0, 10.0, 5.0, 10.0);
        hovered_lp.attach(
            rect()
                .child(hovered_lp.lift_in(Corners::Fixed(8.0), pad))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Send to {}", self.label))
                .padding(pad)
                .corner_radius(CornerRadius::new_all(8.0))
                .background(if hovered_fb.is_hovered() {
                    self.hover_bg
                } else {
                    self.bg
                })
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(6.0)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(hovered_fb.on_pointer_over())
                .on_pointer_out(hovered_fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    on_press.call(());
                })
                .child(Icon::new(self.icon).size(IconSize::Small).color(self.fg))
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.0)
                        .font_weight(FontWeight::MEDIUM)
                        .color(self.fg)
                        .max_lines(1),
                ),
            Some(hovered_fb),
        )
    }
}
