/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! What a settings page is laid out with, over the control tiles of `kit::tile` (`LiquidGlassEverywhere.md`,
//! "Settings").
//!
//! - [`PageHead`]: the card a page opens with. The things it sets are discs that fan out as the page opens.
//! - [`SettingTile`]: one yes or no of the settings catalog, as a tile.
//! - [`tile_grid`]: tiles side by side, as many as the page has room for.
//! - [`PageStage`]: brings a page in.

use crate::ui::core_view::use_core;
use crate::ui::kit::animated_icon::{AnimatedIcon, IconAnimation};
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, detail_color, plate_color, plate_edge, well_color};
use crate::ui::kit::{
    ControlTile, IconSize, PickTiles, Pickable, TILE_GAP, Tile, enable_event, focus_ring_border, mix_color,
    use_interactive_feedback, use_vivid,
};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::motion::tokens as feel;
use crate::ui::liquid_glass::spring::{EASE, use_spring_spec, use_transition};
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::theme::{Rgba, ThemeRole, use_theme};
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::settings::{SettingsGroupId, command_for_setting_change, setting_bool_value};
use zendia_module_api::ui::UiTone;

/// The widest a page's tiles get.
pub const PAGE_WIDTH: f32 = 760.0;
/// The narrowest a page still sets its tiles two by two.
const TWO_COLUMNS_FROM: f32 = 560.0;
/// A card's corners: a little rounder than the tiles', which sit closer together.
pub const CARD_RADIUS: f32 = 22.0;

/// The room a settings page has for its tiles, measured by the window around it.
#[derive(Clone, Copy, PartialEq)]
pub struct SettingsRoom(pub State<f32>);

/// The page being shown, for what a page shares with every other.
#[derive(Clone, Copy, PartialEq)]
pub struct SettingsPage(pub State<SettingsGroupId>);

/// How wide a page's tiles are together.
pub fn use_page_width() -> f32 {
    try_consume_context::<SettingsRoom>()
        .map_or(PAGE_WIDTH, |room| *room.0.read())
        .clamp(240.0, PAGE_WIDTH)
}

/// `tiles` side by side, two by two where the page is wide enough. One left over takes its row.
pub fn tile_grid(width: f32, tiles: Vec<Element>) -> Element {
    let columns = if width >= TWO_COLUMNS_FROM { 2 } else { 1 };
    rect()
        .width(Size::fill())
        .spacing(TILE_GAP)
        .children(tiles.chunks(columns).map(|row| tile_row(row.to_vec())))
        .into_element()
}

/// `tiles` in one row, which they share.
pub fn tile_row(tiles: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .content(Content::Flex)
        .spacing(TILE_GAP)
        .children(tiles)
        .into_element()
}

/// One yes or no of the settings catalog (`settings_catalog`), as a tile. It reads and sets it by its key.
#[derive(Clone, PartialEq)]
pub struct SettingTile {
    setting: &'static str,
    icon: &'static str,
    title: &'static str,
    detail: Option<String>,
    disabled: bool,
    /// The tile is on while the setting is off: for a setting that is named by what it blocks.
    inverted: bool,
}

impl SettingTile {
    pub fn new(setting: &'static str, icon: &'static str, title: &'static str) -> Self {
        Self {
            setting,
            icon,
            title,
            detail: None,
            disabled: false,
            inverted: false,
        }
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn inverted(mut self) -> Self {
        self.inverted = true;
        self
    }
}

impl Component for SettingTile {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let on = {
            let model = core.model().read();
            setting_bool_value(&model, self.setting).unwrap_or(false)
        } != self.inverted;
        let setting = self.setting;
        // Set to the other of what it is now, inverted or not.
        let next = on == self.inverted;
        let mut tile = ControlTile::switch(self.icon, self.title, on)
            .disabled(self.disabled)
            .on_press(move |()| {
                if let Some(command) = command_for_setting_change(setting, if next { "true" } else { "false" }) {
                    core.invoke_or_log(command);
                }
            });
        if let Some(detail) = &self.detail {
            tile = tile.detail(detail.clone());
        }
        tile
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.setting)
    }
}

