/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Sidebar space creation form (`zen-workspace-creation`): title, subtitle, dashed icon picker button + name input,
//! floating profile selector (`CRF-01`, `CRF-02`), Theme... button (opening the gradient generator), Create Space /
//! Cancel footer buttons (`CRF-03`, `CRF-05`), and the searchable Emoji + 86-SVG Icon Picker (`ICO-01`, `ICO-02`).

use crate::ui::chrome::layout::ChromePalette;
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::kit::{Icon, IconSize, KitTooltip, SpaceIcon, StaggeredRow, TextField};
use crate::ui::spaces::icon_catalog::{filter_emojis, filter_svg_icons};
use crate::ui::spaces::state::SpaceEditingState;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::engine::prelude::{Canvas, Paint, PaintStyle, PathEffect, RRect, Rect as SkRect, SkColor};
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::space_appearance::SPACE_PROFILES;

fn is_emoji_glyph(icon: &str) -> bool {
    !icon.is_empty() && !icon.is_ascii()
}

/// Full-height creation form mounted inside the sidebar in place of the tab list.
#[derive(Clone, PartialEq)]
pub struct SpaceCreationForm {
    pub state: SpaceEditingState,
}

impl Component for SpaceCreationForm {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let name_a11y_id = use_a11y();
        let mut theme_btn_hovered = use_state(|| false);
        let mut create_btn_hovered = use_state(|| false);
        let mut cancel_btn_hovered = use_state(|| false);
        let mut icon_btn_area = use_state(|| (194.0f32, 224.0f32));
        let mut profile_btn_area = use_state(|| (24.0f32, 290.0f32, 168.0f32));
        let mut theme_btn_area = use_state(|| (194.0f32, 300.0f32));

        let editing = self.state;
        let current_name = editing.draft_name.read().clone();
        let current_icon = editing.draft_icon.read().clone();
        let current_profile = editing.draft_profile.read().clone();
        let can_create = !current_name.trim().is_empty();
        let icon_picker_open = *editing.icon_picker_open.read();
        let profile_menu_open = *editing.profile_menu_open.read();
        let draft_dots = editing.draft_appearance.read().dots.clone();

        // The Profile (container) row: a space's tabs open in its container's browsing session, with cookies, storage
        // and permissions of their own (RemainingPort.md, "Containers"). Zen has container tabs on, so it always shows.
        let show_profile_row = true;

