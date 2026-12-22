/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! The browser as onboarding sees it: what the stage is told ([`Facts`]), and what becomes of what it asks for
//! ([`Order`]). Every answer takes effect here, through the browser's own commands, the moment it's given. Only the
//! sites wait for the end, for they'd open behind the stage.

use super::stage::facts::{
    Agent, Answers, Facts, Moved, Order, Profile, Sidebar, Site, Source, Thing, Who, WindowButton,
};
use super::stage::play::Step;
use super::stage::scene::PALETTES;
use super::view::{Host, News, Onboarding, OnboardingStage, try_use_onboarding};
use crate::ui::agent::panel::agent_install_command;
use crate::ui::chrome::WindowControls;
use crate::ui::chrome::layout::FLOATING_TOP_BAR_HEIGHT;
use crate::ui::chrome::toolbar::floating_bar_glass;
use crate::ui::core_view::{CoreView, use_core};
use crate::ui::liquid_glass::Corners;
use crate::ui::theme::{POPUP_OVERLAY_LEVEL, ResolvedScheme, ThemeRole, fill_roles, motion};
use async_channel::Sender;
use freya::animation::*;
use freya::prelude::*;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;
use zendia_browser_core::commands::Command;
use zendia_browser_core::default_browser::DefaultBrowserStatus;
use zendia_browser_core::import::{ImportFileKind, ImportJobPhase, ImportResourceKind, ImportSummary};
use zendia_browser_core::input_state::Mascot;
use zendia_browser_core::model::{AgentId, BrowserModel, FolderId, SidebarSide};
use zendia_browser_core::onboarding::{ESSENTIAL_APP_PRESETS, OnboardingMoment, onboarding_search_engines};
use zendia_browser_core::shell_layout::clamp_sidebar_width_for_layout;
use zendia_browser_core::space_appearance::{
    ColorHarmony, DotColorMode, GradientDot, MAX_GRADIENT_OPACITY, PAD_COORD_SIZE, SpaceAppearance, SpaceColorScheme,
    layer_alpha, position_from_rgb,
};
use zendia_browser_core::tab_actions::TabAction;

/// Onboarding over the browser's window, while it's open.
#[derive(Clone, PartialEq)]
pub struct OnboardingLayer;

impl Component for OnboardingLayer {
    fn render(&self) -> impl IntoElement {
        let core = use_core();
        let host: Rc<dyn Host> = use_hook(move || Rc::new(Browser { core }) as Rc<dyn Host>);
        let Some(onboarding) = try_use_onboarding().filter(Onboarding::is_open) else {
            return rect().into_element();
        };
        rect()
            .position(Position::new_absolute().top(0.0).left(0.0))
            .layer(Layer::OverlayLevel(POPUP_OVERLAY_LEVEL))
            .width(Size::percent(100.0))
            .height(Size::percent(100.0))
            .child(OnboardingStage::new(onboarding, host))
            .child(WindowEdge)
            .into_element()
    }
}

/// The window's top edge, which the stage covers: it moves the window and brings out its buttons, as in the browser.
#[derive(Clone, PartialEq)]
struct WindowEdge;

impl WindowEdge {
    const HEIGHT: f32 = 8.0;
    /// How far the pointer may go down before the buttons leave.
    const REACH: f64 = 64.0;
}