/// One of a few, each a tile with an icon and what it does, sharing the page's width.
#[derive(Clone, PartialEq)]
pub struct PickSetting {
    /// Its value, icon, name and detail.
    pub options: Vec<(String, &'static str, String, String)>,
    pub selected: String,
    pub on_select: EventHandler<String>,
}

impl Component for PickSetting {
    fn render(&self) -> impl IntoElement {
        let width = use_page_width();
        let options = self.options.clone();
        let on_select = self.on_select.clone();
        PickTiles::new(
            self.options
                .iter()
                .map(|(_, icon, label, detail)| Pickable {
                    icon: (*icon).to_string(),
                    label: label.clone(),
                    detail: detail.clone(),
                })
                .collect(),
            self.options.iter().position(|(value, ..)| *value == self.selected),
            width,
            move |index: usize| {
                if let Some((value, ..)) = options.get(index) {
                    on_select.call(value.clone());
                }
            },
        )
        .list_below(118.0)
    }
}

/// A state beside a name, in a word: its dot has the colour of the state, the word is ink and reads on anything.
pub fn state_tag(word: impl Into<String>, tone: UiTone) -> Element {
    let theme = use_theme();
    let vivid = use_vivid();
    // Neither good nor bad, it is only a word.
    let dot = match tone {
        UiTone::Success | UiTone::Accent => Some(vivid.on.to_color()),
        UiTone::Warning => Some(vivid.busy.to_color()),
        UiTone::Danger => Some(vivid.danger.to_color()),
        _ => None,
    };
    rect()
        .height(Size::px(20.0))
        .padding(Gaps::new(0.0, 8.0, 0.0, if dot.is_some() { 7.0 } else { 8.0 }))
        .corner_radius(CornerRadius::new_all(10.0))
        .background(well_color(&theme))
        .direction(Direction::Horizontal)
        .cross_align(Alignment::center())
        .spacing(5.0)
        .maybe_child(dot.map(|dot| {
            rect()
                .width(Size::px(6.0))
                .height(Size::px(6.0))
                .corner_radius(CornerRadius::new_all(3.0))
                .background(dot)
        }))
        .child(
            label()
                .text(word.into())
                .font_size(11.0)
                .font_weight(FontWeight::MEDIUM)
                .max_lines(1)
                .color(theme.color(ThemeRole::Text)),
        )
        .into_element()
}

/// One of many words to choose from, in a capsule of its own. The chosen one is filled green, as a chosen tile is.
#[derive(Clone, PartialEq)]
pub struct ChoiceChip {
    label: String,
    chosen: bool,
    on_press: EventHandler<()>,
    key: DiffKey,
}

impl ChoiceChip {
    pub fn new(label: impl Into<String>, chosen: bool, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            label: label.into(),
            chosen,
            on_press: on_press.into(),
            key: DiffKey::None,
        }
    }
}