        let (field_bg, field_hover_bg, pill_bg, primary_disabled_bg, primary_disabled_fg, dashed_sk) =
            match theme.scheme {
                ResolvedScheme::Dark => (
                    Rgba::from_rgb_alpha(255, 255, 255, 0.065).to_color(),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color(),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color(),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.16).to_color(),
                    Rgba::from_rgb_alpha(230, 232, 240, 0.48).to_color(),
                    SkColor::from_argb(135, 255, 255, 255),
                ),
                ResolvedScheme::Light => (
                    Rgba::from_rgb_alpha(0, 0, 0, 0.055).to_color(),
                    Rgba::from_rgb_alpha(0, 0, 0, 0.10).to_color(),
                    Rgba::from_rgb_alpha(0, 0, 0, 0.095).to_color(),
                    Rgba::from_rgb_alpha(126, 118, 146, 0.72).to_color(),
                    Rgba::from_rgb_alpha(255, 255, 255, 0.85).to_color(),
                    SkColor::from_argb(128, 0, 0, 0),
                ),
            };

        let submit_core = core.clone();
        let submit_action = move || {
            let trimmed = editing.draft_name.peek().trim().to_string();
            if trimmed.is_empty() {
                return;
            }
            let icon = editing.draft_icon.peek().trim().to_string();
            let profile = editing.draft_profile.peek().trim().to_string();
            let appearance = editing.draft_appearance.peek().clone();
            submit_core.invoke_or_log(Command::SpaceCreateFormSubmit {
                name: trimmed,
                icon: (!icon.is_empty()).then_some(icon),
                profile: (!profile.is_empty()).then_some(profile),
                appearance: Some(appearance),
            });
        };

        let cancel_core = core.clone();
        let cancel_action = move || {
            cancel_core.invoke_or_log(Command::SpaceCreateFormCancel);
        };

        let key_submit = submit_action.clone();
        let key_cancel = cancel_action.clone();
        let on_input_key = move |e: Event<KeyboardEventData>| match e.key {
            Key::Named(NamedKey::Enter) => {
                e.stop_propagation();
                e.prevent_default();
                key_submit();
                false
            }
            Key::Named(NamedKey::Escape) => {
                e.stop_propagation();
                e.prevent_default();
                key_cancel();
                false
            }
            _ => true,
        };

        let dashed_cb = RenderCallback::new(move |ctx| {
            if let RenderTarget::Background { canvas, .. } = &mut ctx.target {
                paint_dashed_square(canvas, ctx.size.width, ctx.size.height, dashed_sk);
            }
        });

        let icon_glyph: Option<Element> = if is_emoji_glyph(&current_icon) {
            Some(
                label()
                    .text(current_icon.clone())
                    .font_size(14.0)
                    .color(palette.text)
                    .into_element(),
            )
        } else if !current_icon.is_empty() {
            Some(
                SpaceIcon::new(current_icon.clone())
                    .size(IconSize::Regular)
                    .role(ThemeRole::Text)
                    .into_element(),
            )
        } else {
            None
        };

        let icon_button = rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Choose space icon")
            .width(Size::px(24.0))
            .height(Size::px(24.0))
            .background(Fill::Callback(dashed_cb))
            .center()
            .cursor(CursorIcon::Pointer)
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.max_x() + 10.0, e.area.min_y() - 10.0);
                if *icon_btn_area.peek() != next {
                    icon_btn_area.set(next);
                }
            })
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                let mut anchor = editing.icon_picker_anchor;
                anchor.set(*icon_btn_area.peek());
                let mut open = editing.icon_picker_open;
                let next = !*open.peek();
                open.set(next);
                let mut prof = editing.profile_menu_open;
                prof.set_if_modified(false);
            })
            .maybe_child(icon_glyph);

        let name_row = rect()
            .width(Size::fill())
            .height(Size::px(38.0))
            .padding(Gaps::new(0.0, 8.0, 0.0, 7.0))
            .spacing(8.0)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .corner_radius(CornerRadius::new_all(8.0))
            .background(field_bg)
            .child(icon_button)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .height(Size::fill())
                    .cross_align(Alignment::center())
                    .direction(Direction::Horizontal)
                    .child(
                        Input::new(editing.draft_name)
                            .a11y_id(name_a11y_id)
                            .auto_focus(true)
                            .flat()
                            .compact()
                            .placeholder("Space Name")
                            .width(Size::fill())
                            .background(Color::TRANSPARENT)
                            .focus_background(Color::TRANSPARENT)
                            .border_fill(Color::TRANSPARENT)
                            .focus_border_fill(Color::TRANSPARENT)
                            .color(palette.text)
                            .placeholder_color(palette.text_muted)
                            .padding(Gaps::new(0.0, 2.0, 0.0, 2.0))
                            .corner_radius(CornerRadius::new_all(0.0))
                            .on_pre_key_down(on_input_key),
                    ),
            );

        let profile_row = show_profile_row.then(|| {
            rect()
                .width(Size::fill())
                .height(Size::px(38.0))
                .padding(Gaps::new(4.0, 4.0, 4.0, 10.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .corner_radius(CornerRadius::new_all(8.0))
                .background(field_bg)
                .on_sized(move |e: Event<SizedEventData>| {
                    let next = (e.area.min_x(), e.area.max_y() + 4.0, e.area.width().max(140.0));
                    if *profile_btn_area.peek() != next {
                        profile_btn_area.set(next);
                    }
                })
                .child(
                    // CRF-02: Help cursor + tooltip on "Profile" label explaining container isolation.
                    KitTooltip::new("Isolate cookies and logins in a container profile for this space").child(
                        rect().cursor(CursorIcon::Help).child(
                            label()
                                .text("Profile")
                                .font_size(12.5)
                                .font_weight(FontWeight::MEDIUM)
                                .color(palette.text),
                        ),
                    ),
                )
                .child(
                    // NB: The kit's hover wash and liquid press, over the button's own pill.
                    crate::ui::kit::Pressable::new(6.0).child(
                        rect()
                            .a11y_focusable(true)
                            .a11y_role(AccessibilityRole::Button)
                            .a11y_alt(format!("Select profile: {current_profile}"))
                            .height(Size::px(28.0))
                            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
                            .corner_radius(CornerRadius::new_all(6.0))
                            .background(pill_bg)
                            .center()
                            .cursor(CursorIcon::Pointer)
                            .on_press(move |e: Event<PressEventData>| {
                                e.stop_propagation();
                                let mut open = editing.profile_menu_open;
                                let next = !*open.peek();
                                open.set(next);
                                let mut icon_p = editing.icon_picker_open;
                                icon_p.set_if_modified(false);
                            })
                            .child(
                                label()
                                    .text(current_profile.clone())
                                    .font_size(12.0)
                                    .font_weight(FontWeight::MEDIUM)
                                    .color(palette.text)
                                    .max_lines(1)
                                    .max_width(Size::px(110.0))
                                    .text_overflow(TextOverflow::Ellipsis),
                            ),
                    ),
                )
        });

        // CRF-01: Floating dismissible profile menu popover (does NOT push layout, closes on outside click & Escape).
        // Kept mounted while it closes, so its glass dematerializes (it pops in when it opens).
        let profile_mounted = crate::ui::kit::liquid::use_glass_linger(profile_menu_open);
        let profile_overlay = profile_mounted.then(|| {
            let (px, py, pw) = *profile_btn_area.read();
            let root_size = *Platform::get().current_window().root_size.read();
            let clamped_x = px.clamp(8.0, (root_size.width - pw - 8.0).max(8.0));
            let clamped_y = py.clamp(8.0, (root_size.height - 170.0).max(8.0));
            rect()
                .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
                .position(Position::new_global().left(0.0).top(0.0))
                .width(Size::window_percent(100.0))
                .height(Size::window_percent(100.0))
                .interactive(if profile_menu_open {
                    Interactive::Yes
                } else {
                    Interactive::No
                })
                .on_global_key_down(move |e: Event<KeyboardEventData>| {
                    if matches!(e.key, Key::Named(NamedKey::Escape)) {
                        e.stop_propagation();
                        let mut open = editing.profile_menu_open;
                        open.set(false);
                    }
                })
                .child(
                    rect()
                        .position(Position::new_global().left(0.0).top(0.0))
                        .width(Size::window_percent(100.0))
                        .height(Size::window_percent(100.0))
                        .on_mouse_down(move |_| {
                            let mut open = editing.profile_menu_open;
                            open.set(false);
                        }),
                )
                .child(
                    rect()
                        .position(Position::new_global().left(clamped_x).top(clamped_y))
                        .child(
                            surface_glass(12.0).shown(profile_menu_open).child(
                                rect()
                                    .width(Size::px(pw))
                                    .padding(Gaps::new_all(4.0))
                                    .spacing(2.0)
                                    .corner_radius(CornerRadius::new_all(8.0))
                                    .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                                    .child(
                                        crate::ui::kit::SelectionPlate::new(
                                            SPACE_PROFILES.iter().position(|name| *name == current_profile).map(
                                                |index| (index as f32 * (PROFILE_ROW_HEIGHT + 2.0), PROFILE_ROW_HEIGHT),
                                            ),
                                            theme.color(ThemeRole::Accent).with_a(44),
                                        )
                                        .corner_radius(6.0)
                                        .key("profile-plate")
                                        .into_element(),
                                    )
                                    .children(SPACE_PROFILES.iter().map(|profile_name| {
                                        ProfileOptionRow {
                                            name: (*profile_name).to_string(),
                                            selected: current_profile == *profile_name,
                                            state: editing,
                                            key: DiffKey::from(profile_name),
                                        }
                                        .into_element()
                                    })),
                            ),
                        ),
                )
        });

        let theme_button = rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Edit space theme gradient")
            .width(Size::fill())
            .height(Size::px(38.0))
            .padding(Gaps::new(0.0, 10.0, 0.0, 10.0))
            .direction(Direction::Horizontal)
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .spacing(8.0)
            .corner_radius(CornerRadius::new_all(8.0))
            .background(if theme_btn_hovered() { field_hover_bg } else { field_bg })
            .cursor(CursorIcon::Pointer)
            .on_sized(move |e: Event<SizedEventData>| {
                let next = (e.area.max_x() + 10.0, (e.area.min_y() - 140.0).max(24.0));
                if *theme_btn_area.peek() != next {
                    theme_btn_area.set(next);
                }
            })
            .on_pointer_over(move |_| theme_btn_hovered.set_if_modified(true))
            .on_pointer_out(move |_| theme_btn_hovered.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                editing.open_theme_picker_for_draft(Some(*theme_btn_area.peek()));
            })
            .maybe_child((!draft_dots.is_empty()).then(|| {
                rect()
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(3.0)
                    .children(draft_dots.iter().enumerate().map(|(i, dot)| {
                        rect()
                            .key(i)
                            .width(Size::px(10.0))
                            .height(Size::px(10.0))
                            .corner_radius(CornerRadius::new_all(999.0))
                            .background(Color::from_rgb(dot.rgb.0, dot.rgb.1, dot.rgb.2))
                            .border(
                                Border::new()
                                    .width(1.0)
                                    .alignment(BorderAlignment::Outer)
                                    .fill(Color::from_argb(180, 255, 255, 255)),
                            )
                    }))
            }))
            .child(
                label()
                    .text("Theme...")
                    .font_size(12.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(palette.text)
                    .max_lines(1),
            );

        let create_bg = if can_create {
            if create_btn_hovered() {
                theme
                    .rgba(ThemeRole::Accent)
                    .mix(Rgba::rgb(255, 255, 255), 0.14)
                    .to_color()
            } else {
                theme.color(ThemeRole::Accent)
            }
        } else {
            primary_disabled_bg
        };
        // CRF-05: Use ThemeRole::TextOnAccent for high contrast on dark-mode Accent primary fill.
        let create_fg = if can_create {
            theme.color(ThemeRole::TextOnAccent)
        } else {
            primary_disabled_fg
        };

        let btn_submit = submit_action.clone();
        let create_button = rect()
            .a11y_focusable(can_create)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Create Space")
            .width(Size::fill())
            .height(Size::px(34.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(create_bg)
            .center()
            .cursor(if can_create {
                CursorIcon::Pointer
            } else {
                CursorIcon::Default
            })
            .on_pointer_over(move |_| create_btn_hovered.set_if_modified(true))
            .on_pointer_out(move |_| create_btn_hovered.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                if can_create {
                    btn_submit();
                }
            })
            .child(
                label()
                    .text("Create Space")
                    .font_size(12.5)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .color(create_fg)
                    .max_lines(1),
            );

        let btn_cancel = cancel_action.clone();
        let cancel_button = rect()
            .a11y_focusable(true)
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Cancel space creation")
            .width(Size::fill())
            .height(Size::px(34.0))
            .corner_radius(CornerRadius::new_all(8.0))
            .background(if cancel_btn_hovered() { field_hover_bg } else { field_bg })
            .center()
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| cancel_btn_hovered.set_if_modified(true))
            .on_pointer_out(move |_| cancel_btn_hovered.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                btn_cancel();
            })
            .child(
                label()
                    .text("Cancel")
                    .font_size(12.5)
                    .font_weight(FontWeight::MEDIUM)
                    .color(palette.text)
                    .max_lines(1),
            );

        let esc_cancel = cancel_action;
        let icon_picker_overlay = icon_picker_open.then(|| DraftIconPickerPopover {
            state: editing,
            current_icon,
            anchor: *editing.icon_picker_anchor.read(),
        });

        rect()
            .a11y_role(AccessibilityRole::Form)
            .a11y_alt("Create a Space")
            .width(Size::fill())
            .height(Size::flex(1.0))
            .padding(Gaps::new(36.0, 5.0, 6.0, 5.0))
            .content(Content::Flex)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Escape))
                    && !*editing.icon_picker_open.peek()
                    && !*editing.profile_menu_open.peek()
                    && !*editing.theme_picker_open.peek()
                {
                    e.stop_propagation();
                    esc_cancel();
                }
            })
            .child(
                rect()
                    .width(Size::fill())
                    .cross_align(Alignment::center())
                    .spacing(6.0)
                    .child(
                        StaggeredRow::new(0).animate_on_mount(true).child(
                            rect().width(Size::fill()).cross_align(Alignment::center()).child(
                                label()
                                    .text("Create a Space")
                                    .font_size(16.5)
                                    .font_weight(FontWeight::BOLD)
                                    .text_align(TextAlign::Center)
                                    .color(palette.text),
                            ),
                        ),
                    )
                    .child(
                        StaggeredRow::new(1).animate_on_mount(true).child(
                            rect().width(Size::fill()).cross_align(Alignment::center()).child(
                                label()
                                    .text("Spaces are used to organize your tabs and sessions.")
                                    .font_size(11.5)
                                    .text_align(TextAlign::Center)
                                    .color(palette.text_muted),
                            ),
                        ),
                    ),
            )
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(40.0, 0.0, 0.0, 0.0))
                    .spacing(9.0)
                    .child(StaggeredRow::new(2).animate_on_mount(true).child(name_row))
                    .maybe_child(profile_row.map(|row| StaggeredRow::new(3).animate_on_mount(true).child(row)))
                    .child(StaggeredRow::new(4).animate_on_mount(true).child(theme_button)),
            )
            .child(rect().width(Size::fill()).height(Size::flex(1.0)))
            .child(
                rect()
                    .width(Size::fill())
                    .spacing(8.0)
                    .child(StaggeredRow::new(5).animate_on_mount(true).child(create_button))
                    .child(StaggeredRow::new(6).animate_on_mount(true).child(cancel_button)),
            )
            .maybe_child(profile_overlay)
            .maybe_child(icon_picker_overlay)
    }
}

