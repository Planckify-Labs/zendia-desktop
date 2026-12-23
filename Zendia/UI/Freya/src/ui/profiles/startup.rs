/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The window that asks which profile to open, before there is a browser. It only comes up for somebody who turned that
//! on, and only while no profile is open (`profiles::resolve_startup_profile`).

use super::panel::{ProfilesPage, ProfilesPanel};
use super::{ProfileAsk, ProfileAsker, page_subject, panel_in_room};
use crate::ui::kit::use_provide_text_focus;
use crate::ui::liquid_glass::ink::Backdrop;
use crate::ui::liquid_glass::{GlassAppearance, use_glass_appearance, use_provide_glass_appearance, window_pane_alpha};
use crate::ui::settings::controls::SettingsPalette;
use crate::ui::theme::ink::{rgb, use_optional_ink_surface, use_raw_theme, window_ink_enabled};
use crate::ui::theme::{ResolvedTheme, Rgba, use_provide_theme_state};
use freya::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zendia_browser_core::model::ThemeSettings;
use zendia_browser_core::profiles::{NewProfile, ProfileEntry, ProfileManagerState, ProfileSummary, ProfilesRegistry};

const WINDOW_WIDTH: f32 = 560.0;
const HEADING_HEIGHT: f32 = 38.0;
const HEADING_GAP: f32 = 18.0;

/// What there is above and under the panel: the heading, and the window's edges.
const AROUND: f32 = 26.0 + HEADING_HEIGHT + HEADING_GAP + 22.0;
/// The tallest the window makes itself. A small screen has room for that.
const TALLEST: f32 = 720.0;

/// How tall the window is for `profiles`: all of them in sight, or as many as fit.
fn window_height(profiles: usize) -> f32 {
    let tiles = profiles + 1;
    let rows = (tiles / 2) as f32 * 146.0 + (tiles % 2) as f32 * 84.0;
    let ask = if profiles > 1 { 54.0 } else { -8.0 };
    (AROUND + rows + ask).min(TALLEST)
}

/// Asks which profile to open. `link` is what this start is to open, if anything. None when nothing is to be opened
/// after all.
///
/// This takes the process's only event loop, so the process can't open a browser window afterwards.
pub fn run_startup_profile_picker(
    config_root: PathBuf,
    data_root: PathBuf,
    link: Option<String>,
) -> Option<ProfileEntry> {
    let chosen = Arc::new(Mutex::new(None));
    let state = read_state(&config_root, &data_root);
    let height = window_height(state.profiles.len());
    let glass = crate::ui::chrome::window_glass_enabled();
    let window = crate::ui::identity::window_config(StartupPicker {
        config_root,
        data_root,
        link,
        chosen: Arc::clone(&chosen),
    })
    .with_title("Zendia")
    .with_size(WINDOW_WIDTH as f64, height as f64)
    .with_min_size(320.0, 300.0)
    .with_transparency(glass)
    .with_background(if glass { Color::TRANSPARENT } else { Color::WHITE })
    .with_on_close(|_, _| CloseDecision::Close);
    launch(LaunchConfig::new().with_window(window));
    chosen.lock().unwrap_or_else(|error| error.into_inner()).take()
}

fn read_state(config_root: &Path, data_root: &Path) -> ProfileManagerState {
    let registry = ProfilesRegistry::load_or_init(config_root, data_root);
    ProfileManagerState {
        ask_at_startup: registry.ask_at_startup,
        profiles: registry
            .profiles
            .iter()
            .map(|entry| ProfileSummary::from_entry(entry, None))
            .collect(),
        ..Default::default()
    }
}

pub struct StartupPicker {
    config_root: PathBuf,
    data_root: PathBuf,
    link: Option<String>,
    chosen: Arc<Mutex<Option<ProfileEntry>>>,
}