impl Component for WindowEdge {
    fn render(&self) -> impl IntoElement {
        let mut near = use_state(|| false);
        let shown = use_animation_with_dependencies(&*near.read(), |conf, near| {
            conf.on_creation(OnCreation::Finish);
            conf.on_change(OnChange::Rerun);
            let (from, to) = if *near { (0.0, 1.0) } else { (1.0, 0.0) };
            AnimNum::new(from, to)
                .duration(motion::COMPACT_TOOLBAR_TOGGLE)
                .ease(Ease::InOut)
                .function(Function::Quad)
        });
        let shown = shown.get().value().clamp(0.0, 1.0);
        rect()
            .position(Position::new_absolute().top(0.0).left(0.0))
            .width(Size::percent(100.0))
            .height(Size::px(Self::HEIGHT))
            .cross_align(Alignment::center())
            .window_drag()
            .on_global_pointer_move(move |event: Event<PointerEventData>| {
                let y = event.global_location().y;
                if y <= f64::from(Self::HEIGHT) {
                    near.set_if_modified(true);
                } else if y > Self::REACH {
                    near.set_if_modified(false);
                }
            })
            .maybe_child((shown > 0.01).then(|| {
                rect()
                    .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                    .offset_y(Self::HEIGHT - 12.0 * (1.0 - shown))
                    .child(
                        floating_bar_glass(Corners::Capsule)
                            .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                            .presence(shown)
                            .child(
                                rect()
                                    .height(Size::px(FLOATING_TOP_BAR_HEIGHT))
                                    .padding(Gaps::new(0.0, 8.0, 0.0, 8.0))
                                    .cross_align(Alignment::center())
                                    .direction(Direction::Horizontal)
                                    .child(WindowControls {
                                        interactive: true,
                                        compact: false,
                                    }),
                            ),
                    )
            }))
    }
}

struct Browser {
    core: CoreView,
}

/// How long the search for agents is given. It has no end of its own to wait for: it reports what it finds.
const LOOKING: Duration = Duration::from_millis(1800);

impl Host for Browser {
    fn facts(&self, dark: bool, still: bool) -> Facts {
        facts_of(&self.core.model().read(), dark, still)
    }

    fn answers(&self) -> Answers {
        // From the browser itself: the window's own copy may not have heard of the last session yet.
        let model = self.core.backend().model();
        answers_of(&match self.core.window_id() {
            Some(window) => model.project_for_window(window),
            None => model,
        })
    }

    fn step(&self) -> Step {
        Step::parse(self.core.model().read().onboarding.moment.as_str()).unwrap_or(Step::Hello)
    }

    fn went_to(&self, step: Step) {
        if let Some(moment) = OnboardingMoment::parse(step.as_str()) {
            self.core.invoke_or_log(Command::OnboardingGoto { moment });
        }
    }