fn paint_dashed_square(canvas: &Canvas, width: f32, height: f32, color: SkColor) {
    let mut paint = Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(PaintStyle::Stroke);
    paint.set_stroke_width(1.1);
    paint.set_color(color);
    if let Some(effect) = PathEffect::dash(&[3.0, 2.5], 0.0) {
        paint.set_path_effect(effect);
    }
    let inset = 1.0;
    let rrect = RRect::new_rect_xy(
        SkRect::from_xywh(
            inset,
            inset,
            (width - inset * 2.0).max(1.0),
            (height - inset * 2.0).max(1.0),
        ),
        6.0,
        6.0,
    );
    canvas.draw_rrect(rrect, &paint);
}

#[derive(Clone, PartialEq)]
struct ProfileOptionRow {
    name: String,
    selected: bool,
    state: SpaceEditingState,
    key: DiffKey,
}

/// A row of the container menu.
const PROFILE_ROW_HEIGHT: f32 = 28.0;

impl KeyExt for ProfileOptionRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ProfileOptionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let editing = self.state;
        let name = self.name.clone();

        // NB: The menu's gliding plate marks the chosen row; the row has the kit's hover and press, no fill of its own.
        crate::ui::kit::Pressable::new(6.0).width(Size::fill()).child(
            rect()
                .a11y_role(AccessibilityRole::MenuItem)
                .a11y_alt(format!("Profile {}", self.name))
                .width(Size::fill())
                .height(Size::px(PROFILE_ROW_HEIGHT))
                .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                .direction(Direction::Horizontal)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .corner_radius(CornerRadius::new_all(6.0))
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    let mut prof = editing.draft_profile;
                    prof.set(name.clone());
                    let mut open = editing.profile_menu_open;
                    open.set(false);
                })
                .child(
                    label()
                        .text(self.name.clone())
                        .font_size(12.0)
                        .font_weight(if self.selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .color(palette.text)
                        .max_lines(1),
                )
                .maybe_child(
                    self.selected
                        .then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent)),
                ),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// ICO-01 & ICO-02: Segmented Emoji + 86-SVG Icon Picker with live search input and `closeOnSelect: false`.
