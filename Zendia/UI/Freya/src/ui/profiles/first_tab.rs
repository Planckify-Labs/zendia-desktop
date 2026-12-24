/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`FirstTab`]: what the empty tab of a new profile shows until something is opened in it. It says whose browser this
//! is, takes an address right away, and offers what could come along from the profile it was made from.

use super::look_picker::{LookPart, LookPicker};
use super::mark::ProfileMark;
use super::naming::MarkButton;
use super::{ProfileAsk, ProfileAsker, ask_browser};
use crate::ui::core_view::{try_use_core, use_core};
use crate::ui::kit::tile::{Plate, detail_color, plate_color, plate_edge};
use crate::ui::kit::{CapsuleButton, ControlTile, DiscTone, Icon, IconSize, TILE_GAP, TextField, is_text_editing_key};
use crate::ui::theme::{ThemeRole, use_theme};
use crate::ui::vim::use_vim_colour_warning;
use freya::prelude::*;
use zendia_browser_core::commands::Command;
use zendia_browser_core::model::{BrowserModel, TabId};
use zendia_browser_core::profiles::copy::{CopyStep, NewProfileStart, ProfileItem};
use zendia_browser_core::profiles::{MAX_PROFILE_NAME_CHARS, ProfileSummary, clean_profile_name};

const WIDTH: f32 = 580.0;
/// Narrower than this the tiles go two by two, and below the second one under the other.
const FOUR_COLUMNS_FROM: f32 = 520.0;
const TWO_COLUMNS_FROM: f32 = 300.0;
const FIELD_HEIGHT: f32 = 54.0;
/// The least there is above and under it.
const MARGIN: f32 = 28.0;

/// Whether the empty tab `tab_id` (or the window without a tab) shows the start of a new profile.
pub fn shows_first_tab(model: &BrowserModel, tab_id: Option<TabId>) -> bool {
    model.profile_manager.new_start.is_some()
        && !model.is_private_window()
        && tab_id.is_none_or(|tab_id| !model.private_tabs.contains(&tab_id))
}

#[derive(Clone, PartialEq)]
pub struct FirstTab {
    profile: ProfileSummary,
    start: NewProfileStart,
    width: f32,
    ask: ProfileAsker,
    on_go: EventHandler<String>,
    on_copy: EventHandler<ProfileItem>,
    on_tour: EventHandler<()>,
}

impl FirstTab {
    pub fn new(
        profile: ProfileSummary,
        start: NewProfileStart,
        ask: ProfileAsker,
        on_go: impl Into<EventHandler<String>>,
        on_copy: impl Into<EventHandler<ProfileItem>>,
        on_tour: impl Into<EventHandler<()>>,
    ) -> Self {
        Self {
            profile,
            start,
            width: WIDTH,
            ask,
            on_go: on_go.into(),
            on_copy: on_copy.into(),
            on_tour: on_tour.into(),
        }
    }

    /// The room there is for it.
    pub fn width(mut self, room: f32) -> Self {
        self.width = (room - 40.0).clamp(110.0, WIDTH);
        self
    }
}

/// Whether a key pressed in a field here is for the field. The browser's shortcuts stay the browser's: this is a tab, not
/// a dialog.
fn is_for_field(e: &Event<KeyboardEventData>, vim: bool) -> bool {
    match e.key {
        Key::Named(NamedKey::Tab) => false,
        Key::Named(NamedKey::Escape) => e.modifiers.is_empty(),
        _ if is_text_editing_key(e, vim) => {
            e.stop_propagation();
            e.prevent_default();
            true
        }
        _ => false,
    }
}

impl Component for FirstTab {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let text = theme.color(ThemeRole::Text);
        let quiet = detail_color(&theme);
        let vim = try_use_core().is_some_and(|core| core.model().read().vim_mode_enabled);
        let mut picks_look = use_state(|| false);
        let warning = use_vim_colour_warning().filter(|_| *picks_look.read());
        let mut name = use_state(|| self.profile.name.clone());
        let address = use_state(String::new);
        let mut error = use_state(|| None::<String>);
        let address_id = use_a11y();
        let in_address = use_focus(address_id);

        // Renamed somewhere else, as in the Profiles panel.
        let mut known = use_state(|| self.profile.name.clone());
        if *known.peek() != self.profile.name {
            known.set(self.profile.name.clone());
            name.set(self.profile.name.clone());
        }