impl App for StartupPicker {
    fn render(&self) -> impl IntoElement {
        let preferred = Platform::get().current_window().preferred_theme;
        let resolve = move || {
            let system_is_dark = matches!(*preferred.read(), PreferredTheme::Dark);
            ResolvedTheme::resolve(&ThemeSettings::default(), system_is_dark)
        };
        let mut theme = use_state(resolve);
        let now = resolve();
        if *theme.peek() != now {
            theme.set(now);
        }
        use_provide_theme_state(theme);
        let mut appearance = use_provide_glass_appearance(GlassAppearance::default);
        use_hook(move || {
            spawn(async move {
                let read = freya::prelude::thread(GlassAppearance::from_desktop).await;
                let mut wished = *appearance.peek();
                wished.increase_contrast = read.increase_contrast;
                wished.reduce_motion = read.reduce_motion;
                appearance.set_if_modified(wished);
            });
        });
        let _text_focus = use_provide_text_focus();

        let (config, data) = (self.config_root.clone(), self.data_root.clone());
        let mut state = use_state(|| read_state(&config, &data));
        let chosen = Arc::clone(&self.chosen);
        let ask: ProfileAsker = Callback::new(move |ask| {
            let mut open = None;
            let result = ProfilesRegistry::update(&config, &data, |registry| {
                match ask {
                    ProfileAsk::Open(id) => open = registry.find_by_id(&id).cloned(),
                    ProfileAsk::Make(wish) => {
                        let from = registry.default_profile().map(|profile| profile.id.clone());
                        open = Some(registry.create_profile(
                            &config,
                            &data,
                            NewProfile {
                                name: &wish.name,
                                symbol: wish.symbol,
                                colour: wish.colour,
                                directory: None,
                                from: from.as_deref(),
                            },
                        )?);
                    }
                    ProfileAsk::Change {
                        id,
                        name,
                        symbol,
                        colour,
                    } => {
                        registry.edit_profile(&config, &id, name.as_deref(), symbol, colour)?;
                    }
                    ProfileAsk::MakeDefault(id) => registry.set_default(&config, &id)?,
                    ProfileAsk::Delete(id) => registry.delete_profile(&config, &id, true, None)?,
                    ProfileAsk::AskAtStartup(on) => registry.set_ask_at_startup(&config, on)?,
                }
                Ok(())
            });
            state.set_if_modified(read_state(&config, &data));
            if let Some(entry) = open {
                *chosen.lock().unwrap_or_else(|error| error.into_inner()) = Some(entry);
                Platform::get().exit();
            }
            result
        });
        StartupPickerView {
            state: state.read().clone(),
            link: self.link.clone(),
            page: ProfilesPage::List,
            ask,
            on_close: EventHandler::new(|_| Platform::get().exit()),
            owns_window: true,
        }
    }
}

/// What the window shows, which the gallery shows too.
#[derive(Clone, PartialEq)]
pub struct StartupPickerView {
    pub state: ProfileManagerState,
    pub link: Option<String>,
    /// What it opens on.
    pub page: ProfilesPage,
    pub ask: ProfileAsker,
    pub on_close: EventHandler<()>,
    /// Whether the window is there for this alone, and may change its size with it.
    pub owns_window: bool,
}

