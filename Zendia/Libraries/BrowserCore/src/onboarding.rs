/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

//! First-run onboarding: where it is, the sites to pin when it's over, and its commands.
//!
//! What people answer takes effect where it belongs (the space's name and colours, the search engine, the agent, Vim
//! mode), so none of it is kept here. The sites wait for the end, so nothing changes behind the stage before that.

use crate::address_bar::SearchEngine;
use crate::commands::{ArgumentSchema, ArgumentType, CommandDescriptor};
use std::path::{Path, PathBuf};

/// The moments of onboarding, in order: setting up, a look round, and the way in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum OnboardingMoment {
    #[default]
    Hello,
    Name,
    Light,
    MoveIn,
    Apps,
    Ready,
    Ads,
    Agent,
    CommandBar,
    Keys,
    End,
}

impl OnboardingMoment {
    pub const ALL: [Self; 11] = [
        Self::Hello,
        Self::Name,
        Self::Light,
        Self::MoveIn,
        Self::Apps,
        Self::Ready,
        Self::Ads,
        Self::Agent,
        Self::CommandBar,
        Self::Keys,
        Self::End,
    ];

    /// Its name in commands and in the profile.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hello => "hello",
            Self::Name => "name",
            Self::Light => "light",
            Self::MoveIn => "move",
            Self::Apps => "apps",
            Self::Ready => "ready",
            Self::Ads => "ads",
            Self::Agent => "agent",
            Self::CommandBar => "command",
            Self::Keys => "keys",
            Self::End => "end",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim();
        Self::ALL
            .into_iter()
            .find(|moment| moment.as_str().eq_ignore_ascii_case(raw))
    }
}

/// A site offered to pin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EssentialAppPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub icon: &'static str,
}

/// The sites offered to pin, in order.
pub const ESSENTIAL_APP_PRESETS: &[EssentialAppPreset] = &[
    EssentialAppPreset {
        id: "obsidian",
        name: "Obsidian",
        url: "https://obsidian.md",
        icon: "obsidian",
    },
    EssentialAppPreset {
        id: "discord",
        name: "Discord",
        url: "https://discord.com",
        icon: "discord",
    },
    EssentialAppPreset {
        id: "trello",
        name: "Trello",
        url: "https://trello.com",
        icon: "trello",
    },
    EssentialAppPreset {
        id: "slack",
        name: "Slack",
        url: "https://slack.com",
        icon: "slack",
    },
    EssentialAppPreset {
        id: "github",
        name: "GitHub",
        url: "https://github.com",
        icon: "github",
    },
    EssentialAppPreset {
        id: "tuta",
        name: "Tuta",
        url: "https://app.tuta.com/",
        icon: "tuta",
    },
    EssentialAppPreset {
        id: "notion",
        name: "Notion",
        url: "https://notion.com",
        icon: "notion",
    },
    EssentialAppPreset {
        id: "calendar",
        name: "Google Calendar",
        url: "https://calendar.google.com",
        icon: "calendar",
    },
    EssentialAppPreset {
        id: "figma",
        name: "Figma",
        url: "https://figma.com",
        icon: "figma",
    },
];

/// Looks up an [`EssentialAppPreset`] by URL or short id.
pub fn find_essential_preset(url_or_id: &str) -> Option<&'static EssentialAppPreset> {
    let trimmed = url_or_id.trim();
    ESSENTIAL_APP_PRESETS
        .iter()
        .find(|app| app.url.eq_ignore_ascii_case(trimmed) || app.id.eq_ignore_ascii_case(trimmed))
}

/// What stands before the name of a site's own mark in [`crate::model::Tab::favicon`].
pub const SITE_MARK: &str = "site:";

/// The mark a pinned site shows until its page has been opened and sent its own.
pub fn mark_of_site(url: &str) -> Option<String> {
    find_essential_preset(url).map(|site| format!("{SITE_MARK}{}", site.icon))
}

