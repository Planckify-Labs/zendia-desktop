/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`NamingCard`]: the whole of making a profile, which is a name. Enter, the button or a suggestion makes it and opens
//! its window.

use super::look_picker::{LOOK_PICKER_HEIGHT, LookPart, LookPicker};
use super::mark::ProfileMark;
use super::{ProfileAsk, ProfileAsker, ProfileWish};
use crate::ui::kit::focus_trap::focus_ring_border;
use crate::ui::kit::liquid::use_liquid_press;
use crate::ui::kit::tile::{Plate, detail_color, plate_color, plate_edge};
use crate::ui::kit::{CapsuleButton, KitTooltip, TextField, use_interactive_feedback};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{ThemeRole, use_theme};
use freya::prelude::*;
use std::time::Duration;
use zendia_browser_core::profiles::look::{ProfileColour, ProfileSymbol};
use zendia_browser_core::profiles::{MAX_PROFILE_NAME_CHARS, ProfileManagerState, clean_profile_name};

/// How long the card says what it opens before it goes. The new window needs about as long.
const OPENING_SHOWN: Duration = Duration::from_millis(700);
const LINE_HEIGHT: f32 = 44.0;
const CHIP_HEIGHT: f32 = 36.0;
const NOTE_HEIGHT: f32 = 18.0;
const GAP: f32 = 12.0;

/// How tall the card is without its padding.
pub fn naming_height(state: &ProfileManagerState, picks_look: bool) -> f32 {
    let mut height = LINE_HEIGHT + GAP + NOTE_HEIGHT;
    if !state.suggested_names().is_empty() {
        height += CHIP_HEIGHT + GAP;
    }
    if picks_look {
        height += LOOK_PICKER_HEIGHT + GAP;
    }
    height
}

#[derive(Clone, PartialEq)]
pub struct NamingCard {
    state: ProfileManagerState,
    /// Whether the symbols and colours are open. Whoever holds the card has to know its height.
    picks_look: State<bool>,
    /// The profiles as they were when one was asked for. While its window opens, the card stays as it was then: the new
    /// one is no twin of itself, and the names to take don't move up.
    before: State<Option<ProfileManagerState>>,
    ask: ProfileAsker,
    on_done: EventHandler<()>,
    key: DiffKey,
}

impl KeyExt for NamingCard {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl NamingCard {
    /// `on_done` is called once the profile's window is on its way.
    pub fn new(
        state: ProfileManagerState,
        picks_look: State<bool>,
        before: State<Option<ProfileManagerState>>,
        ask: ProfileAsker,
        on_done: impl Into<EventHandler<()>>,
    ) -> Self {
        Self {
            state,
            picks_look,
            before,
            ask,
            on_done: on_done.into(),
            key: DiffKey::None,
        }
    }
}

impl Component for NamingCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let mut name = use_state(String::new);
        let mut symbol = use_state(|| None::<ProfileSymbol>);
        let mut colour = use_state(|| None::<ProfileColour>);
        let mut opening = use_state(|| None::<String>);
        let mut error = use_state(|| None::<String>);
        let mut picks_look = self.picks_look;
        let mut before = self.before;

        let typed = name.read().clone();
        let twin = self.state.named(&typed).cloned();
        // Without a name it's a numbered one, such as "Profile 2".
        let named = if typed.trim().is_empty() { "Profile" } else { &typed };
        let mut look = self.state.look_for(named);
        look.symbol = symbol().unwrap_or(look.symbol);
        look.colour = colour().unwrap_or(look.colour);
        let busy = opening.read().is_some();

        let make = {
            let (ask, on_done, state) = (self.ask.clone(), self.on_done.clone(), self.state.clone());
            EventHandler::new(move |wished: String| {
                if opening.peek().is_some() {
                    return;
                }
                let twin = state.named(&wished);
                let shown = twin.map_or_else(|| wished.clone(), |twin| twin.name.clone());
                before.set(Some(state.clone()));
                let asked = ask.call(match twin {
                    Some(twin) => ProfileAsk::Open(twin.id.clone()),
                    None => ProfileAsk::Make(ProfileWish {
                        name: wished,
                        symbol: *symbol.peek(),
                        colour: *colour.peek(),
                    }),
                });
                if let Err(why) = asked {
                    before.set(None);
                    error.set(Some(why));
                    return;
                }
                error.set(None);
                opening.set(Some(shown));
                let on_done = on_done.clone();
                spawn(async move {
                    timer(OPENING_SHOWN).await;
                    on_done.call(());
                });
            })
        };

        let face = if busy || twin.is_some() || clean_profile_name(&typed).is_some() || symbol().is_some() {
            match &twin {
                Some(twin) => ProfileMark::of(twin),
                None => ProfileMark::new(look, named),
            }
        } else if let Some(colour) = colour() {
            ProfileMark::new(
                zendia_browser_core::profiles::look::ProfileLook { colour, ..look },
                named,
            )
        } else {
            ProfileMark::empty()
        };
        let line = rect()
            .width(Size::fill())
            .height(Size::px(LINE_HEIGHT))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .child(
                MarkButton::new(face.busy(busy), *picks_look.read(), move |_| {
                    let next = !*picks_look.peek();
                    picks_look.set(next);
                })
                .into_element(),
            )
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .font_size(20.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .child(
                        TextField::new(name)
                            .auto_focus(true)
                            .placeholder("Name it")
                            .max_chars(MAX_PROFILE_NAME_CHARS)
                            .read_only(busy)
                            .color(theme.color(ThemeRole::Text))
                            .placeholder_color(detail_color(&theme))
                            .on_change(move |_| error.set_if_modified(None))
                            .on_submit({
                                let make = make.clone();
                                move |text| make.call(text)
                            }),
                    ),
            )
            .child(
                CapsuleButton::new(if twin.is_some() { "Open" } else { "Create" }, {
                    let make = make.clone();
                    move |_| make.call(name.peek().clone())
                })
                .primary(true)
                .disabled(busy)
                .height(40.0),
            );