impl Component for StartupPickerView {
    fn render(&self) -> impl IntoElement {
        let owns_window = self.owns_window;
        let raw = use_raw_theme();
        let appearance = use_glass_appearance();
        // The window is one sheet of glass over the desktop, frosted as a content pane, as Settings is.
        let palette = SettingsPalette::for_scheme(raw.scheme);
        let canvas = Rgba::rgb(palette.canvas_bg.r(), palette.canvas_bg.g(), palette.canvas_bg.b());
        let alpha = if crate::ui::chrome::window_glass_enabled() {
            window_pane_alpha(&appearance)
        } else {
            1.0
        };
        let surface = use_optional_ink_surface(window_ink_enabled().then(|| Backdrop::coat(&[rgb(canvas)], alpha)));

        let mut page = use_state(|| self.page.clone());
        let picks_look = use_state(|| false);
        let first_height = window_height(self.state.profiles.len());
        let mut height = use_state(|| first_height);
        // How tall the panel would be with all the room it wants, and the height the window last had for that.
        let mut wanted = use_state(|| first_height);
        let mut fitted = use_state(|| first_height);
        let shown = page.read().clone();
        let on_close = self.on_close.clone();
        let heading = match &self.link {
            Some(link) => format!("Open {link} in"),
            None => "Pick a profile".to_string(),
        };
        let room = (*height.read() - AROUND).max(120.0);
        // A window that is taller, as in a tiling desktop, has it all in its middle.
        let spare = ((*height.read() - *wanted.read()) / 2.0).max(0.0);
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .padding(Gaps::new(26.0 + spare, 22.0, 22.0, 22.0))
            .spacing(HEADING_GAP)
            .background(canvas.with_alpha(alpha).to_color())
            .color(surface.text_colour())
            .on_sized(move |e: Event<SizedEventData>| {
                height.set_if_modified(e.area.height());
            })
            .on_global_key_down(move |e: Event<KeyboardEventData>| {
                if e.key == Key::Named(NamedKey::Escape) {
                    let back = page.peek().back();
                    match back {
                        Some(back) => page.set(back),
                        None => on_close.call(()),
                    }
                }
            })
            .child(
                rect()
                    .width(Size::fill())
                    .height(Size::px(HEADING_HEIGHT))
                    .center()
                    .window_drag()
                    .child(
                        label()
                            .a11y_role(AccessibilityRole::Heading)
                            .text(heading)
                            .font_size(28.0)
                            .font_weight(FontWeight::SEMI_BOLD)
                            .max_lines(1)
                            .text_overflow(TextOverflow::Ellipsis)
                            .color(surface.text_colour()),
                    ),
            )
            .child(panel_in_room(
                room,
                page_subject(&shown),
                rect()
                    .width(Size::fill())
                    .on_sized(move |e: Event<SizedEventData>| {
                        let now = (AROUND + e.area.height()).round();
                        if (*wanted.peek() - now).abs() < 1.0 {
                            return;
                        }
                        wanted.set(now);
                        // The window fits what it shows, as long as nobody gave it another size.
                        let fits = now.min(TALLEST);
                        if owns_window && (*height.peek() - *fitted.peek()).abs() < 2.0 {
                            fitted.set(fits);
                            Platform::get().with_window(Platform::window_id(), move |window| {
                                let width = window.inner_size().to_logical::<f64>(window.scale_factor()).width;
                                let _ = window
                                    .request_inner_size(freya::winit::dpi::LogicalSize::new(width, f64::from(fits)));
                            });
                        }
                    })
                    .child(
                        ProfilesPanel::new(self.state.clone(), page, picks_look, self.ask.clone(), |_| {}).starting(),
                    ),
            ))
    }
}

/// How the window names what a start is to open: a site by its host, a file by its name.
pub fn link_words(link: &str) -> String {
    let host = url::Url::parse(link)
        .ok()
        .and_then(|url| url.host_str().map(|host| host.trim_start_matches("www.").to_string()));
    host.or_else(|| {
        Path::new(link)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
    })
    .unwrap_or_else(|| link.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_goes_by_its_site_and_a_file_by_its_name() {
        assert_eq!(link_words("https://www.bakery.example/bread?at=six"), "bakery.example");
        assert_eq!(link_words("/home/zoe/Notes/trip.html"), "trip.html");
        assert_eq!(link_words("file:///home/zoe/trip.html"), "trip.html");
        assert_eq!(link_words("about:settings"), "about:settings");
    }

    #[test]
    fn the_window_has_room_for_the_profiles() {
        assert_eq!(window_height(2), 388.0);
        assert!(window_height(5) > window_height(3));
        assert_eq!(window_height(40), 720.0);
    }
}
