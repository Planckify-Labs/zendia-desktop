/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Anchored Liquid Glass permission prompt doorhanger for notifications, location, microphone, camera, and screen
//! sharing.
//!
//! Layout, wording, remember-checkbox rules, and quiet-notification folding match Firefox (`PermissionUI.sys.mjs`,
//! `browser.properties`, `webrtcIndicator.ftl`).

use crate::ui::chrome::address_bar::compute_site_panel_origin;
use crate::ui::chrome::address_bar::state::use_address_bar_state;
use crate::ui::core_view::use_core;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::{Icon, IconSize, KitCheckbox, PopupContent, mix_color, surface_glass, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::permissions::{
    MediaDeviceChoice, PermissionDecisionAction, PermissionPrompt, PermissionPromptKind, PermissionPromptStyle,
};

const PROMPT_WIDTH: f32 = 368.0;

#[derive(Clone, PartialEq)]
pub struct PermissionPromptOverlay;

impl Component for PermissionPromptOverlay {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state = use_address_bar_state();
        let mut open_seq = use_state(|| 0u64);
        let mut last_key = use_state(|| None::<(u64, u64)>);
        let mut ever_opened = use_state(|| false);
        let mut card_height = use_state(|| None::<f32>);
        let reduce_motion = crate::ui::liquid_glass::use_glass_appearance().reduce_motion;

        let prompt: Option<PermissionPrompt> = {
            use crate::ui::core_view::SliceMask;
            let ov = core.read_slices(SliceMask::OVERLAYS);
            if ov.permission_prompts.is_empty() {
                None
            } else {
                drop(ov);
                let model = core.read_slices(SliceMask::OVERLAYS | SliceMask::TABS);
                let active_tab = model.active_tab;
                model
                    .permission_prompts
                    .iter()
                    .find(|p| p.open && p.is_dictation)
                    .or_else(|| {
                        model
                            .permission_prompts
                            .iter()
                            .find(|p| p.open && p.tab_id == active_tab)
                    })
                    .cloned()
            }
        };

        let cur_key = prompt.as_ref().map(|p| (p.view_id, p.answer_id));
        if *last_key.peek() != cur_key {
            last_key.set(cur_key);
            if cur_key.is_some() {
                if !*ever_opened.peek() {
                    ever_opened.set(true);
                }
                let next = open_seq.peek().wrapping_add(1);
                open_seq.set(next);
            }
        }
        if prompt.is_none() && !*ever_opened.peek() {
            return rect().into_element();
        }

        let perm_anchor = *state.permission_anchor.read();
        let fallback_anchor = *state.site_panel_anchor.read();
        let anchor = if perm_anchor.width > 0.0 && perm_anchor.height > 0.0 {
            perm_anchor
        } else {
            fallback_anchor
        };
        let root_size = *Platform::get().current_window().root_size.read();
        let window_size = (root_size.width.max(320.0), root_size.height.max(240.0));
        let est_height = prompt.as_ref().map_or(200.0, estimated_prompt_height);
        let height = card_height.read().unwrap_or(est_height);
        let origin = compute_site_panel_origin(anchor, (PROMPT_WIDTH, height), window_size);

        let dismiss_info = prompt.as_ref().map(|p| (p.view_id, p.answer_id, p.is_dictation));
        let fold_core = core.clone();
        let fold = move || {
            if let Some((view_id, answer_id, is_dictation)) = dismiss_info {
                if is_dictation {
                    fold_core.invoke_or_log(Command::PermissionPromptAnswer {
                        view_id,
                        answer_id,
                        action: PermissionDecisionAction::Dismiss,
                    });
                } else {
                    fold_core.invoke_or_log(Command::PermissionPromptShow {
                        view_id,
                        answer_id,
                        open: false,
                    });
                }
            }
        };
        let fold_escape = fold.clone();
        let card = prompt.map(|prompt| PermissionPromptCard {
            prompt,
            pops_in: reduce_motion,
            on_height: Some(EventHandler::new(move |h: f32| {
                if *card_height.peek() != Some(h) {
                    card_height.set(Some(h));
                }
            })),
        });

        // It morphs out of the address bar's permission button and back (LiquidGlassMotion.md §6.5).
        crate::ui::kit::MorphPopup::new(
            card.is_some(),
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (PROMPT_WIDTH, height),
        )
        .animate_on_mount(true)
        .on_escape(move |_| fold_escape())
        .on_dismiss(move |_| fold())
        .content(
            PopupContent::new(*open_seq.read())
                .animate_on_mount(true)
                .maybe_child(card),
        )
        .into_element()
    }
}

