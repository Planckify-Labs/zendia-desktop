/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The rows and buttons settings pages are made of, on the control tiles of `kit::tile` (`LiquidGlassEverywhere.md`,
//! "Settings"). A page's own tiles are in `settings::tiles`.

use crate::ui::chrome::menus::AnchorRect;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, detail_color, plate_color, well_color};
use crate::ui::kit::{
    GlassPanel, Icon, IconDisc, IconSize, KitCheckbox, KitSwitch, ListNavAction, ListNavConfig, PopupHorizontalAlign,
    PopupPresence, Segment, Segmented, TILE_GAP, Tile, TypeaheadState, anchor_popup_origin, classify_list_key,
    focus_ring_border, use_interactive_feedback,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::settings::tiles::{CARD_RADIUS, ChoiceChip, PageHead, state_tag, use_page_width};
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use zendia_browser_core::model::{ServiceId, ServiceStatus};
use zendia_browser_core::modules::{service_down_summary, service_label};
use zendia_module_api::ui::UiTone;

/// The settings' own surfaces. All but the canvas are washes, as the control tiles are: they lie on glass and on the
/// opaque canvas alike.
#[derive(Clone, Copy, Debug)]
pub struct SettingsPalette {
    pub canvas_bg: Color,
    pub card_bg: Color,
    pub card_border: Color,
    pub input_bg: Color,
    pub input_border: Color,
    pub menulist_bg: Color,
    pub menulist_hover_bg: Color,
    pub row_hover_bg: Color,
    pub selected_pill_bg: Color,
    pub divider: Color,
}

impl SettingsPalette {
    pub fn for_scheme(scheme: ResolvedScheme) -> Self {
        match scheme {
            ResolvedScheme::Dark => Self {
                canvas_bg: Rgba::rgb(0x1c, 0x1b, 0x22).to_color(),
                card_bg: Rgba::from_rgb_alpha(255, 255, 255, 0.09).to_color(),
                card_border: Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                input_bg: Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                input_border: Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
                menulist_bg: Rgba::from_rgb_alpha(255, 255, 255, 0.11).to_color(),
                menulist_hover_bg: Rgba::from_rgb_alpha(255, 255, 255, 0.18).to_color(),
                row_hover_bg: Rgba::from_rgb_alpha(255, 255, 255, 0.07).to_color(),
                selected_pill_bg: Rgba::from_rgb_alpha(255, 255, 255, 0.14).to_color(),
                divider: Rgba::from_rgb_alpha(255, 255, 255, 0.10).to_color(),
            },
            ResolvedScheme::Light => Self {
                canvas_bg: Rgba::rgb(255, 255, 255).to_color(),
                card_bg: Rgba::from_rgb_alpha(20, 24, 40, 0.055).to_color(),
                card_border: Rgba::from_rgb_alpha(255, 255, 255, 0.45).to_color(),
                input_bg: Rgba::from_rgb_alpha(20, 24, 40, 0.08).to_color(),
                input_border: Rgba::from_rgb_alpha(20, 24, 40, 0.06).to_color(),
                menulist_bg: Rgba::from_rgb_alpha(20, 24, 40, 0.08).to_color(),
                menulist_hover_bg: Rgba::from_rgb_alpha(20, 24, 40, 0.13).to_color(),
                row_hover_bg: Rgba::from_rgb_alpha(20, 24, 40, 0.05).to_color(),
                selected_pill_bg: Rgba::from_rgb_alpha(20, 24, 40, 0.11).to_color(),
                divider: Rgba::from_rgb_alpha(20, 24, 40, 0.09).to_color(),
            },
        }
    }
}

/// The card a settings page opens with.
pub fn section_heading(title: &str, subtitle: Option<&str>) -> Element {
    section_heading_with_action(title, subtitle, None)
}

/// [`section_heading`] with an action in its corner, such as "Reset defaults".
pub fn section_heading_with_action(title: &str, subtitle: Option<&str>, trailing: Option<Element>) -> Element {
    PageHead::of_page(title, subtitle, trailing).into_element()
}

/// The name of a group of tiles, over them, or of what a card holds, at its top.
pub fn subsection_heading(title: &str, description: Option<&str>) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::fill())
        .padding(Gaps::new(2.0, 8.0, 2.0, 8.0))
        .spacing(2.0)
        .child(
            label()
                .text(title.to_string())
                .font_size(14.5)
                .font_weight(FontWeight::SEMI_BOLD)
                .color(theme.color(ThemeRole::Text)),
        )
        .maybe_child(description.map(|desc| {
            label()
                .text(desc.to_string())
                .font_size(theme.font_sizes.sm)
                .color(detail_color(&theme))
        }))
        .into_element()
}

