/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`ProfilesPanel`]: every profile as a tile, and one more to make another in the same place. It opens from the
//! sidebar's mark, inside the main menu, and before the first window when Zendia asks which profile to open.

use super::edit::{EDIT_HEIGHT, EditCard};
use super::mark::ProfileMark;
use super::naming::{NamingCard, naming_height};
use super::{ProfileAsk, ProfileAsker, ask_at_startup_tile};
use crate::ui::core_view::try_use_core;
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{CONTROL_TILE_HEIGHT, Plate, detail_color, plate_color, plate_edge};
use crate::ui::kit::{Icon, IconSize, KitTooltip, TILE_GAP, TILE_RADIUS, Tile, use_interactive_feedback, use_vivid};
use crate::ui::liquid_glass::Corners;
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::animation::*;
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::profiles::{ProfileManagerState, ProfileSummary};

pub const PANEL_WIDTH: f32 = 348.0;
const PADDING: f32 = 12.0;
/// The naming card on its own, without tiles round it.
const NAMING_PADDING: f32 = 14.0;
const TILE_HEIGHT: f32 = 108.0;
const WIDE_TILE_HEIGHT: f32 = 68.0;
/// Before the first window the marks are what one picks by.
const STARTING_TILE_HEIGHT: f32 = 138.0;
const STARTING_WIDE_TILE_HEIGHT: f32 = 76.0;
/// The narrowest a tile gets where Settings asks for the default.
const CHOICE_TILE_WIDTH: f32 = 130.0;

/// What the panel shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ProfilesPage {
    #[default]
    List,
    /// The list, with a new profile being named in it.
    ListNaming,
    /// Only the naming card.
    Naming,
    Edit(String),
}

impl ProfilesPage {
    /// Where Escape goes from here, or nowhere when the panel is done.
    pub fn back(&self) -> Option<Self> {
        match self {
            Self::List | Self::Naming => None,
            Self::ListNaming | Self::Edit(_) => Some(Self::List),
        }
    }
}

/// How tall the panel is.
pub fn panel_height(state: &ProfileManagerState, page: &ProfilesPage, picks_look: bool) -> f32 {
    let grid = |tiles: usize| {
        let (rows, odd) = ((tiles / 2) as f32, tiles % 2);
        rows * (TILE_HEIGHT + TILE_GAP) + odd as f32 * (WIDE_TILE_HEIGHT + TILE_GAP)
    };
    match page {
        ProfilesPage::Naming => 2.0 * NAMING_PADDING + naming_height(state, picks_look),
        ProfilesPage::ListNaming => {
            2.0 * PADDING + grid(state.profiles.len()) + 27.0 + naming_height(state, picks_look)
        }
        ProfilesPage::List => {
            let ask = if state.are_several() {
                CONTROL_TILE_HEIGHT
            } else {
                -TILE_GAP
            };
            2.0 * PADDING + grid(state.profiles.len() + 1) + ask
        }
        ProfilesPage::Edit(_) => {
            let default_tile = if state.are_several() {
                CONTROL_TILE_HEIGHT + PADDING
            } else {
                0.0
            };
            2.0 * NAMING_PADDING + EDIT_HEIGHT + default_tile
        }
    }
}

/// Which tile the arrows, or h, j, k and l, reach from `at` in a grid of two columns.
fn neighbour(at: Option<usize>, tiles: usize, key: &Key) -> Option<usize> {
    let step: isize = match key {
        Key::Named(NamedKey::ArrowRight) => 1,
        Key::Named(NamedKey::ArrowLeft) => -1,
        Key::Named(NamedKey::ArrowDown) => 2,
        Key::Named(NamedKey::ArrowUp) => -2,
        Key::Character(c) => match c.as_str() {
            "l" => 1,
            "h" => -1,
            "j" => 2,
            "k" => -2,
            _ => return None,
        },
        _ => return None,
    };
    let last = tiles.checked_sub(1)?;
    Some(at.map_or(0, |at| at.saturating_add_signed(step).min(last)))
}

#[derive(Clone, PartialEq)]
pub struct ProfilesPanel {
    state: ProfileManagerState,
    page: State<ProfilesPage>,
    picks_look: State<bool>,
    ask: ProfileAsker,
    on_done: EventHandler<()>,
    /// Before the first window: the marks are larger, and the default is ready for Enter.
    starting: bool,
    /// Whether keys pressed anywhere in the window are for the panel.
    takes_keys: bool,
}