    fn carry_out(&self, order: Order, news: &Sender<News>) {
        let core = &self.core;
        match order {
            Order::Name(name) => {
                if let Some(space_id) = core.model().peek().active_space {
                    core.invoke_or_log(Command::SpaceRename { space_id, name });
                }
            }
            Order::Light { light, dark, hung } => {
                let (space_id, profile) = {
                    let model = core.model().peek();
                    let Some(space_id) = model.active_space else {
                        return;
                    };
                    (space_id, model.space_appearance(space_id).profile)
                };
                let mut appearance = SpaceAppearance {
                    profile,
                    ..appearance_in(light, dark)
                };
                if !hung {
                    appearance.scheme = SpaceColorScheme::Auto;
                }
                core.invoke_or_log(Command::SpaceAppearanceSet {
                    space_id: Some(space_id),
                    appearance,
                });
            }
            Order::Bring {
                source,
                profile,
                things,
            } => {
                let brings = move |core: &Core| bring(core, source, profile, &things);
                self.in_background(news, move |core| Some(News::Moved(brings(core))));
            }
            Order::PickFile(thing) => {
                self.in_background(news, move |core| {
                    let path = pick(thing)?;
                    Some(News::Moved(bring_file(core, thing, path)))
                });
            }
            Order::Sites(sites) => {
                let urls = sites
                    .iter()
                    .filter_map(|index| ESSENTIAL_APP_PRESETS.get(*index))
                    .map(|site| site.url.to_string())
                    .collect();
                core.invoke_or_log(Command::OnboardingSetSites { urls });
            }
            Order::Agent(agent_id) => core.invoke_in_background(Command::OnboardingSetAgent { agent_id }),
            Order::LookForAgents => self.in_background(news, |core| {
                let _ = core.does(Command::AgentRefresh);
                std::thread::sleep(LOOKING);
                Some(News::Looked)
            }),
            Order::Copy(text) => crate::ui::agent::markdown::copy_to_clipboard(&text),
            Order::Keys(enabled) => {
                core.invoke_or_log(Command::VimSetEnabled { enabled });
            }
            Order::Who(who) => {
                let mascot = match who {
                    Who::Pip => Mascot::Pip,
                    Who::Duo => Mascot::Duo,
                    Who::Drop => Mascot::Drop,
                };
                core.invoke_or_log(Command::StatuslineSetMascot { mascot });
            }
            Order::Engine(index) => {
                if let Some(engine) = onboarding_search_engines().into_iter().nth(index) {
                    core.invoke_or_log(Command::SettingsSetSearchEngine {
                        name: engine.name,
                        search_url: engine.search_url,
                    });
                }
            }
            Order::DefaultBrowser => self.in_background(news, |core| {
                let _ = core.does(Command::ImportSetDefaultBrowser { enabled: true });
                let status = core.model().default_browser.status;
                (status != DefaultBrowserStatus::Default).then_some(News::Refused)
            }),
            Order::Window(button) => match button {
                WindowButton::Minimize => {
                    Platform::get().with_window(Platform::window_id(), |window| window.set_minimized(true));
                }
                WindowButton::Maximize => {
                    Platform::get().with_window(Platform::window_id(), |window| {
                        window.set_maximized(!window.is_maximized());
                    });
                }
                WindowButton::Close => {
                    core.invoke_or_log(Command::Tabs(TabAction::WindowClose));
                }
            },
            Order::Reveal => {
                core.invoke_or_log(Command::OnboardingFinish);
            }
            Order::Visit(input) => {
                // In the empty tab that's there, if it is one, and never over a page someone has open.
                let url = core.model().peek().active_tab().map(|tab| tab.url.clone());
                let is_empty = url.is_some_and(|url| matches!(url.as_str(), "" | "about:blank" | "about:newtab"));
                core.invoke_or_log(Command::AddressBarSubmit {
                    input,
                    new_tab: !is_empty,
                });
            }
            Order::Done => {
                core.invoke_or_log(Command::OnboardingClose);
            }
        }
    }

    fn take_file(&self, thing: Thing, path: PathBuf, news: &Sender<News>) {
        self.in_background(news, move |core| Some(News::Moved(bring_file(core, thing, path))));
    }
}

/// The browser, off the window's own thread.
struct Core {
    backend: std::sync::Arc<dyn zendia_browser_core::BrowserCore>,
    window: Option<zendia_browser_core::model::WindowId>,
}

impl Core {
    fn does(&self, command: Command) -> zendia_browser_core::commands::CommandResult {
        match self.window {
            Some(window) => self.backend.invoke_in(window, command),
            None => self.backend.invoke(command),
        }
    }

    fn model(&self) -> BrowserModel {
        self.backend.model()
    }
}

impl Browser {
    /// Reading another browser's files or asking the system something takes a while, and nothing on the stage may wait
    /// for it.
    fn in_background(&self, news: &Sender<News>, job: impl FnOnce(&Core) -> Option<News> + Send + 'static) {
        let core = Core {
            backend: self.core.backend(),
            window: self.core.window_id(),
        };
        let news = news.clone();
        let _ = std::thread::Builder::new()
            .name("zendia-onboarding".to_string())
            .spawn(move || {
                if let Some(answer) = job(&core) {
                    let _ = news.try_send(answer);
                }
            });
    }
}

/* What the stage is told */

fn thing_of(resource: ImportResourceKind) -> Thing {
    match resource {
        ImportResourceKind::Bookmarks => Thing::Bookmarks,
        ImportResourceKind::History => Thing::History,
        ImportResourceKind::Passwords => Thing::Passwords,
        ImportResourceKind::Spaces => Thing::Spaces,
        ImportResourceKind::Cookies => Thing::Cookies,
    }
}