        let suggestions = self.state.suggested_names();
        let chips = (!suggestions.is_empty()).then(|| {
            rect()
                .width(Size::fill())
                .direction(Direction::Horizontal)
                .spacing(7.0)
                .children(suggestions.into_iter().map(|suggestion| {
                    SuggestionChip {
                        name: suggestion,
                        mark: ProfileMark::new(self.state.look_for(suggestion), suggestion).size(20.0),
                        enabled: !busy,
                        on_press: EventHandler::new({
                            let make = make.clone();
                            move |_| {
                                name.set(suggestion.to_string());
                                make.call(suggestion.to_string());
                            }
                        }),
                    }
                    .into_element()
                }))
        });

        let note = match (&*opening.read(), &*error.read(), &twin) {
            (Some(name), ..) if name.trim().is_empty() => "Opening it".to_string(),
            (Some(name), ..) => format!("Opening {}", name.trim()),
            (None, Some(why), _) => why.clone(),
            (None, None, Some(twin)) => format!("You already have {}.", twin.name),
            (None, None, None) => "Its own spaces, logins, extensions and settings.".to_string(),
        };
        rect()
            .width(Size::fill())
            .spacing(GAP)
            .child(line)
            .maybe_child((*picks_look.read()).then(|| {
                LookPicker::new(look, &typed, move |part: LookPart| match part {
                    LookPart::Symbol(picked) => symbol.set(Some(picked)),
                    LookPart::Colour(picked) => colour.set(Some(picked)),
                })
            }))
            .maybe_child(chips)
            .child(
                label()
                    .a11y_role(AccessibilityRole::Status)
                    .width(Size::fill())
                    .text(note)
                    .font_size(13.0)
                    .max_lines(2)
                    .color(if error.read().is_some() {
                        theme.color(ThemeRole::Danger)
                    } else {
                        detail_color(&theme)
                    }),
            )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// A profile's mark that opens the avatars, symbols and colours.
#[derive(Clone, PartialEq)]
pub struct MarkButton {
    mark: ProfileMark,
    open: bool,
    on_press: EventHandler<()>,
}

impl MarkButton {
    pub fn new(mark: ProfileMark, open: bool, on_press: impl Into<EventHandler<()>>) -> Self {
        Self {
            mark,
            open,
            on_press: on_press.into(),
        }
    }
}

impl Component for MarkButton {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let liquid = use_liquid_press(true);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let on_press = self.on_press.clone();
        KitTooltip::new("Avatar and colour").enabled(!self.open).child(
            liquid.attach(
                rect()
                    .a11y_id(a11y_id)
                    .a11y_focusable(true)
                    .a11y_role(AccessibilityRole::Button)
                    .a11y_alt("Avatar and colour")
                    .corner_radius(CornerRadius::new_all(999.0))
                    .border(focus_ring_border(focus() == Focus::Keyboard, &theme, Border::new()))
                    .cursor(CursorIcon::Pointer)
                    .on_press(move |e: Event<PressEventData>| {
                        e.stop_propagation();
                        on_press.call(());
                    })
                    .child(self.mark.clone()),
                None,
            ),
        )
    }
}

/// A name to take with one press.
#[derive(Clone, PartialEq)]
struct SuggestionChip {
    name: &'static str,
    mark: ProfileMark,
    enabled: bool,
    on_press: EventHandler<()>,
}

impl Component for SuggestionChip {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let feedback = use_interactive_feedback(self.enabled);
        let liquid = use_liquid_press(self.enabled);
        let a11y_id = use_a11y();
        let focus = use_focus(a11y_id);
        let padding = Gaps::new(0.0, 14.0, 0.0, 8.0);
        let (enabled, on_press) = (self.enabled, self.on_press.clone());
        liquid.attach(
            rect()
                .child(liquid.lift_in(Corners::Capsule, padding))
                .a11y_id(a11y_id)
                .a11y_focusable(enabled)
                .a11y_role(AccessibilityRole::Button)
                .a11y_alt(format!("Create {}", self.name))
                .height(Size::px(CHIP_HEIGHT))
                .padding(padding)
                .corner_radius(CornerRadius::new_all(CHIP_HEIGHT / 2.0))
                .background(feedback.background(
                    plate_color(&theme, Plate::Rest),
                    plate_color(&theme, Plate::Hover),
                    plate_color(&theme, Plate::Open),
                ))
                .border(focus_ring_border(
                    enabled && focus() == Focus::Keyboard,
                    &theme,
                    plate_edge(&theme),
                ))
                .direction(Direction::Horizontal)
                .cross_align(Alignment::center())
                .spacing(8.0)
                .opacity(if enabled { 1.0 } else { 0.45 })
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
                .child(self.mark.clone())
                .child(
                    label()
                        .text(self.name)
                        .font_size(13.5)
                        .font_weight(FontWeight::MEDIUM)
                        .max_lines(1)
                        .color(theme.color(ThemeRole::Text)),
                ),
            Some(feedback),
        )
    }

    fn render_key(&self) -> DiffKey {
        DiffKey::from(&self.name)
    }
}