#[derive(Clone, PartialEq)]
struct DraftIconPickerPopover {
    state: SpaceEditingState,
    current_icon: String,
    anchor: (f32, f32),
}

impl Component for DraftIconPickerPopover {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let mut active_tab_svg = use_state(|| false);
        let search_query = use_state(String::new);
        let search_a11y = use_hook(AccessibilityId::new_unique);
        let editing = self.state;

        let input_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.05).to_color(),
        };

        let clear_button = rect()
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Clear space icon")
            .padding(Gaps::new(4.0, 9.0, 4.0, 9.0))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(palette.surface_pill)
            .cursor(CursorIcon::Pointer)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                let mut icon = editing.draft_icon;
                icon.set(String::new());
            })
            .child(
                label()
                    .text("None")
                    .font_size(11.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(palette.text_muted),
            );

        let is_svg = active_tab_svg();
        let tab_pill = |label_text: &'static str, selected: bool, target_svg: bool| {
            rect()
                .a11y_role(AccessibilityRole::Tab)
                .a11y_alt(label_text)
                .width(Size::flex(1.0))
                .height(Size::px(26.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(if selected {
                    palette.surface_pill_hover
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    active_tab_svg.set_if_modified(target_svg);
                })
                .child(
                    label()
                        .text(label_text)
                        .font_size(11.5)
                        .font_weight(if selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(if selected { palette.text } else { palette.text_muted }),
                )
        };

        let query_str = search_query.read().clone();
        let mut rows: Vec<Element> = Vec::new();
        if is_svg {
            let filtered = filter_svg_icons(&query_str);
            for (r_idx, chunk) in filtered.chunks(7).enumerate() {
                rows.push(
                    rect()
                        .key(format!("svg-row-{r_idx}"))
                        .direction(Direction::Horizontal)
                        .spacing(4.0)
                        .children(chunk.iter().map(|entry| {
                            DraftIconTile {
                                value: entry.name.to_string(),
                                is_emoji: false,
                                selected: self.current_icon == entry.name,
                                state: editing,
                                key: DiffKey::from(&entry.name),
                            }
                            .into_element()
                        }))
                        .into_element(),
                );
            }
        } else {
            let filtered = filter_emojis(&query_str);
            for (r_idx, chunk) in filtered.chunks(7).enumerate() {
                rows.push(
                    rect()
                        .key(format!("emoji-row-{r_idx}"))
                        .direction(Direction::Horizontal)
                        .spacing(4.0)
                        .children(chunk.iter().map(|entry| {
                            DraftIconTile {
                                value: entry.glyph.to_string(),
                                is_emoji: true,
                                selected: self.current_icon == entry.glyph,
                                state: editing,
                                key: DiffKey::from(&entry.glyph),
                            }
                            .into_element()
                        }))
                        .into_element(),
                );
            }
        }

        if rows.is_empty() {
            rows.push(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(20.0, 0.0, 20.0, 0.0))
                    .center()
                    .child(
                        label()
                            .text("No matching icons")
                            .font_size(11.5)
                            .color(palette.text_muted),
                    )
                    .into_element(),
            );
        }

        let picker_w = 264.0;
        let picker_h = 310.0;
        let root_size = *Platform::get().current_window().root_size.read();
        let max_x = (root_size.width - picker_w - 8.0).max(8.0);
        let max_y = (root_size.height - picker_h - 8.0).max(8.0);
        let x = self.anchor.0.clamp(8.0, max_x);
        let y = self.anchor.1.clamp(8.0, max_y);

        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Escape)) {
                    e.stop_propagation();
                    let mut open = editing.icon_picker_open;
                    open.set(false);
                }
            })
            .child(
                rect()
                    .position(Position::new_global().left(0.0).top(0.0))
                    .width(Size::window_percent(100.0))
                    .height(Size::window_percent(100.0))
                    .on_mouse_down(move |_| {
                        let mut open = editing.icon_picker_open;
                        open.set(false);
                    }),
            )
            .child(
                rect().position(Position::new_global().left(x).top(y)).child(
                    surface_glass(14.0).child(
                        rect()
                            .width(Size::px(picker_w))
                            .padding(Gaps::new_all(10.0))
                            .spacing(8.0)
                            .corner_radius(CornerRadius::new_all(12.0))
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(6.0)
                                    .child(
                                        rect()
                                            .width(Size::flex(1.0))
                                            .padding(Gaps::new_all(2.0))
                                            .direction(Direction::Horizontal)
                                            .content(Content::Flex)
                                            .corner_radius(CornerRadius::new_all(7.0))
                                            .background(input_bg)
                                            .child(tab_pill("Emoji", !is_svg, false))
                                            .child(tab_pill("Icons", is_svg, true)),
                                    )
                                    .child(clear_button),
                            )
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(30.0))
                                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                                    .spacing(6.0)
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .corner_radius(CornerRadius::new_all(7.0))
                                    .background(input_bg)
                                    .child(Icon::new("search").size(IconSize::Regular).role(ThemeRole::TextMuted))
                                    .child(
                                        TextField::new(search_query)
                                            .a11y_id(search_a11y)
                                            .placeholder(if is_svg { "Search icons..." } else { "Search emojis..." })
                                            .width(Size::flex(1.0))
                                            .color(palette.text)
                                            .placeholder_color(palette.text_muted),
                                    ),
                            )
                            .child(
                                ScrollView::new()
                                    .width(Size::fill())
                                    .height(Size::px(210.0))
                                    .child(rect().spacing(4.0).children(rows)),
                            ),
                    ),
                ),
            )
    }
}