        let slim = self.width < FOUR_COLUMNS_FROM;
        let (mark, name_size) = if slim { (60.0, 32.0) } else { (76.0, 42.0) };
        let rename = {
            let (ask, id, now) = (self.ask.clone(), self.profile.id.clone(), self.profile.name.clone());
            EventHandler::new(move |typed: String| {
                let Some(wished) = clean_profile_name(&typed).filter(|wished| *wished != now) else {
                    name.set_if_modified(now.clone());
                    return;
                };
                let result = ask.call(ProfileAsk::Change {
                    id: id.clone(),
                    name: Some(wished),
                    symbol: None,
                    colour: None,
                });
                if result.is_err() {
                    name.set(now.clone());
                }
                error.set_if_modified(result.err());
            })
        };
        let typed = name.read().clone();
        let who = rect()
            .width(Size::fill())
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            // The name is a field with 10 px of its own on either side.
            .spacing(if slim { 4.0 } else { 8.0 })
            .child(MarkButton::new(
                ProfileMark::new(self.profile.look, &typed).size(mark),
                *picks_look.read(),
                move |_| {
                    let next = !*picks_look.peek();
                    picks_look.set(next);
                },
            ))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .font_size(name_size)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .child(
                        TextField::new(name)
                            .max_chars(MAX_PROFILE_NAME_CHARS)
                            .on_pre_key_down(move |e: Event<KeyboardEventData>| is_for_field(&e, vim))
                            .corner_radius(CornerRadius::new_all(14.0))
                            .padding(Gaps::new(4.0, 10.0, 4.0, 10.0))
                            .focus_background(plate_color(&theme, Plate::Open))
                            .placeholder(self.profile.name.clone())
                            .color(text)
                            .placeholder_color(quiet)
                            .on_change(move |_| error.set_if_modified(None))
                            .on_blur({
                                let rename = rename.clone();
                                move |typed| rename.call(typed)
                            })
                            .on_submit(move |typed| {
                                rename.call(typed);
                                address_id.request_focus();
                            }),
                    ),
            );

        let looks = (*picks_look.read()).then(|| {
            let (ask, id) = (self.ask.clone(), self.profile.id.clone());
            LookPicker::new(self.profile.look, &typed, move |part: LookPart| {
                let result = ask.call(ProfileAsk::Change {
                    id: id.clone(),
                    name: None,
                    symbol: part.symbol(),
                    colour: part.colour(),
                });
                error.set_if_modified(result.err());
            })
            .colours_window(true)
        });

        let words = error.read().clone().unwrap_or_else(|| {
            format!(
                "Its own spaces, logins, extensions and settings. Nothing is shared with {}.",
                self.start.from_name
            )
        });

        let on_go = self.on_go.clone();
        let field = rect()
            .width(Size::fill())
            .height(Size::px(FIELD_HEIGHT))
            .padding(Gaps::new(0.0, 20.0, 0.0, 20.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(13.0)
            .corner_radius(CornerRadius::new_all(FIELD_HEIGHT / 2.0))
            .background(plate_color(&theme, Plate::Open))
            .border(if in_address() == Focus::Not {
                plate_edge(&theme)
            } else {
                Border::new().width(2.0).alignment(BorderAlignment::Inner).fill(text)
            })
            .child(Icon::new("search").size(IconSize::Large).role(ThemeRole::Text))
            .child(
                rect().width(Size::flex(1.0)).font_size(17.0).child(
                    TextField::new(address)
                        .a11y_id(address_id)
                        .auto_focus(true)
                        .on_pre_key_down(move |e: Event<KeyboardEventData>| is_for_field(&e, vim))
                        .placeholder("Search or enter address")
                        .color(text)
                        .placeholder_color(quiet)
                        .on_submit(move |typed: String| {
                            if !typed.trim().is_empty() {
                                on_go.call(typed.trim().to_string());
                            }
                        }),
                ),
            );

        let columns = if !slim {
            4
        } else if self.width >= TWO_COLUMNS_FROM {
            2
        } else {
            1
        };
        let tiles: Vec<Element> = self
            .start
            .offers
            .iter()
            .map(|offer| {
                let (item, on_copy) = (offer.item, self.on_copy.clone());
                let idle = matches!(offer.step, CopyStep::Ready | CopyStep::Failed(_));
                let tile = ControlTile::new(item.icon(), item.label(), offer.state_text(self.start.with_vim))
                    .tone(match offer.step {
                        CopyStep::Copied(_) => DiscTone::On,
                        CopyStep::Failed(_) => DiscTone::Danger,
                        CopyStep::Ready | CopyStep::Copying => DiscTone::Off,
                    })
                    .active(offer.step == CopyStep::Copying)
                    .on_press(move |_| {
                        if idle {
                            on_copy.call(item);
                        }
                    })
                    .key(item.as_str());
                if columns == 1 { tile } else { tile.stacked() }.into_element()
            })
            .collect();
        let offers =
            (!tiles.is_empty()).then(|| {
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(12.0, 0.0, 0.0, 0.0))
                    .spacing(TILE_GAP + 2.0)
                    .child(
                        label()
                            .text(format!("Copy from {}", self.start.from_name))
                            .font_size(15.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(text),
                    )
                    .child(rect().width(Size::fill()).spacing(TILE_GAP).children(
                        tiles.chunks(columns).enumerate().map(|(index, row)| {
                            rect()
                                .key(index)
                                .width(Size::fill())
                                .direction(Direction::Horizontal)
                                .content(Content::Flex)
                                .spacing(TILE_GAP)
                                .children(row.to_vec())
                                // Fewer than a row of them stay as wide as the rest would be.
                                .children((row.len()..columns).map(|_| rect().width(Size::flex(1.0)).into_element()))
                                .into_element()
                        }),
                    ))
            });
        let on_tour = self.on_tour.clone();
        rect()
            .width(Size::px(self.width))
            .spacing(14.0)
            .child(who)
            .maybe_child(looks)
            .maybe_child(warning)
            .child(
                label()
                    .width(Size::fill())
                    .text(words)
                    .font_size(15.0)
                    .line_height(1.4)
                    .color(if error.read().is_some() {
                        theme.color(ThemeRole::Danger)
                    } else {
                        quiet
                    }),
            )
            .child(field)
            .maybe_child(offers)
            .child(
                rect()
                    .width(Size::fill())
                    .padding(Gaps::new(8.0, 0.0, 0.0, 0.0))
                    .child(CapsuleButton::new("Show me around", move |_| on_tour.call(())).height(30.0)),
            )
    }
}