/// The search engines offered at the end.
pub fn onboarding_search_engines() -> Vec<SearchEngine> {
    let builtins = SearchEngine::builtin_engines();
    let preferred = ["Google", "Bing", "DuckDuckGo"];
    let mut engines = Vec::with_capacity(preferred.len());
    for name in preferred {
        if let Some(engine) = builtins.iter().find(|item| item.name == name) {
            engines.push(engine.clone());
        }
    }
    engines
}

/// Resolves a search engine name into a [`SearchEngine`] from Zendia's built-in presets.
pub fn resolve_search_engine_by_name(name: &str) -> Option<SearchEngine> {
    let trimmed = name.trim();
    SearchEngine::builtin_engines()
        .into_iter()
        .find(|engine| engine.name.eq_ignore_ascii_case(trimmed))
}

/// Where onboarding is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnboardingState {
    /// Whether it's been gone through, or left: it won't open by itself again.
    pub seen: bool,
    /// Whether it's open.
    pub active: bool,
    pub moment: OnboardingMoment,
    /// The sites to pin when it's over, in the order they were caught.
    pub sites: Vec<String>,
}

impl OnboardingState {
    pub fn default_seen() -> Self {
        Self {
            seen: true,
            moment: OnboardingMoment::End,
            ..Self::default()
        }
    }

    /// On a fresh profile: open, at the beginning.
    pub fn first_run() -> Self {
        Self {
            active: true,
            ..Self::default()
        }
    }

    pub fn to_profile_record(&self) -> OnboardingProfileRecord {
        OnboardingProfileRecord {
            seen: self.seen,
            moment: self.moment,
            sites: self.sites.clone(),
        }
    }

    pub fn apply_profile_record(&mut self, record: &OnboardingProfileRecord) {
        self.seen = record.seen;
        self.active = !record.seen;
        self.moment = record.moment;
        self.sites = record.sites.clone();
    }
}

/// What's saved in `<profile>/onboarding.conf`, so onboarding goes on from where the browser was closed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OnboardingProfileRecord {
    pub seen: bool,
    pub moment: OnboardingMoment,
    pub sites: Vec<String>,
}

impl OnboardingProfileRecord {
    /// Serializes this record as plain key=value lines.
    pub fn serialize(&self) -> String {
        format!(
            "seen={}\nmoment={}\nsites={}\n",
            self.seen,
            self.moment.as_str(),
            self.sites.join(" ")
        )
    }

    /// Parses a record previously written by [`Self::serialize`], or by the onboarding before this one, of which only
    /// whether it was seen still counts.
    pub fn parse(raw: &str) -> Self {
        let mut record = Self::default();
        for (key, value) in raw.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "seen" => record.seen = value.eq_ignore_ascii_case("true"),
                "moment" => record.moment = OnboardingMoment::parse(value).unwrap_or_default(),
                "sites" => record.sites = value.split_whitespace().map(str::to_string).collect(),
                _ => {}
            }
        }
        record
    }
}

/// Resolves the onboarding profile file path `<profile>/onboarding.conf` for the active profile.
pub fn onboarding_profile_path() -> Option<PathBuf> {
    crate::profiles::active_profile_file("onboarding.conf")
}

/// Reads an [`OnboardingProfileRecord`] from `path`, returning `None` when the file does not exist (fresh profile).
pub fn load_profile_record_from(path: &Path) -> Option<OnboardingProfileRecord> {
    let contents = std::fs::read_to_string(path).ok()?;
    Some(OnboardingProfileRecord::parse(&contents))
}

/// Writes `record` to `path`, creating parent directories as needed.
pub fn save_profile_record_to(path: &Path, record: &OnboardingProfileRecord) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, record.serialize())
}