#[derive(Clone, PartialEq)]
struct DraftIconTile {
    value: String,
    is_emoji: bool,
    selected: bool,
    state: SpaceEditingState,
    key: DiffKey,
}

impl KeyExt for DraftIconTile {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for DraftIconTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let mut hovered = use_state(|| false);
        let editing = self.state;
        let value = self.value.clone();

        let bg = if self.selected {
            theme.color(ThemeRole::Accent).with_a(48)
        } else if hovered() {
            palette.surface_pill_hover
        } else {
            Color::TRANSPARENT
        };

        let glyph: Element = if self.is_emoji {
            label()
                .text(self.value.clone())
                .font_size(15.5)
                .color(palette.text)
                .into_element()
        } else {
            SpaceIcon::new(self.value.clone())
                .size(IconSize::Regular)
                .role(if self.selected || hovered() {
                    ThemeRole::Text
                } else {
                    ThemeRole::TextMuted
                })
                .into_element()
        };

        rect()
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt(format!("Icon {}", self.value))
            .width(Size::px(30.0))
            .height(Size::px(30.0))
            .corner_radius(CornerRadius::new_all(7.0))
            .background(bg)
            .maybe(self.selected, |r| {
                r.border(
                    Border::new()
                        .width(1.0)
                        .alignment(BorderAlignment::Inner)
                        .fill(theme.color(ThemeRole::Accent)),
                )
            })
            .center()
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| hovered.set_if_modified(true))
            .on_pointer_out(move |_| hovered.set_if_modified(false))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                // ICO-02: Keep picker open (`closeOnSelect: false`) so users can live-preview multiple icons.
                let mut icon = editing.draft_icon;
                icon.set(value.clone());
            })
            .child(glyph)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Window-root overlay rendering the searchable Emoji + SVG icon picker for an existing space (`<leader><Tab>i`, `NAV-19`).