fn estimated_prompt_height(prompt: &PermissionPrompt) -> f32 {
    let mut h = 165.0;
    if prompt.hint_text().is_some() {
        h += 40.0;
    }
    if !prompt.video_devices.is_empty() {
        h += 58.0;
    }
    if !prompt.audio_devices.is_empty() {
        h += 58.0;
    }
    if !prompt.screen_sources.is_empty() {
        h += 58.0;
    }
    if prompt.shows_remember_checkbox() {
        h += 32.0;
    }
    h
}

/// Liquid Glass card for one [`PermissionPrompt`] (used in [`PermissionPromptOverlay`] and the UI gallery).
#[derive(Clone, PartialEq)]
pub struct PermissionPromptCard {
    pub prompt: PermissionPrompt,
    /// Whether its glass pops in when mounted; not when it lands from a morph out of its button.
    pub pops_in: bool,
    /// Told the card's height as laid out, so the morph lands on it.
    pub on_height: Option<EventHandler<f32>>,
}

impl Component for PermissionPromptCard {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let close_hovered_fb = use_interactive_feedback(true);
        let close_hovered_lp = use_liquid_press(true);

        let prompt = &self.prompt;
        let view_id = prompt.view_id;
        let answer_id = prompt.answer_id;
        let is_system_denied = prompt.style == PermissionPromptStyle::SystemDeniedNotice;
        let is_screen_share = prompt.kind == PermissionPromptKind::ScreenShare;

        let icon_bg = if is_system_denied {
            theme.rgba(ThemeRole::Danger).with_alpha(0.15).to_color()
        } else {
            theme.rgba(ThemeRole::Accent).with_alpha(0.15).to_color()
        };
        let icon_role = if is_system_denied {
            ThemeRole::Danger
        } else {
            ThemeRole::Accent
        };

        let close_core = core.clone();
        let is_dictation = prompt.is_dictation;
        let close_button = close_hovered_lp.attach(
            rect()
                .child(close_hovered_lp.lift(Corners::Fixed(999.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt("Close permission prompt")
                .width(Size::px(24.0))
                .height(Size::px(24.0))
                .corner_radius(CornerRadius::new_all(999.0))
                .background(if close_hovered_fb.is_hovered() {
                    theme.rgba(ThemeRole::Text).with_alpha(0.10).to_color()
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(close_hovered_fb.on_pointer_over())
                .on_pointer_out(close_hovered_fb.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if is_dictation || is_system_denied {
                        close_core.invoke_or_log(Command::PermissionPromptAnswer {
                            view_id,
                            answer_id,
                            action: PermissionDecisionAction::Dismiss,
                        });
                    } else {
                        close_core.invoke_or_log(Command::PermissionPromptShow {
                            view_id,
                            answer_id,
                            open: false,
                        });
                    }
                })
                .child(Icon::new("close").size(IconSize::Regular).role(ThemeRole::TextMuted)),
            Some(close_hovered_fb),
        );

        let header = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::Start)
            .spacing(10.0)
            .child(
                rect()
                    .width(Size::px(30.0))
                    .height(Size::px(30.0))
                    .corner_radius(CornerRadius::new_all(999.0))
                    .background(icon_bg)
                    .center()
                    .child(Icon::new(prompt.kind.icon()).size(IconSize::Regular).role(icon_role)),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .spacing(3.0)
                    .child(
                        label()
                            .width(Size::fill())
                            .text(prompt.message())
                            .font_size(13.5)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .color(theme.color(ThemeRole::Text)),
                    )
                    .maybe_child(prompt.hint_text().map(|hint| {
                        label().width(Size::fill()).text(hint).font_size(12.0).color(
                            if is_screen_share && !is_system_denied {
                                theme.color(ThemeRole::Warning)
                            } else {
                                theme.color(ThemeRole::TextMuted)
                            },
                        )
                    })),
            )
            .child(close_button);

        let video_picker = (!is_system_denied && !prompt.video_devices.is_empty()).then(|| {
            DevicePickerField {
                label: "Camera to share:".to_string(),
                icon: "camera",
                kind: "camera",
                view_id,
                answer_id,
                choices: prompt.video_devices.clone(),
                selected_id: prompt.selected_video_device.clone(),
            }
            .into_element()
        });

        let audio_picker = (!is_system_denied && !prompt.audio_devices.is_empty()).then(|| {
            DevicePickerField {
                label: "Microphone to share:".to_string(),
                icon: "microphone",
                kind: "microphone",
                view_id,
                answer_id,
                choices: prompt.audio_devices.clone(),
                selected_id: prompt.selected_audio_device.clone(),
            }
            .into_element()
        });

        let screen_picker = (!is_system_denied && !prompt.screen_sources.is_empty()).then(|| {
            DevicePickerField {
                label: "Window or screen to share:".to_string(),
                icon: "screen-share",
                kind: "screen_share",
                view_id,
                answer_id,
                choices: prompt.screen_sources.clone(),
                selected_id: prompt.selected_screen_source.clone(),
            }
            .into_element()
        });

        let remember_row = prompt.shows_remember_checkbox().then(|| {
            let remember_core = core.clone();
            rect().width(Size::fill()).padding(Gaps::new(2.0, 0.0, 2.0, 0.0)).child(
                KitCheckbox::new(prompt.remember)
                    .label(prompt.remember_label())
                    .on_toggle(move |remember| {
                        remember_core.invoke_or_log(Command::PermissionPromptSetRemember {
                            view_id,
                            answer_id,
                            remember,
                        });
                    }),
            )
        });

        let actions: Element = if is_system_denied {
            let ok_core = core.clone();
            let settings_core = core.clone();
            let settings_kind = prompt.kind;
            let show_open_settings = cfg!(any(target_os = "windows", target_os = "macos"));
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0)
                .maybe_child(show_open_settings.then(|| {
                    PromptButton {
                        label: "Open System Settings".to_string(),
                        primary: true,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            let _ = zendia_browser_core::permissions::open_os_privacy_settings(settings_kind);
                            settings_core.invoke_or_log(Command::PermissionPromptAnswer {
                                view_id,
                                answer_id,
                                action: PermissionDecisionAction::Dismiss,
                            });
                        }),
                    }
                    .into_element()
                }))
                .child(PromptButton {
                    label: prompt.allow_label().to_string(),
                    primary: !show_open_settings,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        ok_core.invoke_or_log(Command::PermissionPromptAnswer {
                            view_id,
                            answer_id,
                            action: PermissionDecisionAction::Dismiss,
                        });
                    }),
                })
                .into_element()
        } else {
            let block_core = core.clone();
            let allow_core = core.clone();
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .main_align(Alignment::End)
                .spacing(8.0)
                .child(PromptButton {
                    label: prompt.block_label().to_string(),
                    primary: false,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        block_core.invoke_or_log(Command::PermissionPromptAnswer {
                            view_id,
                            answer_id,
                            action: PermissionDecisionAction::Block,
                        });
                    }),
                })
                .child(PromptButton {
                    label: prompt.allow_label().to_string(),
                    primary: true,
                    on_press: EventHandler::new(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        allow_core.invoke_or_log(Command::PermissionPromptAnswer {
                            view_id,
                            answer_id,
                            action: PermissionDecisionAction::Allow,
                        });
                    }),
                })
                .into_element()
        };

        let on_height = self.on_height.clone();
        surface_glass(16.0).pops_in(self.pops_in).child(
            rect()
                .on_sized(move |e: Event<SizedEventData>| {
                    if let Some(cb) = &on_height {
                        cb.call(e.area.height());
                    }
                })
                .width(Size::px(PROMPT_WIDTH))
                .padding(Gaps::new_all(16.0))
                .spacing(12.0)
                .a11y_role(AccessibilityRole::Dialog)
                .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                .child(header)
                .maybe_child(video_picker)
                .maybe_child(audio_picker)
                .maybe_child(screen_picker)
                .maybe_child(remember_row)
                .child(actions),
        )
    }
}