/// A heading and the tiles or cards under it.
pub fn settings_group_section(children: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .spacing(TILE_GAP)
        .children(children)
        .into_element()
}

/// A card: one tile that holds rows, such as switches or a list.
pub fn settings_card(children: Vec<Element>) -> Element {
    Tile::new()
        .radius(CARD_RADIUS)
        .padding(Gaps::new(12.0, 10.0, 12.0, 10.0))
        .spacing(6.0)
        .children(children)
        .into_element()
}

/// A row's name, and what it does under it.
fn row_words(title: &str, description: Option<&str>) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::flex(1.0))
        .spacing(2.0)
        .child(
            label()
                .text(title.to_string())
                .font_size(13.0)
                .font_weight(FontWeight::MEDIUM)
                .color(theme.color(ThemeRole::Text)),
        )
        .maybe_child(description.map(|text| {
            label()
                .text(text.to_string())
                .font_size(11.5)
                .color(detail_color(&theme))
        }))
        .into_element()
}

/// Something to do, or to know: a disc, what it is about, and its buttons at the end. The disc is lit while it is on.
pub fn action_row(icon: &str, on: bool, title: &str, detail: Option<&str>, trailing: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(12.0)
        .child(IconDisc::new(icon).size(36.0).on(on))
        .child(row_words(title, detail))
        .children(trailing)
        .into_element()
}

/// [`action_row`] without a disc.
pub fn row_with_words(title: &str, detail: Option<&str>, trailing: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(12.0)
        .child(row_words(title, detail))
        .children(trailing)
        .into_element()
}

/// Something to know about the settings beside it, in quiet words.
pub fn quiet_note(text: impl Into<String>) -> Element {
    let theme = use_theme();
    rect()
        .width(Size::fill())
        .padding(Gaps::new(2.0, 8.0, 2.0, 8.0))
        .child(
            label()
                .text(text.into())
                .font_size(11.5)
                .line_height(1.35)
                .color(detail_color(&theme)),
        )
        .into_element()
}

/// What a row opens, under its words.
pub fn opened(children: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .padding(Gaps::new(2.0, 8.0, 8.0, 56.0))
        .spacing(6.0)
        .children(children)
        .into_element()
}

/// One website in a list, with its buttons.
pub fn site_line(
    theme: &crate::ui::theme::ResolvedTheme,
    key: String,
    name: String,
    trailing: Vec<Element>,
) -> Element {
    rect()
        .key(key)
        .width(Size::fill())
        .padding(Gaps::new(4.0, 4.0, 4.0, 14.0))
        .corner_radius(CornerRadius::new_all(20.0))
        .background(well_color(theme))
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .child(
            label()
                .width(Size::flex(1.0))
                .text(name)
                .font_size(12.5)
                .color(theme.color(ThemeRole::Text))
                .max_lines(1)
                .text_overflow(TextOverflow::Ellipsis),
        )
        .children(trailing)
        .into_element()
}

/// A field and its buttons.
pub fn field_line(children: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .cross_align(Alignment::center())
        .spacing(8.0)
        .children(children)
        .into_element()
}

/// "None", "1 website", "3 websites".
pub fn websites(count: usize) -> String {
    match count {
        0 => "None".to_string(),
        1 => "1 website".to_string(),
        count => format!("{count} websites"),
    }
}

/// The rounding of a row's highlight: what is left of the card's corner inside its padding.
const ROW_RADIUS: f32 = 13.0;

/// A row that is ticked or not, in a list of things to pick from. A setting that is on or off is a
/// [`SettingsToggleRow`].
#[derive(Clone, PartialEq)]
pub struct SettingsCheckboxRow {
    pub title: String,
    pub description: Option<String>,
    pub checked: bool,
    pub indent: bool,
    pub disabled: bool,
    pub on_toggle: EventHandler<bool>,
    key: DiffKey,
}