#[derive(Clone, PartialEq)]
pub struct SpaceIconPickerOverlay;

impl Component for SpaceIconPickerOverlay {
    fn render(&self) -> impl IntoElement {
        let Some(editing) = crate::ui::spaces::state::try_use_space_editing_state() else {
            return rect().into_element();
        };
        let Some(space_id) = *editing.live_icon_picker_space.read() else {
            return rect().into_element();
        };
        let core = use_core();
        let theme = use_theme();
        let palette = ChromePalette::for_theme(&theme);
        let current_icon = core
            .model()
            .read()
            .space(space_id)
            .map(|s| s.icon.clone())
            .unwrap_or_default();
        let anchor = *editing.live_icon_picker_anchor.read();
        let mut active_tab_svg = use_state(|| false);
        let search_query = use_state(String::new);
        let search_a11y = use_hook(AccessibilityId::new_unique);

        let input_bg = match theme.scheme {
            ResolvedScheme::Dark => Rgba::from_rgb_alpha(255, 255, 255, 0.06).to_color(),
            ResolvedScheme::Light => Rgba::from_rgb_alpha(0, 0, 0, 0.05).to_color(),
        };

        let clear_core = core.clone();
        let clear_button = rect()
            .a11y_role(AccessibilityRole::Button)
            .a11y_alt("Clear space icon")
            .padding(Gaps::new(4.0, 9.0, 4.0, 9.0))
            .corner_radius(CornerRadius::new_all(6.0))
            .background(palette.surface_pill)
            .cursor(CursorIcon::Pointer)
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                clear_core.invoke_or_log(Command::SpaceSetIcon {
                    space_id,
                    icon: String::new(),
                });
            })
            .child(
                label()
                    .text("None")
                    .font_size(11.0)
                    .font_weight(FontWeight::MEDIUM)
                    .color(palette.text_muted),
            );

        let is_svg = active_tab_svg();
        let tab_pill = |label_text: &'static str, selected: bool, target_svg: bool| {
            rect()
                .a11y_role(AccessibilityRole::Tab)
                .a11y_alt(label_text)
                .width(Size::flex(1.0))
                .height(Size::px(26.0))
                .corner_radius(CornerRadius::new_all(6.0))
                .background(if selected {
                    palette.surface_pill_hover
                } else {
                    Color::TRANSPARENT
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    active_tab_svg.set_if_modified(target_svg);
                })
                .child(
                    label()
                        .text(label_text)
                        .font_size(11.5)
                        .font_weight(if selected {
                            FontWeight::SEMI_BOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .color(if selected { palette.text } else { palette.text_muted }),
                )
        };

        let query_str = search_query.read().clone();
        let mut rows: Vec<Element> = Vec::new();
        let make_tile = |val: String, is_emoji: bool| {
            let selected = current_icon == val;
            let pick_core = core.clone();
            let pick_val = val.clone();
            let glyph: Element = if is_emoji {
                label()
                    .text(val.clone())
                    .font_size(15.5)
                    .color(palette.text)
                    .into_element()
            } else {
                SpaceIcon::new(val.clone())
                    .size(IconSize::Regular)
                    .role(if selected {
                        ThemeRole::Text
                    } else {
                        ThemeRole::TextMuted
                    })
                    .into_element()
            };
            rect()
                .key(val.clone())
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Icon {val}"))
                .width(Size::px(30.0))
                .height(Size::px(30.0))
                .corner_radius(CornerRadius::new_all(7.0))
                .background(if selected {
                    theme.color(ThemeRole::Accent).with_a(48)
                } else {
                    Color::TRANSPARENT
                })
                .maybe(selected, |r| {
                    r.border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Inner)
                            .fill(theme.color(ThemeRole::Accent)),
                    )
                })
                .center()
                .cursor(CursorIcon::Pointer)
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    pick_core.invoke_or_log(Command::SpaceSetIcon {
                        space_id,
                        icon: pick_val.clone(),
                    });
                })
                .child(glyph)
                .into_element()
        };

        if is_svg {
            let filtered = filter_svg_icons(&query_str);
            for (r_idx, chunk) in filtered.chunks(7).enumerate() {
                rows.push(
                    rect()
                        .key(format!("live-svg-{r_idx}"))
                        .direction(Direction::Horizontal)
                        .spacing(4.0)
                        .children(chunk.iter().map(|entry| make_tile(entry.name.to_string(), false)))
                        .into_element(),
                );
            }
        } else {
            let filtered = filter_emojis(&query_str);
            for (r_idx, chunk) in filtered.chunks(7).enumerate() {
                rows.push(
                    rect()
                        .key(format!("live-emoji-{r_idx}"))
                        .direction(Direction::Horizontal)
                        .spacing(4.0)
                        .children(chunk.iter().map(|entry| make_tile(entry.glyph.to_string(), true)))
                        .into_element(),
                );
            }
        }

        let picker_w = 264.0;
        let picker_h = 310.0;
        let root_size = *Platform::get().current_window().root_size.read();
        let x = anchor.0.clamp(8.0, (root_size.width - picker_w - 8.0).max(8.0));
        let y = anchor.1.clamp(8.0, (root_size.height - picker_h - 8.0).max(8.0));

        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if matches!(e.key, Key::Named(NamedKey::Escape)) {
                    e.stop_propagation();
                    e.prevent_default();
                    editing.close_live_icon_picker();
                }
            })
            .child(
                rect()
                    .position(Position::new_global().left(0.0).top(0.0))
                    .width(Size::window_percent(100.0))
                    .height(Size::window_percent(100.0))
                    .on_mouse_down(move |_| editing.close_live_icon_picker()),
            )
            .child(
                rect().position(Position::new_global().left(x).top(y)).child(
                    surface_glass(14.0).child(
                        rect()
                            .width(Size::px(picker_w))
                            .padding(Gaps::new_all(10.0))
                            .spacing(8.0)
                            .corner_radius(CornerRadius::new_all(12.0))
                            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .spacing(6.0)
                                    .child(
                                        rect()
                                            .width(Size::flex(1.0))
                                            .padding(Gaps::new_all(2.0))
                                            .direction(Direction::Horizontal)
                                            .content(Content::Flex)
                                            .corner_radius(CornerRadius::new_all(7.0))
                                            .background(input_bg)
                                            .child(tab_pill("Emoji", !is_svg, false))
                                            .child(tab_pill("Icons", is_svg, true)),
                                    )
                                    .child(clear_button),
                            )
                            .child(
                                rect()
                                    .width(Size::fill())
                                    .height(Size::px(30.0))
                                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                                    .spacing(6.0)
                                    .direction(Direction::Horizontal)
                                    .content(Content::Flex)
                                    .cross_align(Alignment::center())
                                    .corner_radius(CornerRadius::new_all(7.0))
                                    .background(input_bg)
                                    .child(Icon::new("search").size(IconSize::Regular).role(ThemeRole::TextMuted))
                                    .child(
                                        TextField::new(search_query)
                                            .a11y_id(search_a11y)
                                            .auto_focus(true)
                                            .placeholder(if is_svg { "Search icons..." } else { "Search emojis..." })
                                            .width(Size::flex(1.0))
                                            .color(palette.text)
                                            .placeholder_color(palette.text_muted)
                                            .on_pre_key_down(move |e: Event<KeyboardEventData>| {
                                                if matches!(e.key, Key::Named(NamedKey::Escape)) {
                                                    e.stop_propagation();
                                                    e.prevent_default();
                                                    editing.close_live_icon_picker();
                                                    false
                                                } else {
                                                    true
                                                }
                                            }),
                                    ),
                            )
                            .child(
                                ScrollView::new()
                                    .width(Size::fill())
                                    .height(Size::px(210.0))
                                    .child(rect().spacing(4.0).children(rows)),
                            ),
                    ),
                ),
            )
            .into_element()
    }
}