/// Command descriptors for onboarding, the Shield, and browser import.
pub fn command_descriptors() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            name: "onboarding.open".to_string(),
            title: "Open Onboarding".to_string(),
            description: "Open onboarding in this window, where it was left".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "onboarding.restart".to_string(),
            title: "Show Onboarding".to_string(),
            description: "Open onboarding in this window, from the beginning".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "onboarding.goto".to_string(),
            title: "Go to Onboarding Moment".to_string(),
            description:
                "Go to a moment of onboarding (hello, name, light, move, apps, ready, ads, agent, command, keys, end)"
                    .to_string(),
            arguments: vec![ArgumentSchema::new(
                "moment",
                ArgumentType::String,
                true,
                "The moment's name",
            )],
        },
        CommandDescriptor {
            name: "onboarding.set_sites".to_string(),
            title: "Set Onboarding Sites".to_string(),
            description: "Choose the sites that are pinned when onboarding is over".to_string(),
            arguments: vec![ArgumentSchema::new(
                "urls",
                ArgumentType::String,
                true,
                "Addresses or preset names, separated by spaces",
            )],
        },
        CommandDescriptor {
            name: "onboarding.set_agent".to_string(),
            title: "Set Onboarding Agent".to_string(),
            description: "Use this coding agent and get it ready".to_string(),
            arguments: vec![ArgumentSchema::new(
                "agent_id",
                ArgumentType::String,
                true,
                "Agent identifier",
            )],
        },
        CommandDescriptor {
            name: "onboarding.finish".to_string(),
            title: "Finish Onboarding".to_string(),
            description: "Pin the chosen sites and show the browser behind onboarding’s last moment".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "onboarding.close".to_string(),
            title: "Close Onboarding".to_string(),
            description: "Pin the chosen sites and leave onboarding".to_string(),
            arguments: Vec::new(),
        },
        CommandDescriptor {
            name: "shield.set_enabled".to_string(),
            title: "Set Shield Ad Blocking".to_string(),
            description: "Enable or disable Zendia's built-in uBlock Origin ad shield".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Enable ad blocking",
            )],
        },
        CommandDescriptor {
            name: "import.start".to_string(),
            title: "Start Browser Import".to_string(),
            description: "Import bookmarks, history, and passwords from another browser".to_string(),
            arguments: vec![
                ArgumentSchema::new("source_key", ArgumentType::String, true, "Browser migrator key"),
                ArgumentSchema::new("profile_id", ArgumentType::String, false, "Source browser profile id"),
            ],
        },
        CommandDescriptor {
            name: "import.set_default_browser".to_string(),
            title: "Set Default Browser".to_string(),
            description: "Request the operating system to make Zendia the default browser".to_string(),
            arguments: vec![ArgumentSchema::new(
                "enabled",
                ArgumentType::Bool,
                true,
                "Set Zendia as default browser",
            )],
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_moment_has_a_name_of_its_own() {
        for moment in OnboardingMoment::ALL {
            assert_eq!(OnboardingMoment::parse(moment.as_str()), Some(moment));
        }
        assert_eq!(OnboardingMoment::parse(" Ready "), Some(OnboardingMoment::Ready));
        assert_eq!(OnboardingMoment::parse("shield"), None);
    }

    #[test]
    fn a_record_reads_back_from_disk() {
        let record = OnboardingProfileRecord {
            seen: false,
            moment: OnboardingMoment::Apps,
            sites: vec!["https://github.com".to_string(), "https://discord.com".to_string()],
        };
        let path = std::env::temp_dir().join(format!("zendia-onboarding-test-{}.conf", std::process::id()));
        save_profile_record_to(&path, &record).unwrap();
        assert_eq!(load_profile_record_from(&path).unwrap(), record);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn who_went_through_the_onboarding_before_this_one_does_not_see_it_again() {
        let record = OnboardingProfileRecord::parse(
            "seen=true\npage=go\nreached=go\nvim_enabled=true\nessentials=https://github.com\n",
        );
        assert!(record.seen);
        assert!(record.sites.is_empty());
    }

    #[test]
    fn presets_are_found_by_name_and_address() {
        assert_eq!(find_essential_preset("github").unwrap().name, "GitHub");
        assert_eq!(find_essential_preset("https://obsidian.md").unwrap().name, "Obsidian");
        assert_eq!(onboarding_search_engines().len(), 3);
        assert_eq!(resolve_search_engine_by_name("DuckDuckGo").unwrap().name, "DuckDuckGo");
    }
}
