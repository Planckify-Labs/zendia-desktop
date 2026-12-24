/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Gallery section for profiles (`Documentation/Profiles.md`). Its profiles are real ones in a throwaway folder, so
//! that everything on these panels does what it says.

use crate::gallery::registry::GalleryCore;
use crate::gallery::sections::{demo_card, glass_backdrop, state_caption};
use crate::ui::core_view::use_core;
use crate::ui::kit::surface_glass;
use crate::ui::profiles::{
    FirstTab, HomeTab, PANEL_WIDTH, ProfileMark, ProfilesPage, ProfilesPanel, StartupPickerView, ask_browser,
    page_subject, panel_in_room,
};
use freya::prelude::*;
use std::sync::Arc;
use zendia_browser_core::commands::Command;
use zendia_browser_core::profiles::avatar::Avatar;
use zendia_browser_core::profiles::copy::{CopyOffer, CopyStep, NewProfileStart, ProfileItem};
use zendia_browser_core::profiles::look::{ProfileColour, ProfileLook, ProfileSymbol};
use zendia_browser_core::profiles::{NewProfile, ProfileManagerState, ProfilesRegistry};

#[derive(Clone)]
pub struct ProfilesSection {
    pub state_id: String,
    pub gallery_core: Arc<GalleryCore>,
    key: DiffKey,
}

impl PartialEq for ProfilesSection {
    fn eq(&self, other: &Self) -> bool {
        self.state_id == other.state_id && Arc::ptr_eq(&self.gallery_core, &other.gallery_core)
    }
}

impl KeyExt for ProfilesSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl ProfilesSection {
    pub fn new(state_id: impl Into<String>, gallery_core: Arc<GalleryCore>) -> Self {
        Self {
            state_id: state_id.into(),
            gallery_core,
            key: DiffKey::None,
        }
    }
}

/// Gives the gallery `names` as its profiles, and no others.
pub fn seed_profiles(gallery_core: &GalleryCore, names: &[&str]) {
    let (config, data) = gallery_core.profile_roots();
    let _ = std::fs::remove_dir_all(&config);
    let _ = ProfilesRegistry::update(&config, &data, |registry| {
        for name in names {
            registry.create_profile(
                &config,
                &data,
                NewProfile {
                    name,
                    ..NewProfile::default()
                },
            )?;
        }
        Ok(())
    });
    gallery_core.stub().refresh_profile_manager_state();
}

/// `state`, seen from a window of its first profile.
fn from_first_window(mut state: ProfileManagerState) -> ProfileManagerState {
    if let Some(first) = state.profiles.first_mut() {
        first.is_active = true;
        first.in_use = true;
        state.active_profile_id = Some(first.id.clone());
        state.active_profile_name = first.name.clone();
    }
    state
}

fn sample_start() -> NewProfileStart {
    let offer = |item, count| CopyOffer {
        item,
        count,
        step: CopyStep::Ready,
    };
    NewProfileStart {
        from_name: "Personal".to_string(),
        from_look: ProfileLook::default(),
        with_vim: false,
        offers: vec![
            offer(ProfileItem::Settings, 1),
            offer(ProfileItem::Extensions, 3),
            offer(ProfileItem::Bookmarks, 214),
            offer(ProfileItem::Passwords, 86),
        ],
        from_dir: std::path::PathBuf::new(),
    }
}

/// The panel in glass of its own, as the popup and the main menu have it.
#[derive(Clone, PartialEq)]
struct PanelSample {
    page: ProfilesPage,
    width: f32,
    key: DiffKey,
}

impl PanelSample {
    fn new(page: ProfilesPage) -> Self {
        Self {
            page,
            width: PANEL_WIDTH,
            key: DiffKey::None,
        }
    }

    fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

impl KeyExt for PanelSample {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl Component for PanelSample {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let page = use_state(|| self.page.clone());
        let picks_look = use_state(|| false);
        let state = from_first_window(core.model().read().profile_manager.clone());
        let shown = page.read().clone();
        surface_glass(28.0).child(
            rect()
                .width(Size::px(self.width))
                .corner_radius(CornerRadius::new_all(28.0))
                .overflow(Overflow::Clip)
                .child(panel_in_room(
                    900.0,
                    page_subject(&shown),
                    ProfilesPanel::new(state, page, picks_look, ask_browser(&core), |_| {}).takes_keys(false),
                )),
        )
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

/// The first tab of a profile, whose copies are pretended.
#[derive(Clone, PartialEq)]
struct FirstTabSample {
    room: f32,
}

impl Component for FirstTabSample {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let mut start = use_state(sample_start);
        let profile = core.model().read().profile_manager.profiles.last().cloned();
        rect().maybe_child(profile.map(|profile| {
            FirstTab::new(
                profile,
                start.read().clone(),
                ask_browser(&core),
                |_| {},
                move |item| {
                    if let Some(offer) = start.write().offer_mut(item) {
                        offer.step = CopyStep::Copied(offer.count);
                    }
                },
                |_| {},
            )
            .width(self.room)
        }))
    }
}

/// An empty tab `room` wide and tall.
#[derive(Clone, PartialEq)]
struct HomeTabSample {
    profile: usize,
    hour: i64,
    room: (f32, f32),
}

impl Component for HomeTabSample {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let profile = core.model().read().profile_manager.profiles.get(self.profile).cloned();
        rect()
            // The backdrop has 16 px of its own on each side.
            .width(Size::px(self.room.0 + 32.0))
            .height(Size::px(self.room.1 + 32.0))
            .child(glass_backdrop(
                rect()
                    .width(Size::px(self.room.0))
                    .height(Size::px(self.room.1))
                    .child(
                        surface_glass(20.0).child(
                            rect()
                                .width(Size::px(self.room.0))
                                .height(Size::px(self.room.1))
                                .child(HomeTab::new(profile, self.room, ask_browser(&core), |_| {}).hour(self.hour)),
                        ),
                    )
                    .into_element(),
            ))
    }
}

fn beside(samples: Vec<Element>) -> Element {
    rect()
        .width(Size::fill())
        .direction(Direction::Horizontal)
        .main_align(Alignment::center())
        .cross_align(Alignment::start())
        .spacing(28.0)
        .children(samples)
        .into_element()
}

fn captioned(caption: &str, sample: impl IntoElement) -> Element {
    rect()
        .spacing(8.0)
        .child(state_caption(caption))
        .child(sample)
        .into_element()
}

impl Component for ProfilesSection {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let state_id = self.state_id.as_str();
        let gallery_core = Arc::clone(&self.gallery_core);
        let alone = state_id == "profiles-one";
        use_hook(move || {
            seed_profiles(
                &gallery_core,
                if alone {
                    &[]
                } else {
                    &["Work", "School", "Zoë’s shop"]
                },
            );
        });
        let state = core.model().read().profile_manager.clone();
        let edited = |index: usize| {
            state
                .profiles
                .get(index)
                .map_or(ProfilesPage::List, |profile| ProfilesPage::Edit(profile.id.clone()))
        };

