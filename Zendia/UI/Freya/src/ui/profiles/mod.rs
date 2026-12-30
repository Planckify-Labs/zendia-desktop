/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Making, choosing and changing profiles (`Documentation/Profiles.md`).
//!
//! The same [`ProfilesPanel`] shows in three places: in a popup of its own ([`ProfilesPopup`]), inside the main menu, and
//! before the first window ([`run_startup_profile_picker`]). What somebody does in it goes out as a [`ProfileAsk`],
//! which the browser turns into a command and the window before it into a change of the registry.

mod arrival;
mod edit;
mod first_tab;
mod home_tab;
mod look_picker;
mod mark;
mod naming;
mod panel;
mod startup;
mod startup_stage;

pub use arrival::ProfileArrival;
pub use edit::EditCard;
pub use first_tab::{FirstTab, FirstTabSurface, shows_first_tab};
pub use home_tab::{HomeTab, HomeTabSurface, ProfileLogoCradle, shows_home_tab};
pub use look_picker::{LookPart, LookPicker};
pub use mark::{Gaze, ProfileMark};
pub use naming::{MarkButton, NamingCard};
pub use panel::{DefaultProfileTiles, PANEL_WIDTH, ProfilesPage, ProfilesPanel, panel_height};
pub use startup::{StartupPicker, StartupPickerView, link_words, run_startup_profile_picker};

use crate::ui::chrome::menus::state::{compute_app_menu_origin, use_menu_state};
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::kit::{ControlTile, DiscTone, HeightGlide, MorphPopup, surface_glass};
use crate::ui::liquid_glass::use_glass_appearance;
use crate::ui::vim::{VIM_COLOUR_WARNING_HEIGHT, use_vim_colour_warning};
use freya::prelude::*;
use zendia_browser_core::commands::{Command, CommandError};
use zendia_browser_core::profiles::ProfileManagerState;
use zendia_browser_core::profiles::look::{ProfileColour, ProfileSymbol};

/// The popup's corners, concentric with the tiles in it.
const POPUP_RADIUS: f32 = 28.0;

/// A profile somebody wants. What they didn't pick comes from the name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileWish {
    pub name: String,
    pub symbol: Option<ProfileSymbol>,
    pub colour: Option<ProfileColour>,
}

/// What somebody does with profiles.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProfileAsk {
    /// Go to a profile's window, or open one.
    Open(String),
    Make(ProfileWish),
    Change {
        id: String,
        name: Option<String>,
        symbol: Option<ProfileSymbol>,
        colour: Option<ProfileColour>,
    },
    MakeDefault(String),
    Delete(String),
    AskAtStartup(bool),
}

/// Does it, or says why it can't be done.
pub type ProfileAsker = Callback<ProfileAsk, Result<(), String>>;

/// Does what is asked for with the browser's commands.
pub fn ask_browser(core: &CoreView) -> ProfileAsker {
    let core = core.clone();
    Callback::new(move |ask| {
        let command = match ask {
            ProfileAsk::Open(profile_id) => Command::ProfileLaunch { profile_id },
            ProfileAsk::Make(wish) => Command::ProfileCreate {
                name: wish.name,
                symbol: wish.symbol,
                colour: wish.colour,
                directory: None,
            },
            ProfileAsk::Change {
                id,
                name,
                symbol,
                colour,
            } => Command::ProfileEdit {
                profile_id: id,
                name,
                symbol,
                colour,
            },
            ProfileAsk::MakeDefault(profile_id) => Command::ProfileSetDefault { profile_id },
            ProfileAsk::Delete(profile_id) => Command::ProfileDelete {
                profile_id,
                delete_files: true,
            },
            ProfileAsk::AskAtStartup(enabled) => Command::ProfileSetAskAtStartup { enabled },
        };
        core.invoke(command).map_err(|error| match error {
            CommandError::InvalidArgument { message, .. } => message,
            other => other.to_string(),
        })
    })
}

