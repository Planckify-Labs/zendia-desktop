/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! [`EditCard`]: a profile's name, symbol and colour, whether it's the default, and its end.

use super::look_picker::{LOOK_PICKER_HEIGHT, LookPart, LookPicker};
use super::mark::ProfileMark;
use super::{ProfileAsk, ProfileAsker};
use crate::ui::kit::tile::detail_color;
use crate::ui::kit::{CapsuleButton, ControlTile, DiscTone, TextField};
use crate::ui::theme::{ThemeRole, use_theme};
use crate::ui::vim::use_vim_colour_warning;
use freya::prelude::*;
use std::time::{Duration, Instant};
use zendia_browser_core::profiles::{MAX_PROFILE_NAME_CHARS, ProfileManagerState, ProfileSummary, clean_profile_name};

/// The longest there may be between the two presses of a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
pub const GAP: f32 = 12.0;
const FOOT_HEIGHT: f32 = 38.0;
/// How tall the card is without its padding and the tile that makes it the default.
pub const EDIT_HEIGHT: f32 = 44.0 + GAP + LOOK_PICKER_HEIGHT + GAP + FOOT_HEIGHT;

#[derive(Clone, PartialEq)]
pub struct EditCard {
    pub state: ProfileManagerState,
    pub profile: ProfileSummary,
    pub ask: ProfileAsker,
    pub on_done: EventHandler<()>,
}

/// What stands in the way of deleting it, if anything does.
fn why_it_stays(state: &ProfileManagerState, profile: &ProfileSummary) -> Option<&'static str> {
    if !state.are_several() {
        Some("Your only profile stays.")
    } else if profile.is_active {
        Some("To delete it, use another profile’s window.")
    } else {
        None
    }
}

fn what_goes(state: &ProfileManagerState, profile: &ProfileSummary) -> String {
    let mut words = format!("Delete {} with its tabs, history and logins?", profile.name);
    if profile.in_use {
        words.push_str(" Its window closes.");
    }
    if profile.is_default
        && let Some(next) = state.profiles.iter().find(|other| other.id != profile.id)
    {
        words.push_str(&format!(" {} becomes the default.", next.name));
    }
    words
}