        match state_id {
            "profiles-panel" | "profiles-one" => demo_card(
                "Profiles",
                "From the sidebar's mark and the main menu. The pencil changes a profile.",
                glass_backdrop(beside(vec![
                    captioned("PANEL", PanelSample::new(ProfilesPage::List)),
                    captioned("NARROW", PanelSample::new(ProfilesPage::List).width(280.0)),
                ])),
            ),
            "profiles-naming" => demo_card(
                "New profile",
                "The avatar and the colour come from the name; the mark opens the choice of both.",
                glass_backdrop(beside(vec![
                    captioned("ON ITS OWN", PanelSample::new(ProfilesPage::Naming)),
                    captioned("IN THE LIST", PanelSample::new(ProfilesPage::ListNaming)),
                    captioned("NARROW", PanelSample::new(ProfilesPage::Naming).width(280.0)),
                ])),
            ),
            "profiles-edit" => demo_card(
                "Change a profile",
                "Its name, its looks, whether it's the default, and the way to delete it.",
                glass_backdrop(beside(vec![
                    captioned(
                        "ANOTHER ONE",
                        PanelSample::new(edited(1)).key(format!("other-{}", state.profiles.len())),
                    ),
                    captioned(
                        "THIS WINDOW'S",
                        PanelSample::new(edited(0)).key(format!("own-{}", state.profiles.len())),
                    ),
                ])),
            ),
            "profiles-startup" => demo_card(
                "Ask at startup",
                "The window before the first window. The default is ready for Enter.",
                beside(vec![
                    captioned("ZENDIA STARTS", startup_sample(&core, &state, None)),
                    captioned(
                        "A LINK WAS PRESSED",
                        startup_sample(&core, &state, Some("bakery.example")),
                    ),
                ]),
            ),
            "profiles-first-tab" => demo_card(
                "First tab",
                "What the empty tab of a new profile shows until something is opened in it.",
                rect()
                    .width(Size::fill())
                    .center()
                    .child(FirstTabSample { room: 640.0 }),
            ),
            "profiles-first-tab-narrow" => demo_card(
                "First tab, narrow",
                "In a split and in a small window.",
                beside(vec![
                    FirstTabSample { room: 430.0 }.into_element(),
                    FirstTabSample { room: 300.0 }.into_element(),
                ]),
            ),
            "home-tab" => demo_card(
                "Empty tab",
                "The avatar's eyes follow the pointer. Pressing it opens the choice of it and the colour.",
                HomeTabSample {
                    profile: 1,
                    hour: 9,
                    room: (980.0, 760.0),
                },
            ),
            "home-tab-small" => demo_card(
                "Empty tab, small",
                "In a split, and with little height.",
                beside(vec![
                    HomeTabSample {
                        profile: 0,
                        hour: 20,
                        room: (420.0, 620.0),
                    }
                    .into_element(),
                    HomeTabSample {
                        profile: 2,
                        hour: 14,
                        room: (480.0, 240.0),
                    }
                    .into_element(),
                ]),
            ),
            "profiles-marks" => demo_card(
                "Marks",
                "An avatar, a symbol or a name's letter, on one of six colours.",
                rect()
                    .spacing(12.0)
                    .children(ProfileColour::ALL.into_iter().map(|colour| {
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(12.0)
                            .children(ProfileSymbol::ALL.into_iter().map(|symbol| {
                                ProfileMark::new(ProfileLook { symbol, colour }, "Quiet")
                                    .size(42.0)
                                    .into_element()
                            }))
                            .children([18.0, 22.0, 60.0].into_iter().map(|size| {
                                ProfileMark::new(
                                    ProfileLook {
                                        symbol: ProfileSymbol::Letter,
                                        colour,
                                    },
                                    "Quiet",
                                )
                                .size(size)
                                .into_element()
                            }))
                            .into_element()
                    }))
                    .children((0..6).map(|turn| {
                        let avatars = Avatar::for_name("Quiet", &[]).offers(turn);
                        rect()
                            .direction(Direction::Horizontal)
                            .cross_align(Alignment::center())
                            .spacing(12.0)
                            .children(avatars.into_iter().enumerate().flat_map(|(place, avatar)| {
                                let look = ProfileLook {
                                    symbol: ProfileSymbol::Avatar(avatar),
                                    colour: ProfileColour::ALL[(turn + place) % ProfileColour::ALL.len()],
                                };
                                [18.0, 22.0, 42.0, 60.0]
                                    .map(|size| ProfileMark::new(look, "Quiet").size(size).into_element())
                            }))
                            .into_element()
                    })),
            ),
            _ => rect().into_element(),
        }
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}

fn startup_sample(core: &crate::ui::core_view::CoreView, state: &ProfileManagerState, link: Option<&str>) -> Element {
    let close = core.clone();
    rect()
        .width(Size::px(460.0))
        .height(Size::px(600.0))
        .child(StartupPickerView {
            state: state.clone(),
            link: link.map(str::to_string),
            page: ProfilesPage::List,
            ask: ask_browser(core),
            on_close: EventHandler::new(move |_| {
                close.invoke_or_log(Command::ProfileManagerClose);
            }),
            owns_window: false,
            corner: 40.0,
        })
        .into_element()
}