/// The hour on the user's own clock.
fn hour() -> u32 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64);
    ((now + zendia_browser_core::privacy::local_utc_offset_secs()).rem_euclid(86_400) / 3600) as u32
}

/// The sidebar as the browser has it, with what's round its buttons.
fn sidebar_of(model: &BrowserModel, dark: bool) -> Sidebar {
    let scheme = if dark {
        ResolvedScheme::Dark
    } else {
        ResolvedScheme::Light
    };
    let levels = [ThemeRole::Warning, ThemeRole::Success, ThemeRole::Danger];
    Sidebar {
        right: model.layout.sidebar_side == SidebarSide::Right,
        wide: clamp_sidebar_width_for_layout(&model.layout, model.layout.sidebar_width) - 2.5,
        buttons: fill_roles(&model.theme, scheme, levels)
            .map(|level| [level.r, level.g, level.b].map(|part| f32::from(part) / 255.0)),
    }
}

fn facts_of(model: &BrowserModel, dark: bool, still: bool) -> Facts {
    // In the order the stage writes them down, whatever order they were found in.
    let brings = |resources: &[ImportResourceKind]| {
        let mut things: Vec<Thing> = resources.iter().copied().map(thing_of).collect();
        things.sort_by_key(|thing| *thing as u8);
        things
    };
    let sources = model.import_dialog.sources.iter().filter_map(|source| {
        let profiles: Vec<Profile> = source
            .profiles
            .iter()
            .map(|profile| Profile {
                id: profile.id.clone(),
                name: profile.name.clone(),
                brings: brings(&profile.available_resources),
            })
            .filter(|profile| !profile.brings.is_empty())
            .collect();
        (!profiles.is_empty()).then(|| Source {
            key: source.key.clone(),
            mark: source.key.clone(),
            name: source.name.clone(),
            profiles,
        })
    });
    let agents = model.agents.iter().map(|agent| {
        let own = model
            .agent_install_cmds
            .get(&agent.id)
            .filter(|command| !command.is_empty());
        Agent {
            id: agent.id.0.clone(),
            name: agent.name.clone(),
            accent: [agent.accent_rgb.0, agent.accent_rgb.1, agent.accent_rgb.2].map(|part| f32::from(part) / 255.0),
            here: agent.available,
            get: own
                .cloned()
                .unwrap_or_else(|| agent_install_command(&agent.id.0).to_string()),
        }
    });
    Facts {
        hour: hour(),
        dark,
        still,
        sources: sources.collect(),
        agents: agents.collect(),
        looking: false,
        sites: ESSENTIAL_APP_PRESETS
            .iter()
            .map(|site| Site {
                mark: site.icon.to_string(),
                name: site.name.to_string(),
            })
            .collect(),
        engines: onboarding_search_engines()
            .into_iter()
            .map(|engine| engine.name)
            .collect(),
        is_default_browser: model.default_browser.status == DefaultBrowserStatus::Default,
        sidebar: sidebar_of(model, dark),
    }
}

/// What's in force already, so going through it again starts from there.
fn answers_of(model: &BrowserModel) -> Answers {
    let space = model.active_space();
    let appearance = space.map(|space| model.space_appearance(space.id)).unwrap_or_default();
    let has = |dark: bool, light: usize| {
        appearance
            .dots
            .iter()
            .map(|dot| dot.rgb)
            .eq(window_colours(light, dark))
    };
    let light = (0..PALETTES.len()).find(|light| has(false, *light) || has(true, *light));
    let engines = onboarding_search_engines();
    let agent = model
        .default_agent_id
        .as_ref()
        .and_then(|AgentId(id)| model.agents.iter().position(|agent| agent.id.0 == *id))
        .or_else(|| model.agents.iter().position(|agent| agent.available));
    Answers {
        // "Space" is what a new profile's space is called until someone names it.
        name: space
            .map(|space| space.name.clone())
            .filter(|name| name != "Space")
            .unwrap_or_default(),
        light: light.unwrap_or(0),
        used: model.onboarding.seen,
        dark: match appearance.scheme {
            SpaceColorScheme::Auto => None,
            SpaceColorScheme::Light => Some(false),
            SpaceColorScheme::Dark => Some(true),
        },
        sites: model
            .onboarding
            .sites
            .iter()
            .filter_map(|url| ESSENTIAL_APP_PRESETS.iter().position(|site| site.url == url))
            .collect(),
        agent: agent.unwrap_or(0),
        engine: engines
            .iter()
            .position(|engine| engine.name == model.search_engine.name)
            .unwrap_or(0),
        keys: model.vim_mode_enabled,
        who: match model.statusline.mascot {
            Mascot::Pip => Who::Pip,
            Mascot::Duo => Who::Duo,
            Mascot::Drop => Who::Drop,
        },
        asked: false,
    }
}