impl ProfilesPanel {
    /// `on_done` is called when there is nothing left to do here, as when a profile's window opens.
    pub fn new(
        state: ProfileManagerState,
        page: State<ProfilesPage>,
        picks_look: State<bool>,
        ask: ProfileAsker,
        on_done: impl Into<EventHandler<()>>,
    ) -> Self {
        Self {
            state,
            page,
            picks_look,
            ask,
            on_done: on_done.into(),
            starting: false,
            takes_keys: true,
        }
    }

    pub fn starting(mut self) -> Self {
        self.starting = true;
        self
    }

    pub fn takes_keys(mut self, takes_keys: bool) -> Self {
        self.takes_keys = takes_keys;
        self
    }

    fn default_index(&self) -> Option<usize> {
        self.state.profiles.iter().position(|profile| profile.is_default)
    }
}

impl Component for ProfilesPanel {
    fn render(&self) -> impl IntoElement {
        let mut page = self.page;
        let mut picks_look = self.picks_look;
        let mut before = use_state(|| None::<ProfileManagerState>);
        let mut cursor = use_state(|| {
            if self.starting {
                self.default_index().or(Some(0))
            } else {
                None
            }
        });
        let vim = try_use_core().is_some_and(|core| core.model().read().vim_mode_enabled);
        let shown = page.read().clone();

        // The symbols and colours of one page are not those of the next.
        let mut last_page = use_state(|| shown.clone());
        if *last_page.peek() != shown {
            last_page.set(shown.clone());
            picks_look.set_if_modified(matches!(shown, ProfilesPage::Edit(_)));
            before.set(None);
        }
        let known = match &*before.read() {
            Some(before) => Self {
                state: before.clone(),
                ..self.clone()
            },
            None => self.clone(),
        };

        let open = {
            let (ask, on_done) = (self.ask.clone(), self.on_done.clone());
            EventHandler::new(move |profile: ProfileSummary| {
                if profile.is_active || ask.call(ProfileAsk::Open(profile.id)).is_ok() {
                    on_done.call(());
                }
            })
        };

        if shown == ProfilesPage::Naming {
            return rect()
                .width(Size::fill())
                .padding(Gaps::new_all(NAMING_PADDING))
                .child(NamingCard::new(
                    known.state.clone(),
                    picks_look,
                    before,
                    known.ask.clone(),
                    known.on_done.clone(),
                ))
                .into_element();
        }
        if let ProfilesPage::Edit(id) = &shown {
            return match known.state.profiles.iter().find(|profile| profile.id == *id) {
                Some(profile) => rect()
                    .width(Size::fill())
                    .padding(Gaps::new_all(if known.starting { 0.0 } else { NAMING_PADDING }))
                    .child(EditCard {
                        state: known.state.clone(),
                        profile: profile.clone(),
                        ask: known.ask.clone(),
                        on_done: EventHandler::new(move |_| page.set(ProfilesPage::List)),
                    })
                    .into_element(),
                // It was deleted meanwhile, here or by another browser.
                None => {
                    page.set(ProfilesPage::List);
                    rect().into_element()
                }
            };
        }

        let naming = shown == ProfilesPage::ListNaming;
        let mut cells: Vec<Element> = self
            .state
            .profiles
            .iter()
            .enumerate()
            .map(|(index, profile)| {
                let id = profile.id.clone();
                ProfileTile {
                    title: profile.name.clone(),
                    detail: known.words_of(profile),
                    mark: ProfileMark::of(profile),
                    starting: known.starting,
                    wide: !naming && known.is_wide(index),
                    pointed: *cursor.read() == Some(index),
                    enabled: known.state.deleting.as_ref() != Some(&profile.id),
                    on_press: EventHandler::new({
                        let (open, profile) = (open.clone(), profile.clone());
                        move |_| open.call(profile.clone())
                    }),
                    kind: TileKind::Profile(EventHandler::new(move |_| page.set(ProfilesPage::Edit(id.clone())))),
                    key: DiffKey::from(&profile.id),
                }
                .into_element()
            })
            .collect();
        if !naming {
            let index = known.state.profiles.len();
            cells.push(
                ProfileTile {
                    title: "New profile".to_string(),
                    detail: String::new(),
                    mark: ProfileMark::empty(),
                    starting: known.starting,
                    wide: known.is_wide(index),
                    pointed: *cursor.read() == Some(index),
                    enabled: true,
                    on_press: EventHandler::new(move |_| page.set(ProfilesPage::ListNaming)),
                    kind: TileKind::New,
                    key: DiffKey::from(&"new-profile"),
                }
                .into_element(),
            );
        }

        let mut rows: Vec<Element> = Vec::new();
        let mut cells = cells.into_iter();
        while let Some(first) = cells.next() {
            let second = cells.next();
            let row = rect()
                .key(rows.len())
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .content(Content::Flex)
                .spacing(TILE_GAP)
                .child(first)
                .maybe_child(second);
            rows.push(row.into_element());
        }

        let tiles = known.state.profiles.len() + 1;
        let (state, open_pointed) = (known.state.clone(), open);
        let takes_keys = known.takes_keys && !naming;
        let letters = known.starting || vim;
        rect()
            .width(Size::fill())
            .padding(Gaps::new_all(if known.starting { 0.0 } else { PADDING }))
            .spacing(TILE_GAP)
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if !takes_keys || (!letters && matches!(e.key, Key::Character(_))) {
                    return;
                }
                let at = *cursor.peek();
                if e.key == Key::Named(NamedKey::Tab) {
                    cursor.set(None);
                } else if let Some(next) = neighbour(at, tiles, &e.key) {
                    e.stop_propagation();
                    e.prevent_default();
                    cursor.set(Some(next));
                } else if e.key == Key::Named(NamedKey::Enter)
                    && let Some(at) = at
                {
                    e.stop_propagation();
                    e.prevent_default();
                    match state.profiles.get(at) {
                        Some(profile) => open_pointed.call(profile.clone()),
                        None => page.set(ProfilesPage::ListNaming),
                    }
                }
            })
            .children(rows)
            .maybe_child(naming.then(|| {
                Tile::new()
                    .padding(Gaps::new(14.0, 13.0, 13.0, 13.0))
                    .child(NamingCard::new(
                        known.state.clone(),
                        picks_look,
                        before,
                        known.ask.clone(),
                        known.on_done.clone(),
                    ))
                    .key("naming")
            }))
            .maybe_child((!naming && known.state.are_several()).then(|| {
                rect()
                    .key("ask")
                    .width(Size::fill())
                    .child(ask_at_startup_tile(&known.state, known.ask.clone()).width(Size::fill()))
            }))
            .into_element()
    }
}