/// [`FirstTab`] in the middle of the page's place.
#[derive(Clone, PartialEq)]
pub struct FirstTabSurface;

impl Component for FirstTabSurface {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let mut room = use_state(|| (0.0f32, 0.0f32));
        let mut content_height = use_state(|| 0.0f32);
        let (profile, start) = {
            let model = core.model().read();
            let profiles = &model.profile_manager;
            (profiles.active().cloned(), profiles.new_start.clone())
        };
        let (wide, tall) = *room.read();
        let shown = profile.zip(start).filter(|_| wide > 0.0).map(|(profile, start)| {
            let (go, copy, tour) = (core.clone(), core.clone(), core.clone());
            let first_tab = FirstTab::new(
                profile,
                start,
                ask_browser(&core),
                move |input| {
                    go.invoke_or_log(Command::AddressBarSubmit { input, new_tab: false });
                },
                move |item| {
                    copy.invoke_or_log(Command::ProfileCopy { item });
                },
                move |_| {
                    tour.invoke_or_log(Command::OnboardingRestart);
                },
            )
            .width(wide);
            ScrollView::new()
                .width(Size::fill())
                .height(Size::fill())
                .show_scrollbar(false)
                .child(
                    rect()
                        .width(Size::fill())
                        .height(Size::px(tall.max(*content_height.read() + 2.0 * MARGIN)))
                        .center()
                        .child(
                            rect()
                                .on_sized(move |e: Event<SizedEventData>| {
                                    content_height.set_if_modified(e.area.height());
                                })
                                .child(first_tab),
                        ),
                )
        });
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .on_sized(move |e: Event<SizedEventData>| {
                room.set_if_modified((e.area.width(), e.area.height()));
            })
            // What is pressed and typed here is not for the page under it.
            .on_mouse_down(|e: Event<MouseEventData>| e.stop_propagation())
            .on_mouse_up(|e: Event<MouseEventData>| e.stop_propagation())
            .on_key_down(|e: Event<KeyboardEventData>| e.stop_propagation())
            .maybe_child(shown)
    }
}