#[derive(Clone, PartialEq)]
struct DevicePickerField {
    label: String,
    icon: &'static str,
    kind: &'static str,
    view_id: u64,
    answer_id: u64,
    choices: Vec<MediaDeviceChoice>,
    selected_id: Option<String>,
}

impl Component for DevicePickerField {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let mut expanded = use_state(|| false);
        let mut trigger_hovered = use_state(|| false);

        let selected_label = self
            .selected_id
            .as_deref()
            .and_then(|id| self.choices.iter().find(|c| c.id == id))
            .or_else(|| self.choices.first())
            .map(|c| c.label.clone())
            .unwrap_or_else(|| "Select device".to_string());

        let well_bg = theme
            .rgba(ThemeRole::Text)
            .with_alpha(if trigger_hovered() { 0.11 } else { 0.07 })
            .to_color();
        let well_border = theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color();
        let multi = self.choices.len() > 1;

        let view_id = self.view_id;
        let answer_id = self.answer_id;
        let kind = self.kind;
        let selected_id = self.selected_id.clone();

        let dropdown_list = (expanded() && multi).then(|| {
            rect()
                .width(Size::fill())
                .padding(Gaps::new_all(4.0))
                .spacing(2.0)
                .corner_radius(CornerRadius::new_all(10.0))
                .background(theme.rgba(ThemeRole::Surface).with_alpha(0.86).to_color())
                .border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(well_border),
                )
                .children(self.choices.iter().map(|choice| {
                    let is_selected = selected_id.as_deref() == Some(choice.id.as_str());
                    let choice_id = choice.id.clone();
                    let pick_core = core.clone();
                    DeviceChoiceRow {
                        label: choice.label.clone(),
                        selected: is_selected,
                        on_press: EventHandler::new(move |e: Event<PressEventData>| {
                            e.stop_propagation();
                            expanded.set(false);
                            pick_core.invoke_or_log(Command::PermissionPromptSelectDevice {
                                view_id,
                                answer_id,
                                kind: kind.to_string(),
                                device_id: choice_id.clone(),
                            });
                        }),
                    }
                    .into_element()
                }))
        });

        rect()
            .width(Size::fill())
            .spacing(4.0)
            .child(
                label()
                    .text(self.label.clone())
                    .font_size(11.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(theme.color(ThemeRole::TextMuted)),
            )
            .child(
                rect()
                    .a11y_focusable(multi)
                    .a11y_role(AccessibilityRole::ComboBox)
                    .width(Size::fill())
                    .height(Size::px(32.0))
                    .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                    .spacing(8.0)
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::Center)
                    .corner_radius(CornerRadius::new_all(8.0))
                    .background(well_bg)
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(if expanded() {
                                theme.color(ThemeRole::Accent)
                            } else {
                                well_border
                            }),
                    )
                    .cursor(if multi {
                        CursorIcon::Pointer
                    } else {
                        CursorIcon::Default
                    })
                    .on_pointer_over(move |_| {
                        if multi {
                            trigger_hovered.set_if_modified(true);
                        }
                    })
                    .on_pointer_out(move |_| trigger_hovered.set_if_modified(false))
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        if multi {
                            let next = !*expanded.peek();
                            expanded.set(next);
                        }
                    })
                    .child(Icon::new(self.icon).size(IconSize::Regular).role(ThemeRole::TextMuted))
                    .child(
                        label()
                            .width(Size::flex(1.0))
                            .text(selected_label)
                            .font_size(12.5)
                            .color(theme.color(ThemeRole::Text))
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis),
                    )
                    .maybe_child(multi.then(|| {
                        Icon::new(if expanded() { "chevron-up" } else { "chevron-down" })
                            .size(IconSize::Regular)
                            .role(ThemeRole::TextMuted)
                    })),
            )
            .maybe_child(dropdown_list)
    }
}