/// The tile that says whether Zendia asks which profile to open when it starts.
pub fn ask_at_startup_tile(state: &ProfileManagerState, ask: ProfileAsker) -> ControlTile {
    let several = state.are_several();
    let on = several && state.ask_at_startup;
    let value = if !several {
        "For when you have two profiles or more".to_string()
    } else if on {
        "On. You pick each time Zendia starts".to_string()
    } else {
        let default = state.default_profile().map_or("", |profile| profile.name.as_str());
        format!("Off. Opens {default}")
    };
    ControlTile::switch("restart", "Ask at startup", on)
        .value(value)
        .tone(if on { DiscTone::On } else { DiscTone::Off })
        .disabled(!several)
        .on_press(move |_| {
            let _ = ask.call(ProfileAsk::AskAtStartup(!on));
        })
}

/// The Profiles panel in a popup that grows out of the sidebar's mark, or out of the menu button without one.
#[derive(Clone, PartialEq)]
pub struct ProfilesPopup;

impl Component for ProfilesPopup {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let menus = use_menu_state();
        let open = *menus.profiles_open.read();
        let mut ever_opened = use_state(|| open);
        let picks_look = use_state(|| false);
        let still = use_glass_appearance().reduce_motion;
        if open && !*ever_opened.peek() {
            ever_opened.set(true);
        }
        if !open && !*ever_opened.peek() {
            return rect().into_element();
        }
        let anchor = *menus.profiles_anchor.read();
        let mut page = menus.profiles_page;
        let shown = page.read().clone();
        let state = core
            .read_slices(crate::ui::core_view::SliceMask::PROFILES)
            .profile_manager
            .clone();

        let root = *Platform::get().current_window().root_size.read();
        let window = (root.width.max(320.0), root.height.max(240.0));
        let width = PANEL_WIDTH.min(window.0 - 20.0);
        let room = window.1 - 32.0;
        let edits_this = matches!(&shown, ProfilesPage::Edit(id) if state.active_profile_id.as_ref() == Some(id));
        let warning = use_vim_colour_warning().filter(|_| edits_this);
        let warning_height = warning.map_or(0.0, |_| VIM_COLOUR_WARNING_HEIGHT + edit::GAP);
        let height = (panel_height(&state, &shown, *picks_look.read()) + warning_height).min(room);
        let origin = compute_app_menu_origin(anchor, (width, height), window);

        MorphPopup::new(
            open,
            (anchor.x, anchor.y, anchor.width, anchor.height),
            origin,
            (width, height),
        )
        .radius(POPUP_RADIUS)
        .animate_on_mount(true)
        .on_dismiss(move |_| menus.close_profiles())
        .on_escape(move |_| {
            let back = page.peek().back();
            match back {
                Some(back) => page.set(back),
                None => menus.close_profiles(),
            }
        })
        .content(
            surface_glass(POPUP_RADIUS).pops_in(still).child(
                rect()
                    .a11y_role(AccessibilityRole::Dialog)
                    .a11y_alt("Profiles")
                    .width(Size::px(width))
                    .corner_radius(CornerRadius::new_all(POPUP_RADIUS))
                    .overflow(Overflow::Clip)
                    .child(panel_in_room(
                        room,
                        page_subject(&shown),
                        ProfilesPanel::new(state, page, picks_look, ask_browser(&core), move |_| {
                            menus.close_profiles();
                        })
                        .takes_keys(open),
                    )),
            ),
        )
        .into_element()
    }
}

/// Tells a panel's pages apart, for the glide from one to the next.
pub(crate) fn page_subject(page: &ProfilesPage) -> u64 {
    match page {
        ProfilesPage::List => 1,
        ProfilesPage::ListNaming => 2,
        ProfilesPage::Naming => 3,
        ProfilesPage::Edit(_) => 4,
    }
}

/// `inside` as tall as it is, which scrolls once it's taller than `room`.
pub(crate) fn panel_in_room(room: f32, subject: u64, inside: impl IntoElement) -> Element {
    HeightGlide::new(subject)
        .child(
            ScrollView::new()
                .width(Size::fill())
                .height(Size::auto())
                .max_height(Size::px(room))
                .show_scrollbar(false)
                .child(inside),
        )
        .into_element()
}