impl KeyExt for ChoiceChip {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for ChoiceChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let vivid = use_vivid();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let target = if self.chosen { 1.0 } else { 0.0 };
        let mut chosen = use_transition(target);
        if chosen.target() != target {
            chosen.set(target, 0.2, EASE);
        }
        let t = chosen.value();
        let green = vivid.on.to_color();
        let padding = Gaps::new(0.0, 13.0, 0.0, 13.0);
        let on_press = self.on_press.clone();
        liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(liquid.lift_in(Corners::Capsule, padding))
                .a11y_id(a11y_id)
                .a11y_focusable(true)
                .a11y_role(AccessibilityRole::RadioButton)
                .a11y_alt(self.label.clone())
                .height(Size::px(30.0))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(15.0))
                .background(feedback.background(
                    mix_color(plate_color(&theme, Plate::Rest), green, t),
                    mix_color(plate_color(&theme, Plate::Hover), green, t),
                    mix_color(plate_color(&theme, Plate::Open), green, t),
                ))
                .border(focus_ring_border(
                    focus() == Focus::Keyboard,
                    &theme,
                    plate_edge(&theme),
                ))
                .center()
                .cursor(CursorIcon::Pointer)
                .on_pointer_over(feedback.on_pointer_over())
                .on_pointer_out(feedback.on_pointer_out())
                .on_press(move |_| on_press.call(()))
                .on_key_down(move |e: Event<KeyboardEventData>| {
                    if e.key == Key::Named(NamedKey::Enter) || matches!(&e.key, Key::Character(c) if c == " ") {
                        e.stop_propagation();
                    }
                })
                .child(
                    label()
                        .text(self.label.clone())
                        .font_size(12.5)
                        .font_weight(FontWeight::MEDIUM)
                        .max_lines(1)
                        .color(mix_color(theme.color(ThemeRole::Text), vivid.ink.to_color(), t)),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The colours of the discs on a page's card: Tokyonight's, deep enough to draw an icon with on white.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hue {
    Blue,
    Green,
    Orange,
    Pink,
    Purple,
    Red,
    Teal,
}

impl Hue {
    fn colour(self) -> Color {
        match self {
            Self::Blue => Rgba::rgb(0x2e, 0x7d, 0xe9),
            Self::Green => Rgba::rgb(0x3f, 0x8f, 0x2c),
            Self::Orange => Rgba::rgb(0xd9, 0x6a, 0x14),
            Self::Pink => Rgba::rgb(0xc8, 0x45, 0x90),
            Self::Purple => Rgba::rgb(0x78, 0x47, 0xbd),
            Self::Red => Rgba::rgb(0xdc, 0x3b, 0x57),
            Self::Teal => Rgba::rgb(0x0b, 0x86, 0x8a),
        }
        .to_color()
    }
}

/// What a page sets, as the discs on its card.
fn page_faces(group: SettingsGroupId) -> &'static [(&'static str, Hue)] {
    use Hue::{Blue, Green, Orange, Pink, Purple, Red, Teal};
    match group {
        SettingsGroupId::General => &[
            ("home", Blue),
            ("update", Green),
            ("languages", Purple),
            ("spelling", Orange),
        ],
        SettingsGroupId::Search => &[("search", Blue), ("globe", Teal), ("history", Orange)],
        SettingsGroupId::Privacy => &[
            ("tracking-protection", Green),
            ("cookies", Orange),
            ("history", Blue),
            ("lock", Purple),
        ],
        SettingsGroupId::LookAndFeel => &[("sidebar", Blue), ("palette", Pink), ("tint", Teal), ("motion", Orange)],
        SettingsGroupId::TabManagement => &[("tabs", Blue), ("pin", Red), ("essentials", Orange)],
        SettingsGroupId::Spaces => &[("spaces", Purple), ("space-routing", Teal), ("folder", Orange)],
        SettingsGroupId::Glance => &[("link", Blue), ("glance", Purple), ("split", Green)],
        SettingsGroupId::Vim => &[("keyboard", Green), ("text-cursor", Orange), ("command-line", Blue)],
        SettingsGroupId::Agents => &[
            ("agent", Purple),
            ("dictation", Red),
            ("instructions", Orange),
            ("activity-log", Teal),
        ],
        SettingsGroupId::WebChat => &[("web-chat", Teal), ("panel-right", Blue), ("chat", Pink)],
        SettingsGroupId::Downloads => &[
            ("downloads", Blue),
            ("torrent", Purple),
            ("video", Red),
            ("archive", Orange),
        ],
        SettingsGroupId::Extensions => &[("extension", Green), ("system-process", Blue), ("tool", Orange)],
        SettingsGroupId::Passwords => &[
            ("key", Orange),
            ("passkey", Blue),
            ("payment-card", Green),
            ("address-card", Purple),
        ],
        SettingsGroupId::Permissions => &[
            ("camera", Blue),
            ("microphone", Red),
            ("location", Green),
            ("notifications", Orange),
        ],
        SettingsGroupId::Shortcuts => &[("keyboard", Blue), ("command-line", Purple), ("pointer", Orange)],
        SettingsGroupId::Sync => &[("device-desktop", Blue), ("sync", Green), ("device-phone", Purple)],
    }
}

/// The head's padding, above and beside.
const HEAD_PADDING: (f32, f32) = (22.0, 24.0);
/// How far its action is from the card's corner.
const HEAD_CORNER: f32 = 14.0;
/// The narrowest card with an action in its corner. In a narrower one it is under the words.
const HEAD_CORNER_ROOM: f32 = 440.0;
const FACE: f32 = 46.0;
/// How far one disc lies over the one before it.
const FACE_OVERLAP: f32 = 9.0;