/// The colours to choose for a space so that its window gets those the stage's window has in this light. The browser
/// mixes what's chosen with white, or black by night.
fn window_colours(light: usize, dark: bool) -> [(u8, u8, u8); 2] {
    let share = layer_alpha(MAX_GRADIENT_OPACITY);
    let beneath = if dark { 19.0 } else { 255.0 };
    PALETTES[light.min(PALETTES.len() - 1)].of_window(dark).map(|colour| {
        let [r, g, b] = colour.map(|part| ((part * 255.0 - beneath * (1.0 - share)) / share).round() as u8);
        (r, g, b)
    })
}

/// The light over the valley, as the window's own colours.
fn appearance_in(light: usize, dark: bool) -> SpaceAppearance {
    let dots = window_colours(light, dark).into_iter().enumerate().map(|(index, rgb)| {
        let (x, y) = position_from_rgb(rgb, PAD_COORD_SIZE);
        let (most, least) = (rgb.0.max(rgb.1).max(rgb.2), rgb.0.min(rgb.1).min(rgb.2));
        GradientDot {
            id: index as u8,
            x,
            y,
            rgb,
            is_primary: index == 0,
            mode: DotColorMode::ExplicitLightness,
            lightness: (f32::from(most) + f32::from(least)) / 510.0 * 100.0,
        }
    });
    let dots: Vec<GradientDot> = dots.collect();
    SpaceAppearance {
        lightness: dots[0].lightness,
        dots,
        harmony: ColorHarmony::SingleAnalogous,
        opacity: MAX_GRADIENT_OPACITY,
        scheme: if dark {
            SpaceColorScheme::Dark
        } else {
            SpaceColorScheme::Light
        },
        ..SpaceAppearance::default()
    }
}

/* What it asks for */

fn folders_of(model: &BrowserModel) -> Vec<(FolderId, String)> {
    model
        .folders
        .iter()
        .map(|folder| (folder.id, folder.name.clone()))
        .collect()
}

/// Whether anything says the passwords couldn't be opened.
fn says_locked(summary: &ImportSummary) -> bool {
    summary.passwords_imported == 0
        && summary.warnings.iter().any(|warning| {
            warning.contains("could not be decrypted")
                || warning.contains("App-Bound Encryption")
                || warning.starts_with("Passwords")
        })
}

/// Does the import that `command` starts, and says what came of it.
fn moved_by(core: &Core, asked: &[Thing], command: Command) -> Moved {
    let before = folders_of(&core.model());
    let done = core.does(command);
    let model = core.model();
    if let Err(error) = done {
        let why = match &model.import_dialog.phase {
            ImportJobPhase::Error(why) => why.clone(),
            _ => error.to_string(),
        };
        return Moved {
            failed: Some(why),
            ..Moved::default()
        };
    }
    let summary = model.import_dialog.last_summary.clone().unwrap_or_default();
    let came = |thing: &Thing| match thing {
        Thing::Spaces => summary.spaces_imported + summary.essentials_imported + summary.pinned_tabs_imported > 0,
        Thing::Bookmarks => summary.bookmarks_imported + summary.pinned_folders_imported > 0,
        Thing::History => summary.history_imported > 0,
        Thing::Passwords => summary.passwords_imported > 0,
        Thing::Cookies => summary.cookies_imported > 0,
    };
    Moved {
        things: asked.iter().copied().filter(came).collect(),
        folders: folders_of(&model)
            .into_iter()
            .filter(|(id, _)| !before.iter().any(|(old, _)| old == id))
            .map(|(_, name)| name)
            .collect(),
        spaces: summary.spaces_imported,
        locked: asked.contains(&Thing::Passwords) && says_locked(&summary),
        failed: None,
    }
}