impl ProfilesPanel {
    /// The last tile lies across the panel when it has no other beside it.
    fn is_wide(&self, index: usize) -> bool {
        let tiles = self.state.profiles.len() + 1;
        tiles % 2 == 1 && index + 1 == tiles
    }

    fn words_of(&self, profile: &ProfileSummary) -> String {
        let state = if self.state.deleting.as_ref() == Some(&profile.id) {
            "Closing its window"
        } else if self.starting {
            ""
        } else if profile.is_active {
            "This window"
        } else if profile.in_use {
            "Open"
        } else {
            "Not open"
        };
        let default = if profile.is_default && self.state.are_several() {
            "Default"
        } else {
            ""
        };
        match (state, default) {
            (words, "") | ("", words) => words.to_string(),
            (state, default) => format!("{state} · {default}"),
        }
    }
}

/// What a [`ProfileTile`] is there for.
#[derive(Clone, PartialEq)]
enum TileKind {
    /// Opens a profile. The pencil on it, and the other mouse button, change it.
    Profile(EventHandler<()>),
    /// The way to a new one.
    New,
    /// One of several to choose from, and whether it's the chosen one.
    Choice(bool),
}

/// A profile, or the way to a new one.
#[derive(Clone, PartialEq)]
struct ProfileTile {
    title: String,
    detail: String,
    mark: ProfileMark,
    starting: bool,
    wide: bool,
    /// The arrows are on it: Enter opens it.
    pointed: bool,
    enabled: bool,
    on_press: EventHandler<()>,
    kind: TileKind,
    key: DiffKey,
}