/// The card a page opens with: what it sets as discs, its name, and what is in it. `action` sits in its corner.
#[derive(Clone, PartialEq)]
pub struct PageHead {
    pub faces: Vec<(&'static str, Hue)>,
    pub title: String,
    pub text: Option<String>,
    pub action: Option<Element>,
}

impl PageHead {
    /// The head of what was found.
    pub fn of_search(text: Option<&str>) -> Self {
        Self {
            faces: vec![
                ("search", Hue::Blue),
                ("settings", Hue::Purple),
                ("sliders", Hue::Orange),
            ],
            title: "Search Results".to_string(),
            text: text.map(str::to_string),
            action: None,
        }
    }

    /// The head of the page being shown.
    pub fn of_page(title: &str, text: Option<&str>, action: Option<Element>) -> Self {
        let group = try_consume_context::<SettingsPage>().map_or(SettingsGroupId::General, |page| *page.0.read());
        Self {
            faces: page_faces(group).to_vec(),
            title: title.to_string(),
            text: text.map(str::to_string),
            action,
        }
    }
}

impl Component for PageHead {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        // The words keep to the middle of a wide card, so their lines stay short.
        let width = use_page_width();
        let aside = ((width - 2.0 * HEAD_PADDING.1 - 540.0) / 2.0).max(0.0);
        // Its corner is free only in a card wide enough for the discs and what is beside them.
        let in_corner = width >= HEAD_CORNER_ROOM;
        Tile::new()
            .radius(CARD_RADIUS + 4.0)
            .padding(Gaps::new(
                HEAD_PADDING.0,
                HEAD_PADDING.1,
                HEAD_PADDING.0,
                HEAD_PADDING.1,
            ))
            .spacing(5.0)
            .maybe_child((!self.faces.is_empty()).then(|| {
                rect()
                    .width(Size::fill())
                    .cross_align(Alignment::center())
                    .padding(Gaps::new(0.0, 0.0, 9.0, 0.0))
                    .child(Faces {
                        faces: self.faces.clone(),
                    })
            }))
            .child(
                label()
                    .width(Size::fill())
                    .text(self.title.clone())
                    .font_size(21.0)
                    .font_weight(FontWeight::BOLD)
                    .text_align(TextAlign::Center)
                    .color(theme.color(ThemeRole::Text)),
            )
            .maybe_child(self.text.as_ref().map(|text| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(0.0, aside, 0.0, aside))
                    .child(
                        label()
                            .width(Size::fill())
                            .text(text.clone())
                            .font_size(13.0)
                            .line_height(1.4)
                            .text_align(TextAlign::Center)
                            .color(detail_color(&theme)),
                    )
            }))
            .maybe_child(self.action.clone().map(|action| {
                let place = rect().child(action);
                if in_corner {
                    place.position(
                        Position::new_absolute()
                            .top(HEAD_CORNER - HEAD_PADDING.0)
                            .right(HEAD_CORNER - HEAD_PADDING.1),
                    )
                } else {
                    place
                        .width(Size::fill())
                        .cross_align(Alignment::center())
                        .padding(Gaps::new(9.0, 0.0, 0.0, 0.0))
                }
            }))
    }
}