#[derive(Clone, PartialEq)]
struct DeviceChoiceRow {
    label: String,
    selected: bool,
    on_press: EventHandler<Event<PressEventData>>,
}

impl Component for DeviceChoiceRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let hovered_fb = use_interactive_feedback(true);
        let hovered_lp = use_liquid_press(true);
        let bg = if self.selected {
            theme.rgba(ThemeRole::Accent).with_alpha(0.18).to_color()
        } else if hovered_fb.is_hovered() {
            theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color()
        } else {
            Color::TRANSPARENT
        };
        let on_press = self.on_press.clone();

        hovered_lp.attach(
            rect()
                .child(hovered_lp.lift(Corners::Fixed(6.0)))
                .width(Size::fill())
                .height(Size::px(28.0))
                .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                .spacing(6.0)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::Center)
                .corner_radius(CornerRadius::new_all(6.0))
                .background(bg)
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(hovered_fb.on_pointer_over())
                .on_pointer_out(hovered_fb.on_pointer_out())
                .on_press(move |e| on_press.call(e))
                .child(
                    label()
                        .width(Size::flex(1.0))
                        .text(self.label.clone())
                        .font_size(12.0)
                        .color(theme.color(ThemeRole::Text))
                        .max_lines(1)
                        .text_overflow(TextOverflow::Ellipsis),
                )
                .maybe_child(
                    self.selected
                        .then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent)),
                ),
            Some(hovered_fb),
        )
    }
}

#[derive(Clone, PartialEq)]
struct PromptButton {
    label: String,
    primary: bool,
    on_press: EventHandler<Event<PressEventData>>,
}

impl Component for PromptButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let fb = use_interactive_feedback(true);
        let press = use_liquid_press(true);
        let accent = theme.color(ThemeRole::Accent);
        let (bg, fg) = if self.primary {
            (
                fb.background(
                    accent,
                    mix_color(accent, theme.color(ThemeRole::Text), 0.14),
                    mix_color(accent, Color::BLACK, 0.12),
                ),
                theme.color(ThemeRole::TextOnAccent),
            )
        } else {
            (
                fb.background(
                    theme.rgba(ThemeRole::Text).with_alpha(0.08).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.15).to_color(),
                    theme.rgba(ThemeRole::Text).with_alpha(0.22).to_color(),
                ),
                theme.color(ThemeRole::Text),
            )
        };
        let on_press = self.on_press.clone();

        press.attach(
            rect()
                .child(press.lift_in(Corners::Fixed(999.0), Gaps::new(0.0, 14.0, 0.0, 14.0)))
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .height(Size::px(30.0))
                .padding(Gaps::new(0.0, 14.0, 0.0, 14.0))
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
                        .font_size(12.5)
                        .max_lines(1)
                        .font_weight(if self.primary {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(fg),
                ),
            Some(fb),
        )
    }
}
