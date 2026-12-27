/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! Onboarding from any of its moments, with browsers, agents and sites that aren't there. It moves and answers as it
//! does in the browser.

use crate::ui::onboarding::stage::facts::{Agent, Answers, Facts, Moved, Order, Profile, Sidebar, Site, Source, Thing};
use crate::ui::onboarding::stage::play::Step;
use crate::ui::onboarding::use_provide_onboarding;
use crate::ui::onboarding::view::{Host, News, OnboardingStage};
use async_channel::Sender;
use freya::prelude::*;
use std::path::PathBuf;
use std::rc::Rc;
use zendia_browser_core::onboarding::{ESSENTIAL_APP_PRESETS, onboarding_search_engines};

#[derive(Clone, PartialEq)]
pub struct OnboardingSection {
    state_id: String,
    key: DiffKey,
}

impl KeyExt for OnboardingSection {
    fn key_mut(&mut self) -> &mut DiffKey {
        &mut self.key
    }
}

impl OnboardingSection {
    pub fn new(state_id: impl Into<String>) -> Self {
        Self {
            state_id: state_id.into(),
            key: DiffKey::None,
        }
    }
}

/// A browser that isn't there, in the state a gallery entry asks for: `<moment>` or `<moment>-<what's different>`.
struct Pretend {
    step: Step,
    kind: String,
}

impl Pretend {
    fn new(state_id: &str) -> Self {
        let (moment, kind) = state_id.split_once('-').unwrap_or((state_id, ""));
        Self {
            step: Step::parse(moment).unwrap_or(Step::Hello),
            kind: kind.to_string(),
        }
    }
}

fn source(key: &str, name: &str, brings: &[Thing], profiles: &[&str]) -> Source {
    let profile = |name: &&str| Profile {
        id: name.to_string(),
        name: name.to_string(),
        brings: brings.to_vec(),
    };
    Source {
        key: key.into(),
        mark: key.into(),
        name: name.into(),
        profiles: profiles.iter().map(profile).collect(),
    }
}

impl Host for Pretend {
    fn facts(&self, dark: bool, still: bool) -> Facts {
        use Thing::{Bookmarks, Cookies, History, Passwords, Spaces};
        let most = [Bookmarks, History, Passwords, Cookies];
        let sources = vec![
            source("chrome", "Chrome", &most[..3], &["Work", "Personal"]),
            source("firefox", "Firefox", &most, &["Default"]),
            source(
                "zen",
                "Zen",
                &[Spaces, Bookmarks, History, Passwords, Cookies],
                &["Default"],
            ),
            source("edge", "Edge", &most[..3], &["Default"]),
            source(
                "ardia",
                "Ardia",
                &[Spaces, Bookmarks, History, Passwords],
                &["Personal", "Work"],
            ),
            source("brave", "Brave", &most[..3], &["Default"]),
        ];
        let installed = match self.kind.as_str() {
            "none" => 0,
            "many" => 2,
            _ => 1,
        };
        let agents = [
            (
                "claude",
                "Claude",
                [0.85, 0.47, 0.34],
                "npm i -g @anthropic-ai/claude-code",
            ),
            ("codex", "Codex", [0.45, 0.6, 1.0], "npm i -g @openai/codex"),
            ("opencode", "OpenCode", [0.5, 0.5, 0.55], "npm i -g opencode-ai"),
        ];
        let agent = |(index, (id, name, accent, get)): (usize, (&str, &str, [f32; 3], &str))| Agent {
            id: id.into(),
            name: name.into(),
            accent,
            here: index < installed,
            get: get.into(),
        };
        let site = |site: &zendia_browser_core::onboarding::EssentialAppPreset| Site {
            mark: site.icon.into(),
            name: site.name.into(),
        };
        Facts {
            hour: 10,
            dark,
            still,
            sources: if self.kind == "none" { Vec::new() } else { sources },
            agents: agents.into_iter().enumerate().map(agent).collect(),
            looking: false,
            sites: ESSENTIAL_APP_PRESETS.iter().map(site).collect(),
            engines: onboarding_search_engines()
                .into_iter()
                .map(|engine| engine.name)
                .collect(),
            is_default_browser: false,
            sidebar: Sidebar {
                right: self.kind != "left",
                wide: 229.0,
                buttons: [[1.0, 0.78, 0.46], [0.76, 0.91, 0.55], [1.0, 0.46, 0.5]],
            },
        }
    }

    fn answers(&self) -> Answers {
        Answers {
            name: if self.step > Step::Name {
                "Home".into()
            } else {
                String::new()
            },
            ..Answers::default()
        }
    }

    fn step(&self) -> Step {
        self.step
    }

    fn went_to(&self, _step: Step) {}

    fn carry_out(&self, order: Order, news: &Sender<News>) {
        let answer = match order {
            Order::Bring { things, .. } => News::Moved(Moved {
                folders: if things.contains(&Thing::Bookmarks) {
                    vec!["Reading".into(), "Recipes".into()]
                } else {
                    Vec::new()
                },
                spaces: if things.contains(&Thing::Spaces) { 2 } else { 0 },
                things,
                ..Moved::default()
            }),
            Order::LookForAgents => News::Looked,
            Order::Copy(text) => return crate::ui::agent::markdown::copy_to_clipboard(&text),
            _ => return,
        };
        let _ = news.try_send(answer);
    }

    fn take_file(&self, thing: Thing, _path: PathBuf, news: &Sender<News>) {
        let _ = news.try_send(News::Moved(Moved {
            things: vec![thing],
            ..Moved::default()
        }));
    }
}

impl Component for OnboardingSection {
    fn render(&self) -> impl IntoElement {
        let onboarding = use_provide_onboarding(true, false);
        // Whoever looks through the gallery turns the sound on themselves.
        use_hook(move || onboarding.begin_muted());
        let host: Rc<dyn Host> = use_hook(|| Rc::new(Pretend::new(&self.state_id)) as Rc<dyn Host>);
        rect()
            .width(Size::fill())
            .height(Size::fill())
            .overflow(Overflow::Clip)
            .child(OnboardingStage::new(onboarding, host).with_keys())
    }

    fn render_key(&self) -> DiffKey {
        self.key.clone().or(self.default_key())
    }
}