impl KeyExt for SettingsCheckboxRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsCheckboxRow {
    pub fn new(title: impl Into<String>, checked: bool, on_toggle: impl Into<EventHandler<bool>>) -> Self {
        Self {
            title: title.into(),
            description: None,
            checked,
            indent: false,
            disabled: false,
            on_toggle: on_toggle.into(),
            key: DiffKey::None,
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn indent(mut self, indent: bool) -> Self {
        self.indent = indent;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for SettingsCheckboxRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let feedback_liquid = use_liquid_press(enabled);
        let checked = self.checked;
        let on_toggle = self.on_toggle.clone();
        let on_row_toggle = self.on_toggle.clone();

        let bg = feedback.background(Color::TRANSPARENT, palette.row_hover_bg, palette.row_hover_bg);

        let padding = Gaps::new(6.0, 8.0, 6.0, if self.indent { 32.0 } else { 8.0 });
        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Fixed(ROW_RADIUS), padding))
                .width(Size::fill())
                .padding(padding)
                .corner_radius(CornerRadius::new_all(ROW_RADIUS))
                .background(bg)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .cross_align(Alignment::start())
                .spacing(10.0)
                .opacity(if enabled { 1.0 } else { 0.5 })
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| {
                    if enabled {
                        on_row_toggle.call(!checked);
                    }
                })
                .child(
                    rect().padding(Gaps::new(2.0, 0.0, 0.0, 0.0)).child(
                        KitCheckbox::new(checked)
                            .disabled(!enabled)
                            .on_toggle(move |next| on_toggle.call(next)),
                    ),
                )
                .child(
                    rect()
                        .width(Size::flex(1.0))
                        .spacing(2.0)
                        .child(
                            label()
                                .text(self.title.clone())
                                .font_size(13.0)
                                .font_weight(FontWeight::NORMAL)
                                .color(theme.color(ThemeRole::Text)),
                        )
                        .maybe_child(
                            self.description
                                .as_ref()
                                .map(|desc| label().text(desc.clone()).font_size(11.5).color(detail_color(&theme))),
                        ),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Interactive toggle row (switch on trailing edge) with animated hover feedback.
#[derive(Clone, PartialEq)]
pub struct SettingsToggleRow {
    pub title: String,
    pub icon: Option<&'static str>,
    pub description: Option<String>,
    pub checked: bool,
    pub indent: bool,
    pub disabled: bool,
    pub on_toggle: EventHandler<bool>,
    key: DiffKey,
}

impl KeyExt for SettingsToggleRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsToggleRow {
    pub fn new(title: impl Into<String>, checked: bool, on_toggle: impl Into<EventHandler<bool>>) -> Self {
        Self {
            title: title.into(),
            icon: None,
            description: None,
            checked,
            indent: false,
            disabled: false,
            on_toggle: on_toggle.into(),
            key: DiffKey::None,
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// A disc before its name, lit while it is on.
    pub fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn indent(mut self, indent: bool) -> Self {
        self.indent = indent;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for SettingsToggleRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let feedback_liquid = use_liquid_press(enabled);
        let checked = self.checked;
        let on_toggle = self.on_toggle.clone();
        let on_row_toggle = self.on_toggle.clone();

        let bg = feedback.background(Color::TRANSPARENT, palette.row_hover_bg, palette.row_hover_bg);

        let padding = Gaps::new(8.0, 8.0, 8.0, if self.indent { 32.0 } else { 8.0 });
        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Fixed(ROW_RADIUS), padding))
                .width(Size::fill())
                .padding(padding)
                .corner_radius(CornerRadius::new_all(ROW_RADIUS))
                .background(bg)
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .main_align(Alignment::SpaceBetween)
                .cross_align(Alignment::center())
                .spacing(12.0)
                .opacity(if enabled { 1.0 } else { 0.5 })
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| {
                    if enabled {
                        on_row_toggle.call(!checked);
                    }
                })
                .maybe_child(self.icon.map(|icon| IconDisc::new(icon).size(36.0).on(checked)))
                .child(row_words(&self.title, self.description.as_deref()))
                .child(
                    KitSwitch::new(checked)
                        .disabled(!enabled)
                        .on_toggle(move |next| on_toggle.call(next)),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A setting with many choices: its choice in a capsule with the `choose` mark, which opens the list of them.
#[derive(Clone, PartialEq)]
pub struct SettingsDropdownRow {
    pub title: String,
    pub description: Option<String>,
    pub selected_value: String,
    pub options: Vec<(String, String)>,
    pub on_select: EventHandler<String>,
    /// The capsule's width, for a narrow column (the print dialog's); otherwise as wide as its choice, up to 300.
    pub trigger_width: Option<f32>,
    key: DiffKey,
}

impl KeyExt for SettingsDropdownRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsDropdownRow {
    pub fn new(
        title: impl Into<String>,
        selected_value: impl Into<String>,
        options: Vec<(String, String)>,
        on_select: impl Into<EventHandler<String>>,
    ) -> Self {
        Self {
            title: title.into(),
            description: None,
            selected_value: selected_value.into(),
            options,
            on_select: on_select.into(),
            trigger_width: None,
            key: DiffKey::None,
        }
    }

    pub fn trigger_width(mut self, width: f32) -> Self {
        self.trigger_width = Some(width);
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl Component for SettingsDropdownRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let palette = SettingsPalette::for_scheme(theme.scheme);
        let feedback = use_interactive_feedback(true);
        let feedback_liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);

        let mut open = use_state(|| false);
        let mut highlighted = use_state(|| 0usize);
        let mut typeahead = use_state(TypeaheadState::default);
        let mut trigger_area = use_state(|| None::<Area>);

        let is_open = *open.read();
        let selected_idx = self
            .options
            .iter()
            .position(|(v, _)| *v == self.selected_value)
            .unwrap_or(0);
        let current_label = self
            .options
            .get(selected_idx)
            .map(|(_, lbl)| lbl.clone())
            .unwrap_or_else(|| self.selected_value.clone());

        let area_val = *trigger_area.read();
        let window = *Platform::get().current_window().root_size.read();
        let popup_width = area_val.map(|a| a.width().max(260.0)).unwrap_or(280.0);
        let raw_popup_height = self.options.len() as f32 * 34.0 + 10.0;
        let max_popup_height = (window.height - 32.0).clamp(180.0, 360.0);
        let needs_scroll = raw_popup_height > max_popup_height;
        let popup_height = raw_popup_height.min(max_popup_height);
        let origin = area_val
            .map(|a| {
                let anchor = AnchorRect {
                    x: a.min_x(),
                    y: a.min_y(),
                    width: a.width(),
                    height: a.height(),
                };
                anchor_popup_origin(
                    anchor,
                    (popup_width, popup_height),
                    (window.width.max(320.0), window.height.max(240.0)),
                    PopupHorizontalAlign::End,
                    4.0,
                    8.0,
                )
            })
            .unwrap_or((0.0, 0.0));

        let opts_key = self.options.clone();
        let on_select_key = self.on_select.clone();
        let on_popup_key_down = move |e: Event<KeyboardEventData>| {
            if !*open.peek() || opts_key.is_empty() {
                return;
            }
            let Some(action) = classify_list_key(&e, ListNavConfig::select()) else {
                return;
            };
            e.stop_propagation();
            e.prevent_default();
            let len = opts_key.len();
            let cur = (*highlighted.peek()).min(len - 1);
            match action {
                ListNavAction::MoveNext => highlighted.set((cur + 1).min(len - 1)),
                ListNavAction::MovePrev => highlighted.set(cur.saturating_sub(1)),
                ListNavAction::PageDown(step) => highlighted.set((cur + step).min(len - 1)),
                ListNavAction::PageUp(step) => highlighted.set(cur.saturating_sub(step)),
                ListNavAction::First => highlighted.set(0),
                ListNavAction::Last => highlighted.set(len - 1),
                ListNavAction::Dismiss => open.set(false),
                ListNavAction::Activate => {
                    if let Some((val, _)) = opts_key.get(cur) {
                        on_select_key.call(val.clone());
                    }
                    open.set(false);
                }
                ListNavAction::Typeahead(ch) => {
                    let mut ta = typeahead.write();
                    if let Some(found) = ta.push_and_find(
                        ch,
                        std::time::Instant::now(),
                        opts_key.len(),
                        Some(cur),
                        |i| opts_key.get(i).map(|(_, l)| l.clone()),
                        |_| true,
                    ) {
                        highlighted.set(found);
                    }
                }
                ListNavAction::OpenSubmenu | ListNavAction::CloseSubmenu => {}
            }
        };

        let btn_bg = feedback.background(
            palette.menulist_bg,
            palette.menulist_hover_bg,
            palette.menulist_hover_bg,
        );
        let btn_border = focus_ring_border(focus() == Focus::Keyboard || is_open, &theme, Border::new());

        let mut toggle_open = move || {
            let next = !*open.peek();
            if next {
                highlighted.set(selected_idx);
            }
            open.set(next);
        };
        let mut toggle_key = toggle_open;

        let option_rows: Vec<Element> = self
            .options
            .iter()
            .enumerate()
            .map(|(idx, (val, lbl))| {
                let is_selected = *val == self.selected_value;
                let is_hi = *highlighted.read() == idx;
                let val_clone = val.clone();
                let handler = self.on_select.clone();
                SettingsDropdownOptionRow {
                    label: lbl.clone(),
                    selected: is_selected,
                    highlighted: is_hi,
                    on_hover: EventHandler::new(move |_| highlighted.set_if_modified(idx)),
                    on_press: EventHandler::new(move |_| {
                        handler.call(val_clone.clone());
                        open.set(false);
                    }),
                    key: DiffKey::from(&format!("opt-{idx}")),
                }
                .into_element()
            })
            .collect();

        rect()
            .width(Size::fill())
            .padding(Gaps::new(6.0, 8.0, 6.0, 8.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .child(row_words(&self.title, self.description.as_deref()))
            // The gap is the button's own: a row's spacing would leave one after it too, for the list it opens.
            .child(
                rect().padding(Gaps::new(0.0, 0.0, 0.0, 16.0)).child(
                    rect()
                        .on_sized(move |e: Event<SizedEventData>| trigger_area.set_if_modified(Some(e.area)))
                        .child(
                            feedback_liquid.attach(
                                rect()
                                    // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                                    .child(feedback_liquid.lift_in(Corners::Capsule, Gaps::new(6.0, 11.0, 6.0, 14.0)))
                                    .a11y_id(a11y_id)
                                    .a11y_focusable(true)
                                    .a11y_role(AccessibilityRole::ComboBox)
                                    .a11y_alt(format!("{}: {}", self.title, current_label))
                                    .maybe(self.trigger_width.is_some(), |el| {
                                        el.width(Size::px(self.trigger_width.unwrap_or_default()))
                                    })
                                    .max_width(Size::px(self.trigger_width.unwrap_or(300.0)))
                                    .height(Size::px(32.0))
                                    .padding(Gaps::new(6.0, 11.0, 6.0, 14.0))
                                    .corner_radius(CornerRadius::new_all(16.0))
                                    .background(btn_bg)
                                    .border(btn_border)
                                    .direction(Direction::Horizontal)
                                    .maybe(self.trigger_width.is_some(), |el| el.content(Content::Flex))
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .cursor(CursorIcon::Pointer)
                                    .on_pointer_over(feedback.on_pointer_over())
                                    .on_pointer_out(feedback.on_pointer_out())
                                    .on_press(move |e: Event<PressEventData>| {
                                        e.stop_propagation();
                                        toggle_open();
                                    })
                                    .on_key_down(move |e: Event<KeyboardEventData>| {
                                        if !*open.peek()
                                            && matches!(
                                                e.key,
                                                Key::Named(NamedKey::Enter | NamedKey::ArrowDown | NamedKey::ArrowUp)
                                            )
                                        {
                                            e.stop_propagation();
                                            e.prevent_default();
                                            toggle_key();
                                        }
                                    })
                                    .child(
                                        label()
                                            .maybe(self.trigger_width.is_some(), |el| el.width(Size::flex(1.0)))
                                            .max_width(Size::px(self.trigger_width.unwrap_or(300.0) - 45.0))
                                            .text(current_label)
                                            .font_size(12.5)
                                            .font_weight(FontWeight::MEDIUM)
                                            .color(theme.color(ThemeRole::Text))
                                            .max_lines(1)
                                            .text_overflow(TextOverflow::Ellipsis),
                                    )
                                    .child(Icon::new("choose").size(IconSize::Small).role(ThemeRole::TextMuted)),
                                Some(feedback),
                            ),
                        ),
                ),
            )
            .child(
                PopupPresence::anchored(is_open, origin)
                    // NB: Above the dialog or panel it opens in, which can be on the popup level itself.
                    .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL + 1))
                    .on_escape(move |_| open.set(false))
                    .button(area_val.map(AnchorRect::from_area))
                    .on_backdrop_mouse_down(move |_| open.set(false))
                    .on_global_key_down(on_popup_key_down)
                    .child(if needs_scroll {
                        GlassPanel::new()
                            .width(Size::px(popup_width))
                            .padding(Gaps::new_all(5.0))
                            .corner_radius(16.0)
                            .child(
                                ScrollView::new()
                                    .width(Size::fill())
                                    .height(Size::px((popup_height - 10.0).max(120.0)))
                                    .child(rect().width(Size::fill()).spacing(2.0).children(option_rows)),
                            )
                    } else {
                        GlassPanel::new()
                            .width(Size::px(popup_width))
                            .padding(Gaps::new_all(5.0))
                            .spacing(2.0)
                            .corner_radius(16.0)
                            .children(option_rows)
                    }),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[derive(Clone, PartialEq)]
struct SettingsDropdownOptionRow {
    label: String,
    selected: bool,
    highlighted: bool,
    on_hover: EventHandler<()>,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SettingsDropdownOptionRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for SettingsDropdownOptionRow {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let on_hover = self.on_hover.clone();
        let on_press = self.on_press.clone();

        let bg = if self.highlighted {
            theme.color(ThemeRole::Hover)
        } else if self.selected {
            theme.rgba(ThemeRole::Accent).with_alpha(0.12).to_color()
        } else {
            Color::TRANSPARENT
        };

        rect()
            .width(Size::fill())
            .min_height(Size::px(30.0))
            .padding(Gaps::new(5.0, 10.0, 5.0, 10.0))
            .corner_radius(CornerRadius::new_all(11.0))
            .background(bg)
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .cursor(CursorIcon::Pointer)
            .on_pointer_over(move |_| on_hover.call(()))
            .on_press(move |e: Event<PressEventData>| {
                e.stop_propagation();
                on_press.call(());
            })
            .child(
                label()
                    .width(Size::flex(1.0))
                    .text(self.label.clone())
                    .font_size(12.5)
                    .font_weight(if self.selected {
                        FontWeight::SEMI_BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .color(if self.selected {
                        theme.color(ThemeRole::Accent)
                    } else {
                        theme.color(ThemeRole::Text)
                    })
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis),
            )
            .maybe_child(
                self.selected
                    .then(|| Icon::new("check").size(IconSize::Regular).role(ThemeRole::Accent)),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// One of a few: words in a capsule with a lens on the choice, beside the setting's name when they fit there, else
/// under it. More than a row of them become chips.
#[derive(Clone, PartialEq)]
pub struct SettingsChoiceRow {
    pub title: String,
    pub description: Option<String>,
    pub selected_value: String,
    pub options: Vec<(String, String)>,
    pub on_select: EventHandler<String>,
    key: DiffKey,
}

impl KeyExt for SettingsChoiceRow {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsChoiceRow {
    pub fn new(
        title: impl Into<String>,
        selected_value: impl Into<String>,
        options: Vec<(String, String)>,
        on_select: impl Into<EventHandler<String>>,
    ) -> Self {
        Self {
            title: title.into(),
            description: None,
            selected_value: selected_value.into(),
            options,
            on_select: on_select.into(),
            key: DiffKey::None,
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// How wide a choice's segment is: its words in 12px semi-bold, with room at each side.
fn segment_width(label: &str) -> f32 {
    (label.chars().count() as f32 * 6.9 + 26.0).max(58.0).round()
}

impl Component for SettingsChoiceRow {
    fn render(&self) -> impl IntoElement {
        let on_select = self.on_select.clone();
        let room = use_page_width() - 40.0;
        let segments: Vec<Segment> = self
            .options
            .iter()
            .map(|(_, label)| Segment::new(label.clone(), segment_width(label)))
            .collect();
        let track: f32 = segments.iter().map(|segment| segment.width).sum::<f32>() + 6.0;
        let words = row_words(&self.title, self.description.as_deref());
        let row = rect().width(Size::fill()).padding(Gaps::new(6.0, 8.0, 6.0, 8.0));

        if track > room {
            return row
                .spacing(8.0)
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::Flex)
                        .child(words),
                )
                .child(
                    rect()
                        .width(Size::fill())
                        .direction(Direction::Horizontal)
                        .content(Content::wrap_spacing(6.0))
                        .spacing(6.0)
                        .children(self.options.iter().map(|(value, label_text)| {
                            let is_selected = *value == self.selected_value;
                            let val_clone = value.clone();
                            let handler = on_select.clone();
                            ChoiceChip::new(label_text.clone(), is_selected, move |()| {
                                handler.call(val_clone.clone())
                            })
                            .key(value.clone())
                            .into_element()
                        })),
                );
        }

        let selected = self
            .options
            .iter()
            .position(|(value, _)| *value == self.selected_value)
            .unwrap_or(usize::MAX);
        let values: Vec<String> = self.options.iter().map(|(value, _)| value.clone()).collect();
        let segmented = Segmented::new(segments, selected, move |index: usize| {
            if let Some(value) = values.get(index) {
                on_select.call(value.clone());
            }
        });
        let beside = track + 210.0 <= room;
        row.direction(if beside {
            Direction::Horizontal
        } else {
            Direction::Vertical
        })
        .content(Content::Flex)
        .cross_align(if beside {
            Alignment::center()
        } else {
            Alignment::start()
        })
        .spacing(if beside { 16.0 } else { 8.0 })
        .maybe(beside, |row| row.child(words.clone()))
        .maybe(!beside, |row| {
            row.content(Content::Normal).child(
                rect()
                    .width(Size::fill())
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .child(words),
            )
        })
        .child(segmented)
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// An action beside a setting, as a capsule. The one that matters most is `primary`: the solid inverted pill.
#[derive(Clone, PartialEq)]
pub struct SettingsButton {
    pub label: String,
    pub icon: Option<String>,
    pub primary: bool,
    pub danger: bool,
    pub disabled: bool,
    pub on_press: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for SettingsButton {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl SettingsButton {
    pub fn new(label: impl Into<String>, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            primary: false,
            danger: false,
            disabled: false,
            on_press: on_press.into(),
            key: DiffKey::None,
        }
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn primary(mut self, primary: bool) -> Self {
        self.primary = primary;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

impl Component for SettingsButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = !self.disabled;
        let feedback = use_interactive_feedback(enabled);
        let feedback_liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();

        let (rest_bg, hover_bg, pressed_bg, fg, icon_role, border_col) = if self.primary {
            let accent = theme.rgba(ThemeRole::Accent);
            (
                accent.to_color(),
                accent.with_alpha(0.90).to_color(),
                accent.with_alpha(0.78).to_color(),
                theme.color(ThemeRole::TextOnAccent),
                ThemeRole::TextOnAccent,
                Color::TRANSPARENT,
            )
        } else if self.danger {
            // Red words on the plate the others have: it is red all over only under the pointer.
            let danger = theme.rgba(ThemeRole::Danger);
            (
                plate_color(&theme, Plate::Rest),
                danger.with_alpha(0.18).to_color(),
                danger.with_alpha(0.28).to_color(),
                theme.color(ThemeRole::Danger),
                ThemeRole::Danger,
                Rgba::from_rgb_alpha(255, 255, 255, if theme.scheme.is_dark() { 0.10 } else { 0.45 }).to_color(),
            )
        } else {
            (
                plate_color(&theme, Plate::Rest),
                plate_color(&theme, Plate::Hover),
                plate_color(&theme, Plate::Open),
                theme.color(ThemeRole::Text),
                ThemeRole::Text,
                Rgba::from_rgb_alpha(255, 255, 255, if theme.scheme.is_dark() { 0.10 } else { 0.45 }).to_color(),
            )
        };

        let bg = feedback.background(rest_bg, hover_bg, pressed_bg);
        let border = focus_ring_border(
            enabled && focus() == Focus::Keyboard,
            &theme,
            Border::new()
                .width(1.0)
                .alignment(BorderAlignment::Inner)
                .fill(border_col),
        );

        feedback_liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(feedback_liquid.lift_in(Corners::Capsule, Gaps::new(0.0, 14.0, 0.0, 14.0)))
                .a11y_id(a11y_id)
                .a11y_enabled(enabled)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(self.label.clone())
                .height(Size::px(32.0))
                .padding(Gaps::new(0.0, 14.0, 0.0, if self.icon.is_some() { 11.0 } else { 14.0 }))
                .corner_radius(CornerRadius::new_all(16.0))
                .background(bg)
                .border(border)
                .opacity(if enabled { 1.0 } else { 0.45 })
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .main_align(Alignment::center())
                .spacing(6.0)
                .cursor(if enabled {
                    CursorIcon::Pointer
                } else {
                    CursorIcon::Default
                })
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled {
                        on_press.call(());
                    }
                })
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if enabled
                        && (e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " "))
                    {
                        e.stop_propagation();
                    }
                })
                .maybe_child(
                    self.icon
                        .as_ref()
                        .map(|icon_name| Icon::new(icon_name.clone()).size(IconSize::Regular).role(icon_role)),
                )
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.5)
                        .font_weight(FontWeight::MEDIUM)
                        .color(fg)
                        .max_lines(1),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// Service-down or restarting banner rendered inside a settings group whose backing service is unavailable.
#[derive(Clone, PartialEq)]
pub struct ServiceStatusBanner {
    pub service: ServiceId,
    pub status: ServiceStatus,
    pub on_restart: EventHandler<()>,
}

impl Component for ServiceStatusBanner {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let is_restarting = matches!(self.status, ServiceStatus::Restarting | ServiceStatus::Starting);
        let role = if is_restarting {
            ThemeRole::Warning
        } else {
            ThemeRole::Danger
        };
        let tone = if is_restarting { UiTone::Warning } else { UiTone::Danger };
        let detail = match &self.status {
            ServiceStatus::Stopped { reason: Some(r) } => r.clone(),
            _ => service_down_summary(self.service).to_string(),
        };
        let title = if is_restarting {
            format!("{} is restarting…", service_label(self.service))
        } else {
            format!("{} is stopped", service_label(self.service))
        };
        let on_restart = self.on_restart.clone();

        rect()
            .width(Size::fill())
            .padding(Gaps::new(12.0, 14.0, 12.0, 14.0))
            .corner_radius(CornerRadius::new_all(CARD_RADIUS))
            .background(theme.rgba(role).with_alpha(0.13).to_color())
            .border(
                Border::new()
                    .width(1.0)
                    .alignment(BorderAlignment::Inner)
                    .fill(theme.rgba(role).with_alpha(0.42).to_color()),
            )
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .main_align(Alignment::SpaceBetween)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .direction(Direction::Horizontal)
                    .content(Content::Flex)
                    .cross_align(Alignment::center())
                    .spacing(10.0)
                    .child(Icon::new("warning").size(IconSize::Regular).role(role))
                    .child(
                        rect()
                            .width(Size::flex(1.0))
                            .spacing(2.0)
                            .child(
                                rect()
                                    .direction(Direction::Horizontal)
                                    .cross_align(Alignment::center())
                                    .spacing(8.0)
                                    .child(
                                        label()
                                            .text(title)
                                            .font_size(13.0)
                                            .font_weight(FontWeight::SEMI_BOLD)
                                            .color(theme.color(ThemeRole::Text)),
                                    )
                                    .child(state_tag(if is_restarting { "Restarting" } else { "Stopped" }, tone)),
                            )
                            .child(label().text(detail).font_size(12.0).color(detail_color(&theme))),
                    ),
            )
            .child(SettingsButton::new("Restart", move |_| on_restart.call(())).icon("reload"))
    }
}