/// Modal confirmation dialog shown before deleting a non-empty space (`<leader><Tab>d`, `NAV-13`).
#[derive(Clone, PartialEq)]
pub struct SpaceDeleteConfirmOverlay;

impl Component for SpaceDeleteConfirmOverlay {
    fn render(&self) -> impl IntoElement {
        let Some(editing) = crate::ui::spaces::state::try_use_space_editing_state() else {
            return rect().into_element();
        };
        let Some((space_id, space_name, tab_count)) = editing.delete_confirm_space.read().clone() else {
            return rect().into_element();
        };
        let core = use_core();
        let _theme = use_theme();
        let confirm_core = core.clone();
        let key_core = core;
        let plural = if tab_count == 1 { "tab" } else { "tabs" };
        let body = format!("This will close {tab_count} open {plural} in \"{space_name}\" and delete the space.");

        rect()
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .position(Position::new_global().left(0.0).top(0.0))
            .width(Size::window_percent(100.0))
            .height(Size::window_percent(100.0))
            .background(Color::from_argb(120, 0, 0, 0))
            .main_align(Alignment::center())
            .cross_align(Alignment::center())
            .on_mouse_down(move |_| editing.close_delete_confirm())
            .on_global_key_down(move |e: Event<KeyboardEventData>| match &e.key {
                Key::Named(NamedKey::Escape) => {
                    e.stop_propagation();
                    e.prevent_default();
                    editing.close_delete_confirm();
                }
                Key::Named(NamedKey::Enter) => {
                    e.stop_propagation();
                    e.prevent_default();
                    editing.close_delete_confirm();
                    key_core.invoke_or_log(Command::SpaceDelete { space_id });
                }
                Key::Character(ch) if ch.eq_ignore_ascii_case("y") => {
                    e.stop_propagation();
                    e.prevent_default();
                    editing.close_delete_confirm();
                    key_core.invoke_or_log(Command::SpaceDelete { space_id });
                }
                Key::Character(ch) if ch.eq_ignore_ascii_case("n") || ch == "q" => {
                    e.stop_propagation();
                    e.prevent_default();
                    editing.close_delete_confirm();
                }
                _ => {
                    e.stop_propagation();
                }
            })
            .child(
                surface_glass(16.0).child(
                    rect()
                        .width(Size::px(380.0))
                        .padding(Gaps::new_all(6.0))
                        .corner_radius(CornerRadius::new_all(14.0))
                        .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
                        .child(
                            crate::ui::kit::ConfirmationCard::new(format!("Delete \"{space_name}\"?"), body)
                                .confirm_label("Delete Space")
                                .cancel_label("Cancel")
                                .danger(true)
                                .on_confirm(move |_| {
                                    editing.close_delete_confirm();
                                    confirm_core.invoke_or_log(Command::SpaceDelete { space_id });
                                })
                                .on_cancel(move |_| editing.close_delete_confirm()),
                        ),
                ),
            )
            .into_element()
    }
}