fn bring(core: &Core, source: String, profile: Option<String>, things: &[Thing]) -> Moved {
    let picks = Command::ImportSelectSource {
        source_key: source.clone(),
        profile_id: profile.clone(),
    };
    if let Err(error) = core.does(picks) {
        return Moved {
            failed: Some(error.to_string()),
            ..Moved::default()
        };
    }
    for resource in ImportResourceKind::ALL {
        let enabled = things.contains(&thing_of(resource));
        let _ = core.does(Command::ImportToggleResource { resource, enabled });
    }
    moved_by(
        core,
        things,
        Command::ImportStart {
            source_key: source,
            profile_id: profile,
        },
    )
}

fn bring_file(core: &Core, thing: Thing, path: PathBuf) -> Moved {
    let kind = match thing {
        Thing::Passwords => ImportFileKind::PasswordsCsv,
        _ => ImportFileKind::BookmarksHtml,
    };
    let path = path.to_string_lossy().into_owned();
    let moved = moved_by(core, &[thing], Command::ImportFile { kind, path });
    // A file says what it is by itself, even if there was nothing new in it.
    Moved {
        things: vec![thing],
        ..moved
    }
}

fn pick(thing: Thing) -> Option<PathBuf> {
    let dialog = rfd::FileDialog::new();
    match thing {
        Thing::Passwords => dialog.set_title("Choose your passwords").add_filter("CSV", &["csv"]),
        _ => dialog
            .set_title("Choose your bookmarks")
            .add_filter("Bookmarks (HTML, JSON)", &["html", "htm", "json", "jsonlz4"]),
    }
    .pick_file()
}

#[cfg(test)]
mod tests {
    use zendia_browser_core::space_appearance::compute_gradient;

    use super::*;

    #[test]
    fn a_light_is_known_again_by_the_colours_it_gave_the_window() {
        for light in 0..PALETTES.len() {
            for dark in [false, true] {
                let appearance = appearance_in(light, dark);
                assert_eq!(appearance.dots.len(), 2);
                let same = |other: &usize| {
                    appearance
                        .dots
                        .iter()
                        .map(|dot| dot.rgb)
                        .eq(window_colours(*other, dark))
                };
                assert_eq!((0..PALETTES.len()).find(same), Some(light));

                // The browser's window comes out in the colours the stage's window has.
                let stops = compute_gradient(&appearance, dark).stops;
                let window = [stops[0], stops[stops.len() - 1]];
                for ((r, g, b), stage) in window.into_iter().zip(PALETTES[light].of_window(dark)) {
                    for (part, stage) in [r, g, b].into_iter().zip(stage) {
                        assert!(
                            (f32::from(part) - stage * 255.0).abs() < 1.6,
                            "{part} for {}",
                            stage * 255.0
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn passwords_that_could_not_be_opened_are_locked_and_not_missing() {
        let mut summary = ImportSummary {
            warnings: vec!["3 encrypted passwords could not be decrypted (keyring locked or unavailable).".into()],
            ..ImportSummary::default()
        };
        assert!(says_locked(&summary));
        summary.passwords_imported = 12;
        assert!(!says_locked(&summary));
        assert!(!says_locked(&ImportSummary::default()));
    }

    #[test]
    fn every_moment_of_the_stage_is_one_the_profile_remembers() {
        for (step, moment) in Step::ALL.into_iter().zip(OnboardingMoment::ALL) {
            assert_eq!(step.as_str(), moment.as_str());
        }
    }
}