impl Component for EditCard {
    fn render(&self) -> impl IntoElement {
        let theme = use_theme();
        let profile = self.profile.clone();
        let name = use_state(|| profile.name.clone());
        let mut error = use_state(|| None::<String>);
        let mut deletes = use_state(|| false);
        let warning = use_vim_colour_warning().filter(|_| profile.is_active);
        // "Delete" comes to lie under the pointer that pressed "Delete…": a double click is no answer.
        let mut asked_at = use_state(Instant::now);

        // A name that can't be had stays as it was.
        let rename = {
            let (ask, profile) = (self.ask.clone(), profile.clone());
            Callback::new(move |typed: String| {
                let Some(wished) = clean_profile_name(&typed).filter(|wished| *wished != profile.name) else {
                    return true;
                };
                let result = ask.call(ProfileAsk::Change {
                    id: profile.id.clone(),
                    name: Some(wished),
                    symbol: None,
                    colour: None,
                });
                let renamed = result.is_ok();
                error.set_if_modified(result.err());
                renamed
            })
        };
        let done = {
            let (rename, on_done) = (rename.clone(), self.on_done.clone());
            EventHandler::new(move |_: ()| {
                if rename.call(name.peek().clone()) {
                    on_done.call(());
                }
            })
        };

        let typed = name.read().clone();
        let shown_name = if typed.trim().is_empty() { &profile.name } else { &typed };
        let line = rect()
            .width(Size::fill())
            .height(Size::px(44.0))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(12.0)
            .child(ProfileMark::new(profile.look, shown_name))
            .child(
                rect()
                    .width(Size::flex(1.0))
                    .font_size(20.0)
                    .font_weight(FontWeight::SEMI_BOLD)
                    .child(
                        TextField::new(name)
                            .auto_focus(true)
                            .select_all_on_open(true)
                            .max_chars(MAX_PROFILE_NAME_CHARS)
                            .placeholder(profile.name.clone())
                            .color(theme.color(ThemeRole::Text))
                            .placeholder_color(detail_color(&theme))
                            .on_change(move |_| error.set_if_modified(None))
                            .on_blur(move |typed| {
                                rename.call(typed);
                            })
                            .on_submit({
                                let done = done.clone();
                                move |_| done.call(())
                            }),
                    ),
            )
            .child(CapsuleButton::new("Done", done).primary(true).height(40.0));

        let picker = LookPicker::new(profile.look, shown_name, {
            let (ask, id) = (self.ask.clone(), profile.id.clone());
            move |part: LookPart| {
                let result = ask.call(ProfileAsk::Change {
                    id: id.clone(),
                    name: None,
                    symbol: part.symbol(),
                    colour: part.colour(),
                });
                error.set_if_modified(result.err());
            }
        })
        .colours_window(profile.is_active);

        let default_tile = self.state.are_several().then(|| {
            let (title, value) = if profile.is_default {
                let value = if self.state.ask_at_startup {
                    "Already selected when Zendia asks"
                } else {
                    "Opens when Zendia starts"
                };
                ("Default profile", value.to_string())
            } else {
                let now = self.state.default_profile().map_or("", |profile| profile.name.as_str());
                ("Make default", format!("Now it’s {now}"))
            };
            let (ask, id, is_default) = (self.ask.clone(), profile.id.clone(), profile.is_default);
            ControlTile::new("star", title, value)
                .tone(if profile.is_default {
                    DiscTone::On
                } else {
                    DiscTone::Off
                })
                .width(Size::fill())
                .on_press(move |_| {
                    if !is_default {
                        let result = ask.call(ProfileAsk::MakeDefault(id.clone()));
                        error.set_if_modified(result.err());
                    }
                })
        });

        let stays = why_it_stays(&self.state, &profile);
        let note = if let Some(why) = &*error.read() {
            why.clone()
        } else if *deletes.read() {
            what_goes(&self.state, &profile)
        } else {
            stays.unwrap_or_default().to_string()
        };
        let foot = rect()
            .width(Size::fill())
            .min_height(Size::px(FOOT_HEIGHT))
            .direction(Direction::Horizontal)
            .content(Content::Flex)
            .cross_align(Alignment::center())
            .spacing(8.0)
            .child(
                label()
                    .a11y_role(AccessibilityRole::Status)
                    .width(Size::flex(1.0))
                    .text(note)
                    .font_size(13.0)
                    .max_lines(5)
                    .color(if error.read().is_some() {
                        theme.color(ThemeRole::Danger)
                    } else {
                        detail_color(&theme)
                    }),
            );
        let foot = if *deletes.read() {
            let (ask, id, on_done) = (self.ask.clone(), profile.id.clone(), self.on_done.clone());
            foot.child(
                CapsuleButton::new("Keep", move |_| deletes.set(false))
                    .height(FOOT_HEIGHT)
                    .key("keep"),
            )
            .child(
                CapsuleButton::new("Delete", move |_| {
                    if asked_at.peek().elapsed() < DOUBLE_CLICK {
                        return;
                    }
                    match ask.call(ProfileAsk::Delete(id.clone())) {
                        Ok(()) => on_done.call(()),
                        Err(why) => {
                            deletes.set(false);
                            error.set(Some(why));
                        }
                    }
                })
                .danger(true)
                .height(FOOT_HEIGHT)
                .key("delete"),
            )
        } else {
            foot.child(
                CapsuleButton::new("Delete…", move |_| {
                    error.set_if_modified(None);
                    asked_at.set(Instant::now());
                    deletes.set(true);
                })
                .danger(false)
                .disabled(stays.is_some())
                .height(FOOT_HEIGHT)
                .key("ask"),
            )
        };
        rect()
            .width(Size::fill())
            .spacing(GAP)
            .child(line)
            .child(picker)
            .maybe_child(warning)
            .maybe_child(default_tile)
            .child(foot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, name: &str) -> ProfileSummary {
        ProfileSummary {
            id: id.to_string(),
            name: name.to_string(),
            look: Default::default(),
            path: String::new(),
            is_default: false,
            is_active: false,
            in_use: false,
        }
    }

    #[test]
    fn it_says_what_deleting_takes_along() {
        let mut state = ProfileManagerState {
            profiles: vec![profile("a", "Personal"), profile("b", "Work")],
            ..Default::default()
        };
        assert_eq!(
            what_goes(&state, &state.profiles[1]),
            "Delete Work with its tabs, history and logins?"
        );
        state.profiles[0].is_default = true;
        state.profiles[0].in_use = true;
        assert_eq!(
            what_goes(&state, &state.profiles[0]),
            "Delete Personal with its tabs, history and logins? Its window closes. Work becomes the default."
        );
        assert_eq!(why_it_stays(&state, &state.profiles[0]), None);
        state.profiles[0].is_active = true;
        assert!(why_it_stays(&state, &state.profiles[0]).is_some());
    }
}