impl Component for ProfileTile {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let enabled = self.enabled;
        let feedback = use_interactive_feedback(enabled);
        let liquid = use_liquid_press(enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let text = theme.color(ThemeRole::Text);
        let (height, mark) = match (self.starting, self.wide) {
            (true, true) => (STARTING_WIDE_TILE_HEIGHT, 48.0),
            (true, false) => (STARTING_TILE_HEIGHT, 60.0),
            (false, true) => (WIDE_TILE_HEIGHT, 42.0),
            (false, false) => (TILE_HEIGHT, 42.0),
        };
        let padding = Gaps::new_all(13.0);
        let on_edit = match &self.kind {
            TileKind::Profile(on_edit) => Some(on_edit.clone()),
            TileKind::New | TileKind::Choice(_) => None,
        };
        let chosen = self.kind == TileKind::Choice(true);
        let lit = self.pointed || chosen;
        let rest = plate_color(&theme, if lit { Plate::Open } else { Plate::Rest });
        let hover = plate_color(&theme, if lit { Plate::Open } else { Plate::Hover });
        let border = if self.pointed {
            Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(text)
        } else {
            focus_ring_border(focus() == Focus::Keyboard, &theme, plate_edge(&theme))
        };
        let words = rect()
            .maybe(!self.wide, |words| words.width(Size::fill()))
            .maybe(self.wide && !self.starting, |words| words.width(Size::flex(1.0)))
            .maybe(self.starting && !self.wide, |words| {
                words.cross_align(Alignment::center())
            })
            .child(
                label()
                    .text(self.title.clone())
                    .font_size(15.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(text),
            )
            .maybe_child((!self.detail.is_empty()).then(|| {
                label()
                    .text(self.detail.clone())
                    .font_size(12.5)
                    .max_lines(1)
                    .text_overflow(TextOverflow::Ellipsis)
                    .color(detail_color(&theme))
            }));
        let mark = if self.kind == TileKind::New {
            // The place for one more: a plus stands where the mark will be.
            rect()
                .width(Size::px(mark))
                .height(Size::px(mark))
                .corner_radius(CornerRadius::new_all(mark / 2.0))
                .background(theme.rgba(ThemeRole::Text).with_alpha(0.16).to_color())
                .center()
                .child(Icon::new("add").size(IconSize::Large).color(text))
                .into_element()
        } else {
            self.mark.clone().size(mark).into_element()
        };
        let content = rect()
            .width(Size::fill())
            .height(Size::fill())
            .content(Content::Flex)
            .maybe(self.wide, |content| {
                content
                    .direction(Direction::Horizontal)
                    .cross_align(Alignment::center())
                    .spacing(13.0)
            })
            .maybe(self.wide && self.starting, |content| {
                content.main_align(Alignment::center())
            })
            .maybe(!self.wide, |content| content.spacing(9.0))
            .maybe(!self.wide && self.starting, |content| {
                content
                    .main_align(Alignment::center())
                    .cross_align(Alignment::center())
                    .spacing(10.0)
            })
            .child(mark)
            .child(words);

        let (on_press, edit_too) = (self.on_press.clone(), on_edit.clone());
        let tile = liquid.attach(
            rect()
                // Lifts into glass while pressed (LiquidGlassEverywhere.md).
                .child(liquid.lift_in(Corners::Fixed(TILE_RADIUS), padding))
                .a11y_id(a11y_id)
                .a11y_focusable(enabled)
                .a11y_role(if matches!(self.kind, TileKind::Choice(_)) {
                    AccessibilityRole::RadioButton
                } else {
                    AccessibilityRole::Button
                })
                .a11y_alt(if self.detail.is_empty() {
                    self.title.clone()
                } else {
                    format!("{}: {}", self.title, self.detail)
                })
                .width(Size::fill())
                .height(Size::px(height))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(TILE_RADIUS))
                .background(feedback.background(rest, hover, plate_color(&theme, Plate::Open)))
                .border(border)
                .opacity(if enabled { 1.0 } else { 0.5 })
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
                .on_secondary_down(move |e: Event<PressEventData>| {
                    e.stop_propagation();
                    if enabled && let Some(edit) = &edit_too {
                        edit.call(());
                    }
                })
                .child(content),
            Some(feedback),
        );
        rect()
            .width(Size::flex(1.0))
            .height(Size::px(height))
            .child(tile)
            .maybe_child(chosen.then(|| {
                rect()
                    .key("chosen")
                    .position(Position::new_absolute().right(12.0).top(12.0))
                    .child(ChosenSign)
            }))
            .maybe_child(on_edit.filter(|_| enabled).map(|on_edit| {
                rect()
                    .position(Position::new_absolute().right(8.0).top(8.0))
                    .child(EditButton {
                        name: self.title.clone(),
                        on_press: on_edit,
                    })
            }))
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The green tick on the chosen one of several tiles, which pops in.
#[derive(Clone, PartialEq)]
struct ChosenSign;

impl Component for ChosenSign {
    fn render(&self) -> impl IntoElement {
        let vivid = use_vivid();
        let still = use_glass_appearance().reduce_motion;
        let pop = use_animation(|conf| {
            conf.on_creation(OnCreation::Run);
            AnimNum::new(0.4, 1.0)
                .duration(Duration::from_millis(340))
                .ease(Ease::Out)
                .function(Function::Back)
        });
        rect()
            .width(Size::px(24.0))
            .height(Size::px(24.0))
            .corner_radius(CornerRadius::new_all(12.0))
            .background(vivid.on.to_color())
            .scale(if still { 1.0 } else { pop.get().value() })
            .center()
            .child(Icon::new("check").size(IconSize::Small).color(vivid.ink.to_color()))
    }
}

/// Which profile Zendia opens by itself, as Settings asks it.
#[derive(Clone, PartialEq)]
pub struct DefaultProfileTiles {
    pub state: ProfileManagerState,
    pub width: f32,
    pub ask: ProfileAsker,
}

impl Component for DefaultProfileTiles {
    fn render(&self) -> impl IntoElement {
        let columns = (((self.width + TILE_GAP) / (CHOICE_TILE_WIDTH + TILE_GAP)) as usize).max(1);
        let each = (self.width - TILE_GAP * (columns - 1) as f32) / columns as f32;
        let tiles: Vec<Element> = self
            .state
            .profiles
            .iter()
            .map(|profile| {
                let (ask, id) = (self.ask.clone(), profile.id.clone());
                rect()
                    .key(&profile.id)
                    .width(Size::px(each))
                    .content(Content::Flex)
                    .direction(Direction::Horizontal)
                    .child(ProfileTile {
                        title: profile.name.clone(),
                        detail: String::new(),
                        mark: ProfileMark::of(profile),
                        starting: false,
                        wide: false,
                        pointed: false,
                        enabled: true,
                        on_press: EventHandler::new(move |_| {
                            let _ = ask.call(ProfileAsk::MakeDefault(id.clone()));
                        }),
                        kind: TileKind::Choice(profile.is_default),
                        key: DiffKey::None,
                    })
                    .into_element()
            })
            .collect();
        rect()
            .a11y_role(AccessibilityRole::RadioGroup)
            .a11y_alt("Default profile")
            .width(Size::px(self.width))
            .spacing(TILE_GAP)
            .children(tiles.chunks(columns).enumerate().map(|(index, row)| {
                rect()
                    .key(index)
                    .direction(Direction::Horizontal)
                    .spacing(TILE_GAP)
                    .children(row.to_vec())
                    .into_element()
            }))
    }
}

#[derive(Clone, PartialEq)]
struct EditButton {
    name: String,
    on_press: EventHandler<()>,
}

impl Component for EditButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(true);
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let words = format!("Change {}", self.name);
        let on_press = self.on_press.clone();
        KitTooltip::new(words.clone()).child(
            liquid.attach(
                rect()
                    .child(liquid.lift(Corners::Capsule))
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt(words)
                    .width(Size::px(32.0))
                    .height(Size::px(32.0))
                    .corner_radius(CornerRadius::new_all(16.0))
                    .background(feedback.background(
                        Color::TRANSPARENT,
                        plate_color(&theme, Plate::Hover),
                        plate_color(&theme, Plate::Open),
                    ))
                    .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                    .center()
                    .cursor(CursorIcon::Pointer)
                    .on_pointer_over(feedback.on_pointer_over())
                    .on_pointer_out(feedback.on_pointer_out())
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on_press.call(());
                    })
                    .child(
                        Icon::new("edit")
                            .size(IconSize::Regular)
                            .color(if feedback.is_hovered() {
                                theme.color(ThemeRole::Text)
                            } else {
                                detail_color(&theme)
                            }),
                    ),
                Some(feedback),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_and_letters_walk_two_columns() {
        let key = |c: &str| Key::Character(c.to_string());
        assert_eq!(neighbour(None, 4, &key("j")), Some(0));
        assert_eq!(neighbour(Some(0), 4, &Key::Named(NamedKey::ArrowRight)), Some(1));
        assert_eq!(neighbour(Some(1), 4, &key("j")), Some(3));
        assert_eq!(neighbour(Some(3), 4, &key("j")), Some(3));
        assert_eq!(neighbour(Some(1), 4, &key("k")), Some(0));
        assert_eq!(neighbour(Some(1), 4, &key("x")), None);
        assert_eq!(neighbour(Some(0), 0, &key("j")), None);
    }

    #[test]
    fn escape_goes_back_before_it_closes() {
        assert_eq!(ProfilesPage::Edit("a".into()).back(), Some(ProfilesPage::List));
        assert_eq!(ProfilesPage::ListNaming.back(), Some(ProfilesPage::List));
        assert_eq!(ProfilesPage::List.back(), None);
        assert_eq!(ProfilesPage::Naming.back(), None);
    }
}