/// The discs of a [`PageHead`]. They start as a pile and fan out, and then each icon plays what it does.
#[derive(Clone, PartialEq)]
struct Faces {
    faces: Vec<(&'static str, Hue)>,
}

impl Component for Faces {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut fan = use_spring_spec(if reduce_motion { 1.0 } else { 0.0 }, feel::GLIDE);
        let mut plays = use_state(|| 0u64);
        use_hook(move || {
            if reduce_motion {
                return;
            }
            fan.set(1.0, false, None);
            spawn(async move {
                timer(Duration::from_millis(260)).await;
                plays.set(1);
            });
        });
        let count = self.faces.len() as f32;
        let step = FACE - FACE_OVERLAP;
        let spread = fan.value();
        let dark = theme.scheme.is_dark();
        rect()
            .width(Size::px(step * (count - 1.0).max(0.0) + FACE))
            .height(Size::px(FACE))
            .children(self.faces.iter().enumerate().map(|(index, (icon, hue))| {
                let middle = step * (count - 1.0) / 2.0;
                let left = middle + (step * index as f32 - middle) * spread;
                rect()
                    .key(("face", index))
                    // Each over the one before it: siblings have no paint order of their own.
                    .layer(Layer::Relative(index as i16 + 1))
                    .position(Position::new_absolute().left(left).top(0.0))
                    .width(Size::px(FACE))
                    .height(Size::px(FACE))
                    .corner_radius(CornerRadius::new_all(FACE / 2.0))
                    .background(Rgba::from_rgb_alpha(255, 255, 255, if dark { 0.93 } else { 0.97 }).to_color())
                    .border(
                        Border::new()
                            .width(1.0)
                            .alignment(BorderAlignment::Outer)
                            .fill(Color::from_argb(if dark { 60 } else { 26 }, 12, 16, 30)),
                    )
                    .shadow(
                        Shadow::new()
                            .x(0.0)
                            .y(2.0)
                            .blur(7.0)
                            .color(Color::from_argb(30, 0, 0, 0)),
                    )
                    .center()
                    .child(
                        AnimatedIcon::new(*icon)
                            .size(IconSize::Large)
                            .color(hue.colour())
                            .animation(IconAnimation::Event {
                                trigger: *plays.read(),
                                event: enable_event(icon),
                            }),
                    )
                    .into_element()
            }))
    }
}

/// Brings a page in: it rises a little and shows. Give it the page's key, so each page comes in anew.
#[derive(Clone, PartialEq)]
pub struct PageStage {
    pub page: Element,
    pub key: DiffKey,
}

impl Component for PageStage {
    fn render(&self) -> impl IntoElement {
        let reduce_motion = use_glass_appearance().reduce_motion;
        let mut shown = use_transition(0.0);
        let mut rise = use_spring_spec(if reduce_motion { 1.0 } else { 0.0 }, feel::MOVE);
        use_hook(move || {
            shown.set(1.0, 0.18, EASE);
            rise.set(1.0, reduce_motion, None);
        });
        rect()
            .width(Size::fill())
            .opacity(shown.value())
            .offset_y((1.0 - rise.value()) * 14.0)
            .child(self.page.clone())
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::kit::icon_entry;
    use zendia_browser_core::model::BrowserModel;

    /// The settings the pages have a [`SettingTile`] for.
    fn settings_with_a_tile() -> Vec<&'static str> {
        [
            include_str!("general.rs"),
            include_str!("look_and_feel.rs"),
            include_str!("passwords.rs"),
            include_str!("permissions.rs"),
            include_str!("privacy.rs"),
            include_str!("search.rs"),
            include_str!("tabs_and_spaces.rs"),
            include_str!("zendia_groups.rs"),
        ]
        .into_iter()
        // A page with many alike makes them with a `tile` of its own.
        .flat_map(|page| ["SettingTile::new(", " tile("].map(|start| page.split(start).skip(1)))
        .flatten()
        .filter_map(|call| call.trim_start().strip_prefix('"')?.split('"').next())
        .collect()
    }

    #[test]
    fn every_tile_reads_and_sets_a_setting() {
        let model = BrowserModel::default();
        let settings = settings_with_a_tile();
        assert!(settings.len() > 30);
        for setting in settings {
            assert!(setting_bool_value(&model, setting).is_some(), "{setting} has no value");
            for value in ["true", "false"] {
                assert!(
                    command_for_setting_change(setting, value).is_some(),
                    "{setting} is not set"
                );
            }
        }
    }

    #[test]
    fn every_page_has_a_few_discs_that_are_drawn() {
        let found = PageHead::of_search(None).faces;
        for group in SettingsGroupId::ALL {
            let faces = page_faces(*group);
            assert!((3..=4).contains(&faces.len()), "{group:?}");
            for (icon, _) in faces.iter().chain(&found) {
                assert!(icon_entry(icon).is_some(), "{group:?}: {icon}");
            }
        }
    }
}
